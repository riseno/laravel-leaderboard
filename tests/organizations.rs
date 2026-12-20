//! With laravel-organization's guard on, as an app with its `OrganizationServiceProvider` has it:
//! each organization has boards of its own, the package's upserts get past the guard, and the
//! routes take and name only the current organization's members.

#![cfg(feature = "organization")]

mod common;

use common::{GameTokens, User, application, boards, cluster_with, organization, user};
use laravel::foundation::ApplicationBuilder;
use laravel::http::{Next, Request, Response};
use laravel::model::{self, create};
use laravel::testing::MakesHttpRequests;
use laravel_leaderboard::prelude::*;
use laravel_organization::OrganizationServiceProvider;
use laravel_organization::prelude::*;
use serde_json::json;

impl HasOrganizations for User {}

#[tokio::test]
async fn each_organization_has_its_own_records_and_periods() {
    let (bow, leith) = (organization(1, "Bow"), organization(2, "Leith"));
    let cluster = cluster_with(1, |url, _| {
        application(url)
            .with_env("ORGANIZATION_PROJECTS", "false")
            .with_providers(|providers| {
                providers.add(OrganizationServiceProvider::<User>::new());
                providers.add(boards());
            })
    })
    .await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            let taylor = &taylor;
            let submit = |score| move || Leaderboard::of("weekly").submit(taylor, score);
            let bows = bow.execute(submit(10)).await.unwrap();
            let leiths = leith.execute(submit(20)).await.unwrap();
            assert!(
                bows.changed && leiths.changed,
                "a record of its own in each"
            );
            assert_eq!((bows.record.organization_id, bows.record.score), (1, 10));
            assert_eq!(
                (leiths.record.organization_id, leiths.record.score),
                (2, 20)
            );
            let better = bow.execute(submit(15)).await.unwrap();
            assert_eq!(
                (better.record.id, better.record.score),
                (bows.record.id, 15)
            );

            let records = leith.execute(|| Record::scoped().get()).await.unwrap();
            assert_eq!(
                records.len(),
                1,
                "the other organization's record isn't here"
            );
            assert_eq!(records[0].score, 20);
            let periods = bow
                .execute(|| LeaderboardPeriod::scoped().get())
                .await
                .unwrap();
            assert_eq!(periods.len(), 1);
            assert_eq!(
                (periods[0].organization_id, periods[0].period.as_str()),
                (1, bows.record.period.as_str())
            );

            // The guard refuses an app's own read without the scope.
            let refused = bow.execute(|| Record::query().get()).await.unwrap_err();
            assert!(refused.to_string().contains("organization"), "{refused}");
        })
        .await;
}

const ACME_KEY: &str = "acme-server-key-0123456789abcdef0123";
const GLOBEX_KEY: &str = "globex-server-key-0123456789abcdef01";

/// Makes a game server's studio current from its key, as an app keeps the studio of each key:
/// Acme is organization 1 and Globex 2.
#[laravel::http::middleware]
async fn studio_of_its_key(request: Request, next: Next) -> Response {
    let studio = match request.bearer_token() {
        Some(ACME_KEY) => Some(1),
        Some(GLOBEX_KEY) => Some(2),
        _ => None,
    };
    if let Some(id) = studio {
        Organization::find(id)
            .await
            .unwrap()
            .expect("the studio")
            .make_current();
    }
    next.run(request).await
}

/// Studios' boards: `IdentifyOrganization` in front of the routes only, by the `X-Organization`
/// header, for browsers and game clients with tokens; game servers' studios from their keys; and
/// a page of the app's own for guests.
fn studios(url: &str, identify: IdentifyOrganization) -> ApplicationBuilder {
    application(url)
        .with_envs([
            ("ORGANIZATION_PROJECTS", "false"),
            ("ORGANIZATION_RESOLVERS", "header"),
        ])
        .with_env(
            "LEADERBOARD_SERVER_KEYS",
            format!("{ACME_KEY},{GLOBEX_KEY}"),
        )
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_services(|app| {
            app.instance(GameTokens);
        })
        .with_providers(|providers| {
            providers.add(OrganizationServiceProvider::<User>::new());
            providers.add(
                boards()
                    .routes::<User>()
                    .tokens::<GameTokens>()
                    .middleware(identify),
            );
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/", async || "Welcome");
            });
        })
        .with_middleware(|middleware, _| {
            middleware.append(studio_of_its_key);
        })
}

/// Acme, owned by Ana with Wiley a member, and Globex, owned by Gus.
async fn two_studios() -> (User, User, User) {
    let (ana, wiley, gus) = (user("Ana").await, user("Wiley").await, user("Gus").await);
    let acme = create!(Organization {
        name: "Acme",
        owner_id: ana.user_id()
    })
    .await
    .unwrap();
    create!(Organization {
        name: "Globex",
        owner_id: gus.user_id()
    })
    .await
    .unwrap();
    acme.add_member(&wiley, Role::Member).await.unwrap();
    (ana, wiley, gus)
}

#[tokio::test]
async fn a_studios_server_scores_and_its_top_names_only_its_own_members() {
    let cluster = cluster_with(1, |url, _| studios(url, IdentifyOrganization)).await;
    let (ana, wiley, gus) = cluster.on(0, two_studios).await;
    let app = cluster.app();
    let server = |key: &str, player: u64, score: i64| {
        app.post("/leaderboards/kills/scores")
            .header("accept", "application/json")
            .token(key)
            .json(json!({ "player": player, "score": score }))
    };

    // Each studio's server scores its own members, the owner too...
    server(ACME_KEY, wiley.id, 70).await.assert_ok();
    server(GLOBEX_KEY, gus.id, 90).await.assert_ok();
    // ...but not another studio's, answered as a player no row has, so ids can't be probed.
    let missing = server(GLOBEX_KEY, 999_999, 1).await;
    missing.assert_status(422);
    for other in [ana.id, wiley.id] {
        let refused = server(GLOBEX_KEY, other, 1).await;
        refused.assert_status(422);
        assert_eq!(refused.json(), missing.json(), "{other}");
    }
    let written: Vec<(i64, i64)> = cluster
        .on(0, async || {
            without_organization_scope(Record::query().order_by(Record::id.asc()).get())
                .await
                .unwrap()
                .into_iter()
                .map(|record| (record.organization_id, record.owner_id))
                .collect()
        })
        .await;
    assert_eq!(
        written,
        [(1, wiley.id.cast_signed()), (2, gus.id.cast_signed())]
    );

    // A record app code wrote in Globex for Acme's Wiley shows on Globex's top without his name.
    cluster
        .on(0, async || {
            let globex = Organization::find(2).await.unwrap().unwrap();
            globex
                .execute(|| Leaderboard::of("kills").submit(&wiley, 5))
                .await
                .unwrap();
        })
        .await;
    let top = app
        .get("/leaderboards/kills")
        .header("accept", "application/json")
        .header("x-organization", "globex")
        .acting_as(&gus)
        .await;
    top.assert_ok();
    let names: Vec<_> = top.json()["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|standing| (standing["owner_id"].clone(), standing["name"].clone()))
        .collect();
    assert_eq!(
        names,
        [
            (json!(gus.id), json!("Gus")),
            (json!(wiley.id), json!(null))
        ]
    );
}

#[tokio::test]
async fn identify_organization_guards_the_routes_alone_for_browsers_and_tokens() {
    let cluster = cluster_with(1, |url, _| studios(url, IdentifyOrganization)).await;
    let (_, wiley, gus) = cluster.on(0, two_studios).await;
    let app = cluster.app();

    // The app's own pages are a guest's; the boards need a member.
    app.get("/").await.assert_ok();
    app.get("/leaderboards/kills")
        .header("accept", "application/json")
        .header("x-organization", "acme")
        .await
        .assert_status(401);

    // A browser and a game client each score in their own studio...
    let browser = app
        .post("/leaderboards/kills/me")
        .header("accept", "application/json")
        .header("x-organization", "acme")
        .acting_as(&wiley)
        .json(json!({ "score": 40 }))
        .await;
    browser.assert_ok();
    assert_eq!(
        browser.json()["data"]["record"]["organization_id"],
        json!(1)
    );
    let token = format!("game-token-{}", gus.id);
    let game = app
        .post("/api/leaderboards/kills/me")
        .header("x-organization", "globex")
        .token(&token)
        .json(json!({ "score": 60 }))
        .await;
    game.assert_ok();
    assert_eq!(game.json()["data"]["record"]["organization_id"], json!(2));
    app.get("/api/leaderboards/kills")
        .header("x-organization", "globex")
        .token(&token)
        .await
        .assert_ok()
        .assert_json(json!({ "data": [{ "owner_id": gus.id, "name": "Gus", "score": 60 }] }));
    // ...and neither in another's.
    app.post("/api/leaderboards/kills/me")
        .header("x-organization", "acme")
        .token(&token)
        .json(json!({ "score": 70 }))
        .await
        .assert_status(403);
}

#[tokio::test]
async fn guests_read_a_studios_top_through_identify_organization_guests() {
    let cluster = cluster_with(1, |url, _| studios(url, IdentifyOrganization::guests())).await;
    let (_, wiley, gus) = cluster.on(0, two_studios).await;
    let app = cluster.app();
    let top = |studio: Option<&str>| {
        let request = app
            .get("/leaderboards/kills")
            .header("accept", "application/json");
        match studio {
            Some(slug) => request.header("x-organization", slug),
            None => request,
        }
    };
    cluster
        .on(0, async || {
            for (id, player, score) in [(1, &wiley, 70), (2, &gus, 90)] {
                let studio = Organization::find(id).await.unwrap().unwrap();
                studio
                    .execute(|| Leaderboard::of("kills").submit(player, score))
                    .await
                    .unwrap();
            }
        })
        .await;

    // No one is signed in; the header says which studio's top.
    top(Some("acme"))
        .await
        .assert_ok()
        .assert_json(json!({ "data": [{ "owner_id": wiley.id, "name": "Wiley", "score": 70 }] }));
    top(Some("globex"))
        .await
        .assert_ok()
        .assert_json(json!({ "data": [{ "owner_id": gus.id, "name": "Gus", "score": 90 }] }));
    // A request that names no studio, or one that doesn't exist, is laravel-organization's 404.
    top(None).await.assert_status(404);
    top(Some("nowhere")).await.assert_status(404);
}
