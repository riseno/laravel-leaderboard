//! A whole season, as an app and its players see it, through the public API and the routes:
//! scores from app code, the player's route and a game server's; the top, a player's standing
//! and the players around them, read in code and over HTTP; the week's end and its
//! `PeriodEnded`; the past week read back; and the prune. With the `organization` feature, the
//! season is one organization's.

mod common;

use std::sync::{Arc, Mutex};

use common::{Cluster, User, application, cluster_with, user};
use laravel::event::Event;
use laravel::foundation::ApplicationBuilder;
use laravel::http::{Next, Request, Response};
use laravel::model;
use laravel::testing::{MakesConsoleRequests, MakesHttpRequests, TestRequest};
use laravel_leaderboard::prelude::*;
use laravel_leaderboard::testing;
use serde_json::{Value, json};

const SERVER_KEY: &str = "season-server-key-9d4c2b7e1f6a3c8d0e5b";

/// The season's organization: Bow with the `organization` feature, none without.
const ORGANIZATION: i64 = if cfg!(feature = "organization") { 1 } else { 0 };

/// Every `PeriodEnded` the app heard.
type Heard = Arc<Mutex<Vec<PeriodEnded>>>;

/// An app with a weekly board of three winners that keeps two weeks, the routes, the session
/// guard for players, a server key, and a listener that keeps every `PeriodEnded`.
fn app(url: &str, heard: &Heard) -> ApplicationBuilder {
    let heard = heard.clone();
    let app = application(url)
        .with_env("LEADERBOARD_SERVER_KEYS", SERVER_KEY)
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_providers(|providers| {
            providers.add(
                LeaderboardServiceProvider::new()
                    .board(
                        Leaderboard::define("weekly-kills")
                            .resets("0 0 * * MON")
                            .winners(3)
                            .keep_periods(2),
                    )
                    .routes::<User>(),
            );
        })
        .with_middleware(|middleware, _| {
            middleware.append(in_the_season);
        })
        .with_events(move |events, _| {
            events.listen(move |event: Event<PeriodEnded>| {
                let heard = heard.clone();
                async move { heard.lock().unwrap().push(PeriodEnded::clone(&event)) }
            });
        });
    #[cfg(feature = "organization")]
    let app = app
        .with_env("ORGANIZATION_PROJECTS", "false")
        .with_providers(|providers| {
            providers.add(laravel_organization::OrganizationServiceProvider::<User>::new());
        });
    app
}

#[cfg(feature = "organization")]
impl laravel_organization::HasOrganizations for User {}

/// Makes the season's organization current, as an app's middleware does for each request
/// (laravel-organization 0.3's `IdentifyOrganization::guests()` will): Bow, with the feature.
async fn in_season() {
    #[cfg(feature = "organization")]
    laravel_organization::Organization::find(ORGANIZATION)
        .await
        .unwrap()
        .expect("Bow")
        .make_current();
}

#[laravel::http::middleware]
async fn in_the_season(request: Request, next: Next) -> Response {
    in_season().await;
    next.run(request).await
}

/// Runs `work` in the season's organization, as app code does.
async fn on<T>(cluster: &Cluster, work: impl AsyncFnOnce() -> T) -> T {
    cluster
        .on(0, async || {
            in_season().await;
            work().await
        })
        .await
}

/// A request that expects JSON, as a game client's does.
fn get(cluster: &Cluster, uri: &str) -> TestRequest {
    cluster.app().get(uri).header("accept", "application/json")
}

/// A submission to `uri` that expects JSON.
fn post(cluster: &Cluster, uri: &str, body: Value) -> TestRequest {
    cluster
        .app()
        .post(uri)
        .header("accept", "application/json")
        .json(body)
}

/// What a read's standings say: each rank, owner and score.
fn ranks(standings: &[Standing]) -> Vec<(u64, i64, i64)> {
    standings
        .iter()
        .map(|standing| {
            (
                standing.rank,
                standing.record.owner_id,
                standing.record.score,
            )
        })
        .collect()
}

/// The same of a route's standings.
fn shown(data: &Value) -> Vec<(u64, i64, i64)> {
    data.as_array()
        .unwrap()
        .iter()
        .map(|standing| {
            (
                standing["rank"].as_u64().unwrap(),
                standing["owner_id"].as_i64().unwrap(),
                standing["score"].as_i64().unwrap(),
            )
        })
        .collect()
}

fn id(player: &User) -> i64 {
    player.id.cast_signed()
}

#[tokio::test]
async fn a_season_from_its_first_score_to_the_prune() {
    let heard = Heard::default();
    let cluster = cluster_with(1, |url, _| app(url, &heard)).await;
    let heard = || heard.lock().unwrap().clone();
    let end_periods = async |ended: &str| {
        cluster
            .app()
            .command("leaderboard:end-periods")
            .await
            .assert_successful()
            .assert_error_output_contains(&format!("Periods ended: {ended}."));
    };
    cluster.travel_to("2026-12-14T09:00:00Z");
    let [ada, bo, cy, dee, eve] = cluster
        .on(0, async || {
            let players = [
                user("Ada").await,
                user("Bo").await,
                user("Cy").await,
                user("Dee").await,
                user("Eve").await,
            ];
            #[cfg(feature = "organization")]
            {
                use laravel_organization::{Role, Tenant};

                let owner_id = id(&players[0]);
                let bow = laravel::model::create!(laravel_organization::Organization {
                    name: "Bow",
                    owner_id
                })
                .await
                .unwrap();
                for player in &players[1..] {
                    bow.add_member(player, Role::Member).await.unwrap();
                }
            }
            players
        })
        .await;

    // Scores from app code, the player's route and a game server's...
    let bos = on(&cluster, async || {
        let board = Leaderboard::of("weekly-kills");
        board.submit(&ada, 120).await.unwrap();
        board.submit(&bo, 90).await.unwrap()
    })
    .await;
    assert_eq!(
        (bos.record.period.as_str(), bos.record.organization_id),
        ("2026-12-14T00:00Z", ORGANIZATION)
    );
    let cys = post(
        &cluster,
        "/leaderboards/weekly-kills/me",
        json!({ "score": 100 }),
    )
    .acting_as(&cy)
    .await;
    cys.assert_ok();
    assert_eq!(
        (&cys.json()["data"]["changed"], &cys.json()["data"]["rank"]),
        (&json!(true), &json!(2))
    );
    let dees = post(
        &cluster,
        "/leaderboards/weekly-kills/scores",
        json!({ "player": dee.id, "score": 100, "subscore": 5 }),
    )
    .token(SERVER_KEY)
    .await;
    dees.assert_ok();
    assert_eq!(
        dees.json()["data"]["rank"],
        json!(2),
        "a tie of scores goes to the better subscore"
    );
    // ...and the best kept: Bo's 130 leads, and his 80 changes nothing.
    cluster.travel_to("2026-12-15T18:00:00Z");
    for (score, changed) in [(130, true), (80, false)] {
        let answer = post(
            &cluster,
            "/leaderboards/weekly-kills/me",
            json!({ "score": score }),
        )
        .acting_as(&bo)
        .await
        .json();
        assert_eq!(
            (&answer["data"]["changed"], &answer["data"]["rank"]),
            (&json!(changed), &json!(1)),
            "{score}"
        );
        assert_eq!(answer["data"]["record"]["score"], json!(130));
    }

    // Midweek, in code...
    cluster.travel_to("2026-12-16T12:00:00Z");
    let (top, dee_standing, around_dee, friends, count, next_reset, periods) =
        on(&cluster, async || {
            let board = Leaderboard::of("weekly-kills");
            (
                board.top(10).await.unwrap(),
                board.rank_of(&dee).await.unwrap().unwrap(),
                board.around(&dee, 1).await.unwrap(),
                board
                    .only::<User>([ada.id, cy.id, eve.id])
                    .top(10)
                    .await
                    .unwrap(),
                board.count().await.unwrap(),
                board.next_reset().await.unwrap(),
                board.periods().get().await.unwrap(),
            )
        })
        .await;
    assert_eq!(
        ranks(&top),
        [
            (1, id(&bo), 130),
            (2, id(&ada), 120),
            (3, id(&dee), 100),
            (4, id(&cy), 100)
        ]
    );
    assert_eq!(dee_standing, top[2]);
    assert_eq!(around_dee, top[1..4]);
    assert_eq!(
        ranks(&friends),
        [(1, id(&ada), 120), (2, id(&cy), 100)],
        "ranked among the friends who have a score"
    );
    assert_eq!(count, 4);
    assert_eq!(next_reset, Some("2026-12-21T00:00:00Z".parse().unwrap()));
    assert_eq!(periods.len(), 1);
    assert_eq!(
        (periods[0].period.as_str(), periods[0].announced_at),
        ("2026-12-14T00:00Z", None)
    );

    // ...over HTTP, the same...
    let read = get(&cluster, "/leaderboards/weekly-kills").await;
    read.assert_ok();
    let read = read.json();
    assert_eq!(shown(&read["data"]), ranks(&top));
    let names: Vec<&str> = read["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|standing| standing["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Bo", "Ada", "Dee", "Cy"]);
    let mine = get(&cluster, "/leaderboards/weekly-kills/me")
        .acting_as(&dee)
        .await
        .json();
    assert_eq!(shown(&json!([mine["data"]])), ranks(&[dee_standing]));
    let around = get(&cluster, "/leaderboards/weekly-kills/around-me?n=1")
        .acting_as(&dee)
        .await
        .json();
    assert_eq!(shown(&around["data"]), ranks(&around_dee));
    get(&cluster, "/leaderboards/weekly-kills/me")
        .acting_as(&eve)
        .await
        .assert_status(404);

    // ...and as the app's own tests check it.
    on(&cluster, async || {
        testing::assert_score(&bo, "weekly-kills", 130).await;
        testing::assert_rank(&dee, "weekly-kills", 3).await;
        testing::assert_not_ranked(&eve, "weekly-kills").await;
    })
    .await;

    // Eve's first score, half a minute into the next week, is that week's; the week before
    // isn't over until the grace has passed.
    cluster.travel_to("2026-12-21T00:00:30Z");
    let eves = post(
        &cluster,
        "/leaderboards/weekly-kills/me",
        json!({ "score": 500 }),
    )
    .acting_as(&eve)
    .await
    .json();
    assert_eq!(
        (&eves["data"]["record"]["period"], &eves["data"]["rank"]),
        (&json!("2026-12-21T00:00Z"), &json!(1))
    );
    end_periods("0").await;
    assert!(heard().is_empty());

    // A minute past the reset, the week ends once, its winners as the reads rank them.
    cluster.travel_to("2026-12-21T00:01:00Z");
    end_periods("1").await;
    end_periods("0").await;
    let last_week = on(&cluster, async || {
        Leaderboard::of("weekly-kills")
            .previous()
            .top(3)
            .await
            .unwrap()
    })
    .await;
    assert_eq!(last_week, top[..3]);
    let ended = heard();
    assert_eq!(ended.len(), 1);
    let event = &ended[0];
    assert_eq!(
        (
            event.board.as_str(),
            event.period.period.as_str(),
            event.organization_id
        ),
        ("weekly-kills", "2026-12-14T00:00Z", ORGANIZATION)
    );
    assert_eq!(event.winners, last_week);
    assert_eq!(
        event.key(&event.winners[0]),
        format!(
            "leaderboard:{ORGANIZATION}:weekly-kills:2026-12-14T00:00Z:users:{}",
            bo.id
        )
    );

    // The week that ended, read back by `previous` and by its key, and the new one.
    for period in ["previous", "2026-12-14T00:00Z"] {
        let read = get(
            &cluster,
            &format!("/leaderboards/weekly-kills?period={period}"),
        )
        .await
        .json();
        assert_eq!(shown(&read["data"]), ranks(&top), "{period}");
        let mine = get(
            &cluster,
            &format!("/leaderboards/weekly-kills/me?period={period}"),
        )
        .acting_as(&dee)
        .await
        .json();
        assert_eq!(mine["data"]["rank"], json!(3), "{period}");
    }
    let then = on(&cluster, async || {
        Leaderboard::of("weekly-kills")
            .period("2026-12-14T00:00Z")
            .rank_of(&cy)
            .await
            .unwrap()
    })
    .await;
    assert_eq!(then, Some(top[3].clone()));
    let now = get(&cluster, "/leaderboards/weekly-kills").await.json();
    assert_eq!(shown(&now["data"]), [(1, id(&eve), 500)]);

    // Two more weeks, the first ended by the app's test helper, the second by the task...
    cluster.travel_to("2026-12-28T10:00:00Z");
    on(&cluster, async || {
        Leaderboard::of("weekly-kills")
            .submit(&ada, 10)
            .await
            .unwrap();
        testing::end_periods().await;
    })
    .await;
    cluster.travel_to("2027-01-04T00:01:00Z");
    end_periods("1").await;
    let winners: Vec<_> = heard()
        .iter()
        .map(|event| (event.period.period.clone(), ranks(&event.winners)))
        .collect();
    assert_eq!(
        winners,
        [
            ("2026-12-14T00:00Z".to_owned(), ranks(&top[..3])),
            ("2026-12-21T00:00Z".to_owned(), vec![(1, id(&eve), 500)]),
            ("2026-12-28T00:00Z".to_owned(), vec![(1, id(&ada), 10)]),
        ]
    );

    // ...then the prune keeps the newest two, and the oldest goes with its records.
    cluster
        .app()
        .command("leaderboard:prune")
        .await
        .assert_successful()
        .assert_error_output_contains("Periods pruned: 1, with 4 records.");
    let (periods, pruned, kept) = on(&cluster, async || {
        let board = Leaderboard::of("weekly-kills");
        (
            board.periods().get().await.unwrap(),
            board.period("2026-12-14T00:00Z").count().await.unwrap(),
            board.period("2026-12-21T00:00Z").top(10).await.unwrap(),
        )
    })
    .await;
    let periods: Vec<&str> = periods
        .iter()
        .map(|period| period.period.as_str())
        .collect();
    assert_eq!(periods, ["2026-12-28T00:00Z", "2026-12-21T00:00Z"]);
    assert_eq!(pruned, 0);
    assert_eq!(ranks(&kept), [(1, id(&eve), 500)]);
}
