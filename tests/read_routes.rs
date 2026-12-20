//! The read routes: the top for anyone a page at a time, and the signed-in player's standing and
//! the players around them, in any period, as JSON.

mod common;

use common::{Cluster, User, application, boards, cluster_with, team, user};
use laravel::foundation::ApplicationBuilder;
use laravel::model;
use laravel::testing::{MakesHttpRequests, TestRequest};
use laravel_leaderboard::prelude::*;
use serde_json::{Value, json};

/// An app with the routes, whose players sign in with the session guard.
fn app(url: &str) -> ApplicationBuilder {
    application(url)
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_providers(|providers| {
            providers.add(boards().routes::<User>());
        })
}

// With organizations, the routes' player is a laravel-organization user too; no organization is
// current in these tests, so the reads are organization 0's.
#[cfg(feature = "organization")]
impl laravel_organization::HasOrganizations for User {}

async fn served() -> Cluster {
    cluster_with(1, |url, _| app(url)).await
}

/// A request to `uri` that expects JSON, as a game client's does.
fn get(cluster: &Cluster, uri: &str) -> TestRequest {
    cluster.app().get(uri).header("accept", "application/json")
}

/// `standing` as the routes show it.
fn shown(standing: &Standing, name: Option<&str>) -> Value {
    let record = &standing.record;
    json!({
        "rank": standing.rank,
        "owner_id": record.owner_id,
        "name": name,
        "score": record.score,
        "subscore": record.subscore,
        "metadata": record.metadata,
        "reached_at": record.reached_at,
    })
}

#[tokio::test]
async fn anyone_reads_the_top_a_page_at_a_time() {
    let cluster = served().await;
    let top = cluster
        .on(0, async || {
            let kills = Leaderboard::of("kills");
            for (name, score) in [("Ada", 40), ("Bo", 30), ("Cy", 10)] {
                let player = user(name).await;
                kills
                    .submit(&player, score)
                    .metadata(json!({ "map": name }))
                    .await
                    .unwrap();
            }
            // A team, whose key is Ada's.
            kills.submit(&team("Reds").await, 20).await.unwrap();
            kills.top(10).await.unwrap()
        })
        .await;

    let page = get(&cluster, "/leaderboards/kills?page=2&per_page=2").await;
    page.assert_ok();
    assert_eq!(
        page.json(),
        json!({
            "data": [shown(&top[2], None), shown(&top[3], Some("Cy"))],
            "page": 2,
            "per_page": 2,
        }),
        "a team has no name on the routes of users"
    );
    let first = get(&cluster, "/leaderboards/kills").await.json();
    assert_eq!(
        (&first["page"], &first["per_page"]),
        (&json!(1), &json!(25))
    );
    assert_eq!(first["data"][0], shown(&top[0], Some("Ada")));
    assert_eq!(first["data"][2], shown(&top[2], None), "not Ada's name");
    assert_eq!(first["data"].as_array().unwrap().len(), 4);
    // An app's own route shows standings as the routes do.
    let rendered = cluster
        .on(0, async || Standing::to_json::<User>(&top).await.unwrap())
        .await;
    assert_eq!(rendered, first["data"]);

    // A number out of range is its nearest bound, and one that isn't a number the default...
    for (query, page, per_page, shows) in [
        ("per_page=500", 1, 100, 4),
        ("per_page=0", 1, 1, 1),
        ("page=-1&per_page=-3", 1, 1, 1),
        ("page=0&per_page=3", 1, 3, 3),
        ("page=x&per_page=abc", 1, 25, 4),
        ("page=99", 99, 25, 0),
    ] {
        let read = get(&cluster, &format!("/leaderboards/kills?{query}")).await;
        read.assert_ok();
        let read = read.json();
        assert_eq!(
            (&read["page"], &read["per_page"]),
            (&json!(page), &json!(per_page)),
            "{query}"
        );
        assert_eq!(read["data"].as_array().unwrap().len(), shows, "{query}");
    }
}

#[tokio::test]
async fn the_signed_in_player_reads_their_standing_and_the_players_around_them() {
    let cluster = served().await;
    let (players, top) = cluster
        .on(0, async || {
            let mut players = Vec::new();
            for i in 0..13 {
                let player = user(&format!("P{i}")).await;
                Leaderboard::of("kills")
                    .submit(&player, 130 - i * 10)
                    .await
                    .unwrap();
                players.push(player);
            }
            (players, Leaderboard::of("kills").top(20).await.unwrap())
        })
        .await;
    let me = &players[6];
    let named = |rank: usize| shown(&top[rank - 1], Some(&format!("P{}", rank - 1)));

    let mine = get(&cluster, "/leaderboards/kills/me").acting_as(me).await;
    mine.assert_ok();
    assert_eq!(mine.json(), json!({ "data": named(7) }));

    let around = get(&cluster, "/leaderboards/kills/around-me?n=1")
        .acting_as(me)
        .await;
    around.assert_ok();
    assert_eq!(
        around.json(),
        json!({ "data": [named(6), named(7), named(8)] })
    );
    for (query, ranks) in [
        ("", 2..=12),
        ("?n=abc", 2..=12),
        ("?n=500", 1..=13),
        ("?n=-1", 7..=7),
    ] {
        let read = get(&cluster, &format!("/leaderboards/kills/around-me{query}"))
            .acting_as(me)
            .await
            .json();
        let shows: Vec<Value> = ranks.map(&named).collect();
        assert_eq!(read, json!({ "data": shows }), "{query:?}");
    }
}

#[tokio::test]
async fn a_guest_is_refused_the_players_routes_and_a_player_without_a_score_is_not_ranked() {
    let cluster = served().await;
    let newcomer = cluster.on(0, async || user("Newcomer").await).await;
    for uri in ["/leaderboards/kills/me", "/leaderboards/kills/around-me"] {
        get(&cluster, uri).await.assert_status(401);
    }

    let mine = get(&cluster, "/leaderboards/kills/me")
        .acting_as(&newcomer)
        .await;
    mine.assert_status(404);
    assert_eq!(
        mine.json(),
        json!({ "message": "You don't have a score on this leaderboard yet.", "error": "not_ranked" })
    );
    let around = get(&cluster, "/leaderboards/kills/around-me")
        .acting_as(&newcomer)
        .await;
    around.assert_ok();
    assert_eq!(around.json(), json!({ "data": [] }));
}

#[tokio::test]
async fn period_reads_the_previous_period_or_one_by_its_key() {
    let cluster = served().await;
    let (ada, bo) = cluster
        .on(0, async || (user("Ada").await, user("Bo").await))
        .await;
    let weekly = Leaderboard::of("weekly");
    cluster.travel_to("2026-12-15T12:00:00Z");
    cluster
        .on(0, async || {
            weekly.submit(&ada, 50).await.unwrap();
            weekly.submit(&bo, 70).await.unwrap();
        })
        .await;
    cluster.travel_to("2026-12-22T12:00:00Z");
    let (last_week, this_week) = cluster
        .on(0, async || {
            weekly.submit(&ada, 10).await.unwrap();
            (
                weekly.previous().top(10).await.unwrap(),
                weekly.top(10).await.unwrap(),
            )
        })
        .await;
    let (bos, adas) = (
        shown(&last_week[0], Some("Bo")),
        shown(&last_week[1], Some("Ada")),
    );

    let read = |uri: &str| get(&cluster, uri);
    assert_eq!(
        read("/leaderboards/weekly?period=previous").await.json()["data"],
        json!([bos, adas])
    );
    assert_eq!(
        read("/leaderboards/weekly").await.json()["data"],
        json!([shown(&this_week[0], Some("Ada"))])
    );
    for period in ["previous", "2026-12-14T00:00Z"] {
        let mine = read(&format!("/leaderboards/weekly/me?period={period}"))
            .acting_as(&ada)
            .await;
        assert_eq!(mine.json(), json!({ "data": adas }), "{period}");
    }
    assert_eq!(
        read("/leaderboards/weekly/me").acting_as(&ada).await.json()["data"]["score"],
        10
    );
    assert_eq!(
        read("/leaderboards/weekly/around-me?period=previous&n=1")
            .acting_as(&ada)
            .await
            .json(),
        json!({ "data": [bos, adas] })
    );
    read("/leaderboards/weekly/me")
        .acting_as(&bo)
        .await
        .assert_status(404);
}

#[tokio::test]
async fn an_unknown_board_is_a_json_404() {
    let cluster = served().await;
    let taylor = cluster.on(0, async || user("Taylor").await).await;
    let unknown = json!({
        "message": "We can't find that leaderboard.",
        "error": "unknown_board",
        "board": "nope",
    });
    let top = get(&cluster, "/leaderboards/nope").await;
    top.assert_status(404);
    assert_eq!(top.json(), unknown);
    for uri in ["/leaderboards/nope/me", "/leaderboards/nope/around-me"] {
        let mine = get(&cluster, uri).acting_as(&taylor).await;
        mine.assert_status(404);
        assert_eq!(mine.json(), unknown, "{uri}");
    }
}

#[tokio::test]
async fn the_routes_are_under_leaderboard_path() {
    let cluster = cluster_with(1, |url, _| {
        app(url).with_env("LEADERBOARD_PATH", "/api/scores")
    })
    .await;
    get(&cluster, "/api/scores/kills").await.assert_ok();
    get(&cluster, "/leaderboards/kills")
        .await
        .assert_status(404);
}

#[tokio::test]
async fn the_top_starts_no_session_so_polling_it_writes_none() {
    let cluster = served().await;
    let top = get(&cluster, "/leaderboards/kills").await;
    top.assert_ok();
    // With organizations it stays in the web group, whose session IdentifyOrganization reads.
    assert_eq!(
        top.header("set-cookie").is_none(),
        cfg!(not(feature = "organization")),
        "{:?}",
        top.header("set-cookie")
    );
    // The player's routes start one, for the app's session guard.
    let me = get(&cluster, "/leaderboards/kills/me").await;
    me.assert_status(401);
    assert!(me.header("set-cookie").is_some());
}
