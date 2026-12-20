//! With laravel-organization's `DatabasePerOrganization`: each organization's records, periods and
//! keys are in its own database, its owners are read from the central one, and the scheduled
//! commands reach each organization's database through the central list of its periods.

#![cfg(feature = "organization")]

mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use common::{Cluster, User, application, boards, cluster_with, user};
use laravel::db;
use laravel::event::Event;
use laravel::foundation::ApplicationBuilder;
use laravel::http::{Middleware, Next, Request, Response};
use laravel::model::{self, create};
use laravel::testing::prelude::*;
use laravel_leaderboard::prelude::*;
use laravel_leaderboard::testing;
use laravel_organization::prelude::*;
use laravel_organization::{DatabasePerOrganization, OrganizationServiceProvider};
use serde_json::json;

impl HasOrganizations for User {}

const ACME_KEY: &str = "acme-server-key-0123456789abcdef0123";

/// Runs a game server's request as its studio, from its key: Acme is organization 1. With a
/// database for each organization, `execute`, not `make_current`, which keeps the central one.
struct StudioOfItsKey;

impl Middleware for StudioOfItsKey {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        if request.bearer_token() != Some(ACME_KEY) {
            return Ok(next.run(request).await);
        }
        let acme = Organization::find(1).await?.expect("Acme");
        acme.execute(|| async { Ok(next.run(request).await) }).await
    }
}

/// Every `PeriodEnded`. Its listener fails unless the event's organization is current, and for
/// Acme while `failing` is set.
#[derive(Clone, Default)]
struct Listener {
    heard: Arc<Mutex<Vec<PeriodEnded>>>,
    failing: Arc<AtomicBool>,
}

/// Studios with a database each, the harness's boards and a weekly one that keeps one period,
/// the routes behind `IdentifyOrganization` by the `X-Organization` header, and `listener` on
/// `PeriodEnded`.
fn studios(url: &str, listener: &Listener) -> ApplicationBuilder {
    let listener = listener.clone();
    application(url)
        .with_envs([
            ("ORGANIZATION_PROJECTS", "false"),
            ("ORGANIZATION_RESOLVERS", "header"),
            ("LEADERBOARD_SERVER_KEYS", ACME_KEY),
        ])
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_providers(|providers| {
            providers.add(OrganizationServiceProvider::<User>::new().isolation(
                DatabasePerOrganization::new().migrations(laravel_leaderboard::migrations()),
            ));
            providers.add(
                boards()
                    .board(
                        Leaderboard::define("season")
                            .resets("0 0 * * MON")
                            .winners(2)
                            .keep_periods(1),
                    )
                    .routes::<User>()
                    .middleware(IdentifyOrganization),
            );
        })
        .with_middleware(|middleware, _| {
            middleware.append(StudioOfItsKey);
        })
        .with_events(move |events, _| {
            events.listen(move |event: Event<PeriodEnded>| {
                let listener = listener.clone();
                async move {
                    listener
                        .heard
                        .lock()
                        .unwrap()
                        .push(PeriodEnded::clone(&event));
                    let current = Organization::current().map(|organization| organization.id);
                    if current != Some(event.organization_id) {
                        return Err(laravel::Error::msg("not as its organization"));
                    }
                    if event.organization_id == 1 && listener.failing.load(Ordering::SeqCst) {
                        return Err(laravel::Error::msg("the prize service is down"));
                    }
                    Ok(())
                }
            });
        })
}

/// Acme, owned by Ana with Wiley a member, and Globex, owned by Gus: each made with its database.
async fn two_studios(cluster: &Cluster) -> (Organization, Organization, [User; 3]) {
    cluster
        .on(0, async || {
            let (ana, wiley, gus) = (user("Ana").await, user("Wiley").await, user("Gus").await);
            let acme = create!(Organization {
                name: "Acme",
                owner_id: ana.user_id()
            })
            .await
            .unwrap();
            let globex = create!(Organization {
                name: "Globex",
                owner_id: gus.user_id()
            })
            .await
            .unwrap();
            acme.add_member(&wiley, Role::Member).await.unwrap();
            (acme, globex, [ana, wiley, gus])
        })
        .await
}

/// How many rows `table` has in `organization`'s database, or with `None` in the central one.
async fn rows(cluster: &Cluster, organization: Option<&Organization>, table: &str) -> u64 {
    cluster
        .on(0, async || {
            let count = || without_organization_scope(db::table(table).count());
            match organization {
                Some(organization) => organization.execute(count).await,
                None => count().await,
            }
            .unwrap()
        })
        .await
}

#[tokio::test]
async fn each_studio_scores_and_reads_in_its_own_database_and_names_its_users_from_the_central_one()
{
    let cluster = cluster_with(1, |url, _| studios(url, &Listener::default())).await;
    let (acme, globex, [ana, wiley, gus]) = two_studios(&cluster).await;
    let app = cluster.app();

    // A player's score through the route, and a game server's for the player it names...
    app.post("/leaderboards/kills/me")
        .header("accept", "application/json")
        .header("x-organization", "acme")
        .acting_as(&wiley)
        .json(json!({ "score": 40 }))
        .await
        .assert_ok();
    app.post("/leaderboards/kills/scores")
        .header("accept", "application/json")
        .token(ACME_KEY)
        .json(json!({ "player": ana.id, "score": 70 }))
        .await
        .assert_ok();
    // ...and app code's, as each studio: by key, and once for a result delivered twice.
    cluster
        .on(0, async || {
            globex
                .execute(|| Leaderboard::of("kills").submit(&gus, 90))
                .await
                .unwrap();
            for _ in 0..2 {
                acme.execute(|| {
                    Leaderboard::of("xp")
                        .submit_for::<User>(wiley.id, 5)
                        .once("match-1")
                })
                .await
                .unwrap();
            }
        })
        .await;

    // Each studio's top, names and all from the central users table.
    let top = |studio: &str, player: &User| {
        app.get("/leaderboards/kills")
            .header("accept", "application/json")
            .header("x-organization", studio)
            .acting_as(player)
    };
    top("acme", &ana)
        .await
        .assert_ok()
        .assert_json(json!({ "data": [
        { "rank": 1, "owner_id": ana.id, "name": "Ana", "score": 70 },
        { "rank": 2, "owner_id": wiley.id, "name": "Wiley", "score": 40 },
    ] }));
    top("globex", &gus)
        .await
        .assert_ok()
        .assert_json(json!({ "data": [{ "owner_id": gus.id, "name": "Gus", "score": 90 }] }));
    app.get("/leaderboards/kills/me")
        .header("accept", "application/json")
        .header("x-organization", "acme")
        .acting_as(&wiley)
        .await
        .assert_ok()
        .assert_json(json!({ "data": { "rank": 2, "name": "Wiley" } }));

    // The assertions, as each studio from outside any.
    cluster
        .on(0, async || {
            testing::assert_score(&wiley, "xp", 5)
                .in_organization(&acme)
                .await;
            testing::assert_rank(&ana, "kills", 1)
                .in_organization(&acme)
                .await;
            testing::assert_not_ranked(&ana, "kills")
                .in_organization(&globex)
                .await;
            let owner = acme
                .execute(async || {
                    let top = Leaderboard::of("kills").top(1).await?;
                    top[0].record.owner::<User>().await
                })
                .await
                .unwrap();
            assert_eq!(owner.map(|owner| owner.name), Some("Ana".to_owned()));
        })
        .await;

    // Nothing in the central database but the list of periods; the rest in each studio's.
    assert_eq!(rows(&cluster, None, "leaderboard_records").await, 0);
    assert_eq!(rows(&cluster, None, "leaderboard_submission_keys").await, 0);
    assert_eq!(rows(&cluster, None, "leaderboard_periods").await, 3);
    assert_eq!(rows(&cluster, Some(&acme), "leaderboard_records").await, 3);
    assert_eq!(rows(&cluster, Some(&acme), "leaderboard_periods").await, 2);
    assert_eq!(
        rows(&cluster, Some(&acme), "leaderboard_submission_keys").await,
        1
    );
    assert_eq!(
        rows(&cluster, Some(&globex), "leaderboard_records").await,
        1
    );
}

#[tokio::test]
async fn each_studios_season_ends_once_in_its_database_and_the_old_one_is_pruned() {
    let listener = Listener::default();
    let cluster = cluster_with(1, |url, _| studios(url, &listener)).await;
    let (acme, globex, [ana, wiley, gus]) = two_studios(&cluster).await;
    let submit = |studio: &Organization, player: &User, score: i64| {
        let (studio, player) = (studio.clone(), player.clone());
        cluster.on(0, async move || {
            studio
                .execute(|| {
                    Leaderboard::of("season")
                        .submit(&player, score)
                        .once(format!("match-{score}"))
                })
                .await
                .unwrap();
        })
    };
    let end = |time: &str| {
        cluster.travel_to(time);
        cluster.apps[0].command("leaderboard:end-periods")
    };
    cluster.travel_to("2026-12-16T12:00:00Z");
    submit(&acme, &ana, 30).await;
    submit(&acme, &wiley, 50).await;
    submit(&globex, &gus, 20).await;

    // Within the grace, nothing; past it, each studio's own winners, as that studio.
    end("2026-12-21T00:00:30Z")
        .await
        .assert_successful()
        .assert_error_output_contains("Periods ended: 0.");
    end("2026-12-21T00:01:00Z")
        .await
        .assert_successful()
        .assert_error_output_contains("Periods ended: 2.");
    let ended: Vec<(i64, Vec<i64>)> = listener
        .heard
        .lock()
        .unwrap()
        .iter()
        .map(|event| {
            let winners = event.winners.iter().map(|winner| winner.record.score);
            (event.organization_id, winners.collect())
        })
        .collect();
    assert_eq!(ended, [(acme.id, vec![50, 30]), (globex.id, vec![20])]);
    end("2026-12-21T00:02:00Z")
        .await
        .assert_successful()
        .assert_error_output_contains("Periods ended: 0.");
    assert_eq!(listener.heard.lock().unwrap().len(), 2, "once each");
    let listed = cluster
        .on(0, async || {
            without_organization_scope(
                LeaderboardPeriod::query()
                    .filter(LeaderboardPeriod::board.eq("season"))
                    .get(),
            )
            .await
            .unwrap()
        })
        .await;
    assert!(
        listed.iter().all(|period| period.announced_at.is_some()),
        "the central list takes each studio's announcement: {listed:?}"
    );

    // A week on, Acme's season ends again; the prune drops its first one, with the records and
    // keys, from its database and from the list, and a key 30 days old from Globex's.
    submit(&acme, &ana, 10).await;
    end("2026-12-28T00:01:00Z")
        .await
        .assert_successful()
        .assert_error_output_contains("Periods ended: 1.");
    cluster.travel_to("2027-01-16T00:00:00Z");
    cluster.apps[0]
        .command("leaderboard:prune")
        .await
        .assert_successful()
        .assert_error_output_contains("Periods pruned: 1, with 2 records.")
        .assert_error_output_contains("Submission keys pruned: 3.");
    let periods = |studio: &Organization| {
        let studio = studio.clone();
        cluster.on(0, async move || {
            studio
                .execute(|| {
                    Leaderboard::of("season")
                        .periods()
                        .pluck(LeaderboardPeriod::period)
                })
                .await
                .unwrap()
        })
    };
    assert_eq!(periods(&acme).await, ["2026-12-21T00:00Z"]);
    assert_eq!(periods(&globex).await, ["2026-12-14T00:00Z"]);
    assert_eq!(rows(&cluster, Some(&acme), "leaderboard_records").await, 1);
    assert_eq!(
        rows(&cluster, Some(&acme), "leaderboard_submission_keys").await,
        1
    );
    assert_eq!(
        rows(&cluster, Some(&globex), "leaderboard_submission_keys").await,
        0
    );
    assert_eq!(rows(&cluster, None, "leaderboard_periods").await, 2);
}

#[tokio::test]
async fn a_studios_failing_listener_waits_out_its_backoff_on_the_central_list_too() {
    let listener = Listener::default();
    listener.failing.store(true, Ordering::SeqCst);
    let cluster = cluster_with(1, |url, _| studios(url, &listener)).await;
    let (acme, _, [ana, ..]) = two_studios(&cluster).await;
    cluster.travel_to("2026-12-16T12:00:00Z");
    cluster
        .on(0, async || {
            acme.execute(|| Leaderboard::of("season").submit(&ana, 30))
                .await
                .unwrap();
        })
        .await;
    let listed = async || {
        cluster
            .on(0, async || {
                without_organization_scope(LeaderboardPeriod::query().first())
                    .await
                    .unwrap()
                    .unwrap()
            })
            .await
    };

    cluster.travel_to("2026-12-21T00:01:00Z");
    cluster.apps[0]
        .command("leaderboard:end-periods")
        .await
        .assert_failed()
        .assert_error_output_contains("the prize service is down");
    let waiting = listed().await;
    assert_eq!(waiting.announced_at, None);
    assert_eq!(
        waiting.locked_until,
        Some("2026-12-21T00:02:00Z".parse().unwrap()),
        "the list waits out the studio's backoff, so the run doesn't open its database each minute"
    );
    listener.failing.store(false, Ordering::SeqCst);
    cluster.travel_to("2026-12-21T00:01:59Z");
    cluster.apps[0]
        .command("leaderboard:end-periods")
        .await
        .assert_successful()
        .assert_error_output_contains("Periods ended: 0.");
    cluster.travel_to("2026-12-21T00:02:00Z");
    cluster.apps[0]
        .command("leaderboard:end-periods")
        .await
        .assert_successful()
        .assert_error_output_contains("Periods ended: 1.");
    assert!(listed().await.announced_at.is_some());
    assert_eq!(listener.heard.lock().unwrap().len(), 2, "sent again once");
}

#[tokio::test]
async fn a_listed_period_whose_studio_has_no_row_of_it_leaves_the_list() {
    let cluster = cluster_with(1, |url, _| studios(url, &Listener::default())).await;
    let (acme, _, [ana, ..]) = two_studios(&cluster).await;
    cluster.travel_to("2026-12-16T12:00:00Z");
    // The app's transaction rolls the submission back in Acme's database, after the central
    // database listed its period.
    cluster
        .on(0, async || {
            let rolled_back = acme
                .execute(|| {
                    db::transaction(async |_| {
                        Leaderboard::of("season").submit(&ana, 30).await?;
                        Err::<(), _>(laravel::Error::msg("the match was voided"))
                    })
                })
                .await;
            assert!(rolled_back.is_err());
        })
        .await;
    assert_eq!(rows(&cluster, Some(&acme), "leaderboard_periods").await, 0);
    assert_eq!(rows(&cluster, None, "leaderboard_periods").await, 1);

    cluster.travel_to("2026-12-21T00:01:00Z");
    cluster.apps[0]
        .command("leaderboard:end-periods")
        .await
        .assert_successful()
        .assert_error_output_contains("Periods ended: 0.");
    let listed = cluster
        .on(0, async || {
            without_organization_scope(LeaderboardPeriod::query().first())
                .await
                .unwrap()
                .unwrap()
        })
        .await;
    assert!(
        listed.announced_at.is_some(),
        "nothing to send, so off the list"
    );
}
