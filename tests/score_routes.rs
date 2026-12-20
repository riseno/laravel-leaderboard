//! The score routes: the signed-in player's on boards that aren't authoritative, and the game
//! servers', with a key of `LEADERBOARD_SERVER_KEYS`; each rate-limited, each answering the
//! record, whether it changed and its rank.

mod common;

use std::collections::BTreeSet;

use common::{Cluster, User, application, boards, cluster_with, user};
use laravel::db;
use laravel::foundation::ApplicationBuilder;
use laravel::model;
use laravel::testing::{MakesHttpRequests, TestRequest, TestResponse};
use laravel_leaderboard::prelude::*;
use serde_json::{Value, json};

laravel::db::migrations!(fn cache_tables = "tests/score_routes/migrations");

const OLD_KEY: &str = "old-server-key-6b1f0c2d9e8a7b3c4d5e6f70";
const NEW_KEY: &str = "new-server-key-0f9e8d7c6b5a49382716a5b4";

/// An app with the routes, whose players sign in with the session guard, and two server keys, as
/// in the middle of a rotation.
fn app(url: &str) -> ApplicationBuilder {
    let app = application(url)
        .with_env("LEADERBOARD_SERVER_KEYS", format!("{OLD_KEY},{NEW_KEY}"))
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_providers(|providers| {
            providers.add(
                boards()
                    .board(Leaderboard::define("ranked").authoritative())
                    .routes::<User>(),
            );
        });
    #[cfg(feature = "organization")]
    let app = app.with_middleware(|middleware, _| {
        middleware.append(server_organization);
    });
    app
}

/// With organizations, a test's stand-in for what makes a request's organization current: the
/// organization a header names. A real app takes it from something the client can't choose, as
/// laravel-organization's `IdentifyOrganization` checks the player's membership, and a server's
/// from its key.
#[cfg(feature = "organization")]
#[laravel::http::middleware]
async fn server_organization(
    request: laravel::http::Request,
    next: laravel::http::Next,
) -> laravel::http::Response {
    if let Some(id) = request
        .header("x-organization-id")
        .and_then(|id| id.parse().ok())
    {
        common::organization(id, "Bow").make_current();
    }
    next.run(request).await
}

/// With organizations, the routes' player is a laravel-organization user, and the servers' route
/// takes and the reads name only the current organization's members. The organization a test
/// request names is a stand-in with no rows to be a member of, so every user is one here
/// (`tests/organizations.rs` checks the real membership).
#[cfg(feature = "organization")]
impl laravel_organization::HasOrganizations for User {
    async fn is_member_of<T: laravel_organization::Tenant>(&self, _: &T) -> laravel::Result<bool> {
        Ok(true)
    }
}

/// `n` servers whose rate limits are shared, in the database's cache table, as production's are.
fn shared(url: &str) -> ApplicationBuilder {
    app(url)
        .with_migrations(cache_tables())
        .with_env("CACHE_STORE", "database")
}

async fn served() -> Cluster {
    cluster_with(1, |url, _| app(url)).await
}

/// The player's submission to `board`, as a game client sends it, in organization 1 when there
/// are organizations.
fn mine(app: &impl MakesHttpRequests, board: &str, body: Value) -> TestRequest {
    app.post(format!("/leaderboards/{board}/me"))
        .header("accept", "application/json")
        .header("x-organization-id", "1")
        .json(body)
}

/// A game server's submission to `board` with `key`, in organization 1 when there are
/// organizations.
fn scores(app: &impl MakesHttpRequests, board: &str, key: &str, body: Value) -> TestRequest {
    app.post(format!("/leaderboards/{board}/scores"))
        .header("accept", "application/json")
        .header("x-organization-id", "1")
        .token(key)
        .json(body)
}

/// The record the database has for `player` on `board`.
async fn stored(cluster: &Cluster, board: &str, player: &User) -> Option<Record> {
    cluster
        .on(0, async || {
            Record::query()
                .filter(Record::board.eq(board) & Record::owner_id.eq(player.id.cast_signed()))
                .first()
                .await
                .unwrap()
        })
        .await
}

/// The answer's record, read back as the model.
fn answered(response: &TestResponse) -> Record {
    serde_json::from_value(response.json()["data"]["record"].clone()).unwrap()
}

#[tokio::test]
async fn a_player_submits_a_score_and_gets_the_record_whether_it_changed_and_its_rank() {
    let cluster = served().await;
    let (ada, bo) = cluster
        .on(0, async || (user("Ada").await, user("Bo").await))
        .await;
    let app = cluster.app();
    mine(app, "kills", json!({ "score": 50 }))
        .acting_as(&ada)
        .await
        .assert_ok();

    let first = mine(app, "kills", json!({ "score": 40 }))
        .acting_as(&bo)
        .await;
    first.assert_ok();
    let record = stored(&cluster, "kills", &bo).await.unwrap();
    assert_eq!(
        first.json(),
        json!({ "data": { "record": record, "changed": true, "rank": 2 } })
    );
    assert_eq!(
        (record.score, record.subscore, &record.metadata),
        (40, 0, &json!({}))
    );

    let worse = mine(app, "kills", json!({ "score": 30 }))
        .acting_as(&bo)
        .await;
    assert_eq!(answered(&worse), record, "the board keeps the best");
    assert_eq!(
        (
            &worse.json()["data"]["changed"],
            &worse.json()["data"]["rank"]
        ),
        (&json!(false), &json!(2))
    );

    let best = mine(
        app,
        "kills",
        json!({ "score": 60, "subscore": 2, "metadata": { "map": "dust" } }),
    )
    .acting_as(&bo)
    .await;
    best.assert_ok();
    let record = answered(&best);
    assert_eq!(
        (record.score, record.subscore, &record.metadata),
        (60, 2, &json!({ "map": "dust" }))
    );
    assert_eq!(
        (
            &best.json()["data"]["changed"],
            &best.json()["data"]["rank"]
        ),
        (&json!(true), &json!(1))
    );
    assert_eq!(stored(&cluster, "kills", &bo).await.unwrap(), record);

    // A board that adds up changes every time.
    for (amount, total) in [(5, 5), (7, 12)] {
        let added = mine(app, "xp", json!({ "score": amount }))
            .acting_as(&ada)
            .await;
        assert_eq!(answered(&added).score, total);
        assert_eq!(added.json()["data"]["changed"], json!(true));
    }
}

#[tokio::test]
async fn an_authoritative_board_refuses_a_player_before_anything_else() {
    let cluster = cluster_with(1, |url, _| {
        app(url).with_env("LEADERBOARD_PLAYER_SUBMITS_PER_MINUTE", "1")
    })
    .await;
    let taylor = cluster.on(0, async || user("Taylor").await).await;

    for body in [json!({ "score": 10 }), json!({ "score": "lots" })] {
        let refused = mine(cluster.app(), "ranked", body).acting_as(&taylor).await;
        refused.assert_status(403);
        assert_eq!(
            refused.json(),
            json!({
                "message": "Scores on this leaderboard come from the game's servers.",
                "error": "authoritative_board",
                "board": "ranked",
            })
        );
    }
    assert_eq!(stored(&cluster, "ranked", &taylor).await, None);
    mine(cluster.app(), "kills", json!({ "score": 10 }))
        .acting_as(&taylor)
        .await
        .assert_ok();
}

#[tokio::test]
async fn a_score_the_board_refuses_or_a_body_of_the_wrong_type_is_a_422() {
    let cluster = served().await;
    let taylor = cluster.on(0, async || user("Taylor").await).await;
    let app = cluster.app();

    let out = mine(app, "bounded", json!({ "score": 101 }))
        .acting_as(&taylor)
        .await;
    out.assert_status(422);
    assert_eq!(
        out.json(),
        json!({
            "message": "That score isn't allowed on this leaderboard.",
            "error": "score_out_of_range",
            "score": 101,
            "min": 0,
            "max": 100,
        })
    );

    let metadata = json!({ "notes": "x".repeat(4_100) });
    let big = mine(app, "kills", json!({ "score": 1, "metadata": metadata }))
        .acting_as(&taylor)
        .await;
    big.assert_status(422);
    assert_eq!(
        big.json(),
        json!({ "message": "That's too much metadata.", "error": "invalid_leaderboard_input" })
    );

    for (body, field) in [
        (json!({ "score": "lots" }), "score"),
        (json!({}), "score"),
        (json!({ "score": 1, "subscore": 1.5 }), "subscore"),
    ] {
        mine(app, "kills", body.clone())
            .acting_as(&taylor)
            .await
            .assert_status(422)
            .assert_invalid(&[field]);
    }
    assert_eq!(stored(&cluster, "kills", &taylor).await, None);
    assert_eq!(stored(&cluster, "bounded", &taylor).await, None);
}

#[tokio::test]
async fn a_guest_is_refused_and_an_unknown_board_is_a_404() {
    let cluster = served().await;
    let taylor = cluster.on(0, async || user("Taylor").await).await;
    let app = cluster.app();
    mine(app, "kills", json!({ "score": 10 }))
        .await
        .assert_status(401);

    let unknown = json!({
        "message": "We can't find that leaderboard.",
        "error": "unknown_board",
        "board": "nope",
    });
    let player = mine(app, "nope", json!({ "score": 10 }))
        .acting_as(&taylor)
        .await;
    player.assert_status(404);
    assert_eq!(player.json(), unknown);
    let server = scores(
        app,
        "nope",
        OLD_KEY,
        json!({ "player": taylor.id, "score": 10 }),
    )
    .await;
    server.assert_status(404);
    assert_eq!(server.json(), unknown);
}

#[tokio::test]
async fn the_players_route_is_in_the_web_group_and_the_servers_outside_it() {
    let cluster = served().await;
    let taylor = cluster.on(0, async || user("Taylor").await).await;
    let app = cluster.app();

    // Another site's page can't submit for a signed-in player...
    mine(app, "kills", json!({ "score": 10 }))
        .acting_as(&taylor)
        .header("sec-fetch-site", "cross-site")
        .await
        .assert_status(403)
        .assert_header("x-csrf-error", "token-mismatch");
    let player = mine(app, "kills", json!({ "score": 10 }))
        .acting_as(&taylor)
        .await;
    player.assert_ok();
    assert!(player.cookie("XSRF-TOKEN").is_some(), "the web group's");

    // ...and a server has no session or CSRF token to send.
    let server = scores(
        app,
        "kills",
        OLD_KEY,
        json!({ "player": taylor.id, "score": 20 }),
    )
    .header("sec-fetch-site", "cross-site")
    .await;
    server.assert_ok();
    assert_eq!(server.header("set-cookie"), None, "no session");
}

#[tokio::test]
async fn a_player_is_limited_on_each_board_and_other_players_are_not() {
    let cluster = cluster_with(1, |url, _| {
        app(url).with_env("LEADERBOARD_PLAYER_SUBMITS_PER_MINUTE", "3")
    })
    .await;
    cluster.travel_to("2026-12-19T10:00:00Z");
    let (ada, bo) = cluster
        .on(0, async || (user("Ada").await, user("Bo").await))
        .await;
    let app = cluster.app();
    let submit = |board: &str, player: &User, score: i64| {
        mine(app, board, json!({ "score": score })).acting_as(player)
    };

    for score in 1..=3 {
        submit("kills", &ada, score).await.assert_ok();
    }
    let limited = submit("kills", &ada, 4).await;
    limited.assert_status(429);
    assert!(limited.header("retry-after").is_some());
    assert_eq!(stored(&cluster, "kills", &ada).await.unwrap().score, 3);

    submit("kills", &bo, 1).await.assert_ok();
    submit("rating", &ada, 1).await.assert_ok();

    // A limit of 3 a minute gives one back every 20 seconds.
    cluster.travel_to("2026-12-19T10:00:20Z");
    submit("kills", &ada, 5).await.assert_ok();
    submit("kills", &ada, 6).await.assert_status(429);
}

#[tokio::test]
async fn a_game_server_submits_for_a_player_with_either_key_even_to_an_authoritative_board() {
    let cluster = served().await;
    let (ada, bo) = cluster
        .on(0, async || (user("Ada").await, user("Bo").await))
        .await;
    let app = cluster.app();

    let first = scores(
        app,
        "ranked",
        OLD_KEY,
        json!({ "player": ada.id, "score": 70 }),
    )
    .await;
    first.assert_ok();
    let record = stored(&cluster, "ranked", &ada).await.unwrap();
    assert_eq!(
        first.json(),
        json!({ "data": { "record": record, "changed": true, "rank": 1 } })
    );

    let second = scores(
        app,
        "ranked",
        NEW_KEY,
        json!({ "player": bo.id, "score": 80, "subscore": 4, "metadata": { "match": 812 } }),
    )
    .await;
    second.assert_ok();
    let record = answered(&second);
    assert_eq!(
        (
            record.owner_id,
            record.score,
            record.subscore,
            &record.metadata
        ),
        (bo.id.cast_signed(), 80, 4, &json!({ "match": 812 }))
    );
    assert_eq!(second.json()["data"]["rank"], json!(1));
    assert_eq!(stored(&cluster, "ranked", &bo).await.unwrap(), record);
}

#[tokio::test]
async fn a_server_without_one_of_the_keys_whole_is_refused_and_told_nothing_more() {
    let refusal =
        json!({ "message": "That server key isn't valid.", "error": "unknown_server_key" });
    let cluster = served().await;
    let taylor = cluster.on(0, async || user("Taylor").await).await;
    let body = json!({ "player": taylor.id, "score": 10 });
    let post = || {
        cluster
            .app()
            .post("/leaderboards/kills/scores")
            .header("accept", "application/json")
            .json(body.clone())
    };

    for request in [
        post().token("wrong-server-key-0123456789abcdef0123"),
        post().token(&OLD_KEY[..OLD_KEY.len() - 1]),
        post().token(format!("{NEW_KEY}0")),
        post().token(OLD_KEY.to_uppercase()),
        post().header("authorization", format!("Basic {OLD_KEY}")),
        post(),
    ] {
        let refused = request.await;
        refused.assert_status(401);
        assert_eq!(refused.json(), refusal);
    }
    assert_eq!(stored(&cluster, "kills", &taylor).await, None);

    // With no keys set, every request is refused.
    let unset = cluster_with(1, |url, _| app(url).with_env("LEADERBOARD_SERVER_KEYS", "")).await;
    let refused = scores(unset.app(), "kills", OLD_KEY, body.clone()).await;
    refused.assert_status(401);
    assert_eq!(refused.json(), refusal);
}

#[tokio::test]
async fn a_server_names_a_player_that_exists_by_its_key() {
    let cluster = served().await;
    let taylor = cluster.on(0, async || user("Taylor").await).await;
    let app = cluster.app();

    let missing = scores(
        app,
        "kills",
        OLD_KEY,
        json!({ "player": taylor.id + 1_000, "score": 10 }),
    )
    .await;
    missing.assert_status(422);
    assert_eq!(
        missing.json(),
        json!({ "message": "We can't find that player.", "error": "invalid_leaderboard_input" })
    );
    for (body, field) in [
        (json!({ "player": "Taylor", "score": 10 }), "player"),
        (json!({ "score": 10 }), "player"),
        (json!({ "player": taylor.id }), "score"),
    ] {
        scores(app, "kills", OLD_KEY, body)
            .await
            .assert_status(422)
            .assert_invalid(&[field]);
    }
    assert_eq!(stored(&cluster, "kills", &taylor).await, None);
}

#[tokio::test]
async fn a_server_key_is_limited_under_its_hash() {
    let cluster = cluster_with(1, |url, _| {
        shared(url).with_env("LEADERBOARD_SERVER_SUBMITS_PER_MINUTE", "2")
    })
    .await;
    let taylor = cluster.on(0, async || user("Taylor").await).await;
    let app = cluster.app();
    let submit = |key: &str| scores(app, "xp", key, json!({ "player": taylor.id, "score": 1 }));

    submit(OLD_KEY).await.assert_ok();
    submit(OLD_KEY).await.assert_ok();
    submit(OLD_KEY).await.assert_status(429);
    submit(NEW_KEY).await.assert_ok();
    assert_eq!(stored(&cluster, "xp", &taylor).await.unwrap().score, 3);

    let keys: Vec<String> = cluster
        .on(0, async || db::table("cache").pluck("key").await.unwrap())
        .await;
    assert_eq!(keys.len(), 2, "a count for each key: {keys:?}");
    for key in &keys {
        assert!(
            !key.contains(OLD_KEY) && !key.contains(NEW_KEY),
            "the cache holds no key: {key}"
        );
    }
}

#[tokio::test]
async fn the_limits_hold_across_servers_at_once() {
    let cluster = cluster_with(4, |url, _| {
        shared(url)
            .with_env("LEADERBOARD_PLAYER_SUBMITS_PER_MINUTE", "5")
            .with_env("LEADERBOARD_SERVER_SUBMITS_PER_MINUTE", "5")
    })
    .await;
    let taylor = cluster.on(0, async || user("Taylor").await).await;
    let (player, server) = (taylor.clone(), taylor.id);
    let apps = cluster.apps.clone();
    let mut statuses = cluster
        .race(12, move |i| {
            let (app, player) = (apps[i % apps.len()].clone(), player.clone());
            Box::pin(async move {
                mine(&app, "xp", json!({ "score": 1 }))
                    .acting_as(&player)
                    .await
                    .status()
            })
        })
        .await;
    let apps = cluster.apps.clone();
    statuses.extend(
        cluster
            .race(12, move |i| {
                let app = apps[i % apps.len()].clone();
                Box::pin(async move {
                    scores(
                        &app,
                        "lives",
                        OLD_KEY,
                        json!({ "player": server, "score": 1 }),
                    )
                    .await
                    .status()
                })
            })
            .await,
    );
    let (players, servers) = statuses.split_at(12);
    for (who, statuses) in [("player", players), ("server", servers)] {
        let count = |code| {
            statuses
                .iter()
                .filter(|status| status.as_u16() == code)
                .count()
        };
        assert_eq!((count(200), count(429)), (5, 7), "{who}: {statuses:?}");
    }
    assert_eq!(stored(&cluster, "xp", &taylor).await.unwrap().score, 5);
    assert_eq!(stored(&cluster, "lives", &taylor).await.unwrap().score, -5);
}

#[tokio::test]
async fn servers_adding_up_one_record_at_once_each_get_their_own_total() {
    let cluster = cluster_with(4, |url, _| app(url)).await;
    let taylor = cluster.on(0, async || user("Taylor").await).await;
    let player = taylor.id;
    let apps = cluster.apps.clone();
    let answers = cluster
        .race(24, move |i| {
            let app = apps[i % apps.len()].clone();
            let key = if i % 2 == 0 { OLD_KEY } else { NEW_KEY };
            Box::pin(async move {
                let response =
                    scores(&app, "xp", key, json!({ "player": player, "score": i + 1 })).await;
                response.assert_ok();
                response.json()["data"].clone()
            })
        })
        .await;

    let total = (1..=24).sum::<i64>();
    let totals: BTreeSet<i64> = answers
        .iter()
        .map(|answer| answer["record"]["score"].as_i64().unwrap())
        .collect();
    assert_eq!(
        totals.len(),
        24,
        "each write saw the ones before it: {totals:?}"
    );
    assert_eq!(totals.last(), Some(&total));
    assert!(
        answers
            .iter()
            .all(|answer| answer["changed"] == json!(true) && answer["rank"] == json!(1))
    );
    assert_eq!(stored(&cluster, "xp", &taylor).await.unwrap().score, total);
}

#[cfg(feature = "organization")]
mod organizations {
    use laravel::model::create;
    use laravel_organization::prelude::*;
    use laravel_organization::{IdentifyOrganization, OrganizationServiceProvider};

    use super::*;

    /// Players' requests behind `IdentifyOrganization`, which the `X-Organization` header names.
    fn organized(url: &str) -> ApplicationBuilder {
        app(url)
            .with_envs([
                ("ORGANIZATION_PROJECTS", "false"),
                ("ORGANIZATION_RESOLVERS", "header"),
            ])
            .with_providers(|providers| {
                providers.add(OrganizationServiceProvider::<User>::new());
            })
            .with_middleware(|middleware, _| {
                middleware.web(|web| {
                    web.append(IdentifyOrganization);
                });
            })
    }

    #[tokio::test]
    async fn the_routes_write_in_the_requests_organization_and_a_server_needs_one() {
        let cluster = cluster_with(1, |url, _| organized(url)).await;
        let (ada, bo, bow) = cluster
            .on(0, async || {
                let (ada, bo) = (user("Ada").await, user("Bo").await);
                let owner_id = ada.id.cast_signed();
                let bow = create!(Organization {
                    name: "Bow",
                    owner_id
                })
                .await
                .unwrap();
                create!(Organization {
                    name: "Leith",
                    owner_id
                })
                .await
                .unwrap();
                bow.add_member(&bo, Role::Member).await.unwrap();
                (ada, bo, bow)
            })
            .await;
        assert_eq!(bow.id, 1, "the organization the servers' requests name");
        let app = cluster.app();
        let played = async |player: &User, organization: &str, score: i64| {
            let response = mine(app, "kills", json!({ "score": score }))
                .header("x-organization", organization)
                .acting_as(player)
                .await;
            response.assert_ok();
            (
                answered(&response).organization_id,
                response.json()["data"]["rank"].clone(),
            )
        };

        // Ada's 90 is Leith's, so Bo's 40 is first in Bow...
        assert_eq!(played(&ada, "leith", 90).await, (2, json!(1)));
        assert_eq!(played(&bo, "bow", 40).await, (1, json!(1)));
        // ...until a server's 50 for Ada in Bow.
        let servers = scores(
            app,
            "kills",
            OLD_KEY,
            json!({ "player": ada.id, "score": 50 }),
        )
        .await;
        servers.assert_ok();
        assert_eq!(answered(&servers).organization_id, 1);
        assert_eq!(played(&bo, "bow", 45).await, (1, json!(2)));

        // A server's score with no organization current is refused, not put in organization 0.
        app.post("/leaderboards/kills/scores")
            .header("accept", "application/json")
            .token(OLD_KEY)
            .json(json!({ "player": bo.id, "score": 10 }))
            .await
            .assert_status(500);
        let organizations: Vec<i64> = cluster
            .on(0, async || {
                laravel_organization::without_organization_scope(
                    Record::query().pluck(Record::organization_id),
                )
                .await
                .unwrap()
            })
            .await;
        assert_eq!(organizations.len(), 3);
        assert!(!organizations.contains(&0), "{organizations:?}");
    }
}
