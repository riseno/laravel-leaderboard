//! Writing scores: each write mode in each sort, the bounds, metadata, periods by the schedule,
//! owners of two kinds, and many servers writing one record at once.

mod common;

use common::{cluster, error, team, user};
use laravel::db::col;
use laravel_leaderboard::prelude::*;
use serde_json::json;

/// The records of `board`, oldest first.
async fn records(board: &str) -> Vec<Record> {
    Record::query()
        .filter(Record::organization_id.eq(0) & Record::board.eq(board))
        .order_by(Record::id.asc())
        .get()
        .await
        .unwrap()
}

#[tokio::test]
async fn keeps_the_best_with_ties_to_the_subscore_then_to_who_reached_it_first() {
    let cluster = cluster(1).await;
    cluster.travel_to("2026-12-19T10:00:00Z");
    let taylor = cluster.on(0, async || user("Taylor").await).await;
    let board = Leaderboard::of("kills");

    let first = cluster
        .on(0, async || board.submit(&taylor, 10).await.unwrap())
        .await;
    assert!(first.changed, "the first is a best");
    assert_eq!((first.record.score, first.record.subscore), (10, 0));
    assert_eq!(first.record.metadata, json!({}));
    assert_eq!(
        (first.record.owner_type.as_str(), first.record.owner_id),
        ("users", 1)
    );
    assert_eq!(first.record.period, "all");

    cluster.travel_to("2026-12-19T10:01:00Z");
    let worse = cluster
        .on(0, async || {
            board
                .submit(&taylor, 5)
                .metadata(json!({ "map": "dust" }))
                .await
                .unwrap()
        })
        .await;
    assert!(!worse.changed);
    assert_eq!(worse.record.score, 10);
    assert_eq!(
        worse.record.metadata,
        json!({}),
        "the metadata stays with the best"
    );
    assert_eq!(worse.record.reached_at, first.record.reached_at);
    assert_eq!(
        worse.record.updated_at, first.record.updated_at,
        "a submission that isn't better changes nothing"
    );

    cluster.travel_to("2026-12-19T10:02:00Z");
    let tie = cluster
        .on(0, async || board.submit(&taylor, 10).await.unwrap())
        .await;
    assert!(!tie.changed, "a tie keeps the record that reached it first");
    assert_eq!(tie.record.reached_at, first.record.reached_at);
    assert_eq!(tie.record.updated_at, first.record.updated_at);

    cluster.travel_to("2026-12-19T10:03:00Z");
    let subscore = cluster
        .on(0, async || {
            board
                .submit(&taylor, 10)
                .subscore(2)
                .metadata(json!({ "map": "nuke" }))
                .await
                .unwrap()
        })
        .await;
    assert!(subscore.changed, "the same score with a better subscore");
    assert_eq!((subscore.record.score, subscore.record.subscore), (10, 2));
    assert_eq!(subscore.record.metadata, json!({ "map": "nuke" }));
    assert_eq!(
        (subscore.record.reached_at, subscore.record.updated_at),
        (
            "2026-12-19T10:03:00Z".parse().unwrap(),
            "2026-12-19T10:03:00Z".parse().unwrap()
        )
    );

    cluster.travel_to("2026-12-19T10:04:00Z");
    let lower_subscore = cluster
        .on(0, async || board.submit(&taylor, 11).await.unwrap())
        .await;
    assert!(
        lower_subscore.changed,
        "a better score wins whatever its subscore"
    );
    assert_eq!(
        (lower_subscore.record.score, lower_subscore.record.subscore),
        (11, 0)
    );
    assert_eq!(lower_subscore.record.metadata, json!({}));
    assert_eq!(
        lower_subscore.record.updated_at,
        "2026-12-19T10:04:00Z".parse().unwrap()
    );

    cluster
        .on(0, async || assert_eq!(records("kills").await.len(), 1))
        .await;
}

#[tokio::test]
async fn an_ascending_board_keeps_the_lowest() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            let board = Leaderboard::of("speedrun");
            assert!(
                board
                    .submit(&taylor, 5_000)
                    .subscore(3)
                    .await
                    .unwrap()
                    .changed
            );
            let slower = board.submit(&taylor, 6_000).await.unwrap();
            assert!(!slower.changed);
            assert_eq!(slower.record.score, 5_000);
            let lower_subscore = board.submit(&taylor, 5_000).subscore(1).await.unwrap();
            assert!(lower_subscore.changed, "a lower subscore is better too");
            assert_eq!(lower_subscore.record.subscore, 1);
            let faster = board.submit(&taylor, 4_000).subscore(9).await.unwrap();
            assert_eq!((faster.record.score, faster.record.subscore), (4_000, 9));
        })
        .await;
}

#[tokio::test]
async fn keeps_the_latest_and_adds_up() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;

            let rating = Leaderboard::of("rating");
            rating.submit(&taylor, 1_500).await.unwrap();
            let lower = rating
                .submit(&taylor, 1_400)
                .metadata(json!({ "match": 7 }))
                .await
                .unwrap();
            assert!(lower.changed);
            assert_eq!(lower.record.score, 1_400, "the latest, better or not");
            assert_eq!(lower.record.metadata, json!({ "match": 7 }));

            let xp = Leaderboard::of("xp");
            xp.submit(&taylor, 10).subscore(1).await.unwrap();
            let added = xp.submit(&taylor, 5).subscore(2).await.unwrap();
            assert!(added.changed);
            assert_eq!((added.record.score, added.record.subscore), (15, 3));
            assert_eq!(xp.submit(&taylor, 0).await.unwrap().record.score, 15);

            let lives = Leaderboard::of("lives");
            assert_eq!(lives.submit(&taylor, 3).await.unwrap().record.score, -3);
            let taken = lives.submit(&taylor, 2).subscore(1).await.unwrap();
            assert_eq!((taken.record.score, taken.record.subscore), (-5, -1));
        })
        .await;
}

#[tokio::test]
async fn refuses_a_score_out_of_bounds_and_too_much_metadata_and_writes_nothing() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            let bounded = Leaderboard::of("bounded");
            for score in [-1, 101] {
                let refused = bounded.submit(&taylor, score).await.unwrap_err();
                assert!(refused.is_score_out_of_range(), "{refused}");
                assert_eq!(
                    error(&refused),
                    Error::ScoreOutOfRange {
                        score,
                        min: Some(0),
                        max: Some(100)
                    }
                );
            }
            assert!(bounded.submit(&taylor, 0).await.is_ok());
            assert!(bounded.submit(&taylor, 100).await.is_ok());

            let refused = Leaderboard::of("xp").submit(&taylor, -5).await.unwrap_err();
            assert!(
                refused.is_score_out_of_range(),
                "the amount of an increment is bounded"
            );
            let refused = Leaderboard::of("speedrun")
                .submit(&taylor, 999)
                .await
                .unwrap_err();
            assert!(refused.is_score_out_of_range());

            let big = json!({ "replay": "x".repeat(4_100) });
            let refused = Leaderboard::of("kills")
                .submit(&taylor, 1)
                .metadata(big)
                .await
                .unwrap_err();
            assert!(refused.is_invalid_leaderboard_input(), "{refused}");
            assert!(refused.to_string().contains("give 4,096 at most"));

            let refused = Leaderboard::of("lives")
                .submit(&taylor, i64::MIN)
                .await
                .unwrap_err();
            assert!(refused.is_invalid_leaderboard_input(), "{refused}");

            let unknown = Leaderboard::of("weekly-kils")
                .submit(&taylor, 1)
                .await
                .unwrap_err();
            assert!(unknown.is_unknown_board());
            assert!(
                unknown
                    .to_string()
                    .contains("Leaderboard::define(\"weekly-kils\")")
            );

            let past = Leaderboard::of("weekly")
                .previous()
                .submit(&taylor, 1)
                .await
                .unwrap_err();
            assert!(past.is_invalid_leaderboard_input(), "{past}");

            assert_eq!(records("kills").await.len(), 0);
            assert_eq!(records("speedrun").await.len(), 0);
            assert_eq!(records("bounded").await.len(), 1);
        })
        .await;
}

#[tokio::test]
async fn a_board_that_resets_writes_each_period_and_keeps_the_old_ones() {
    let cluster = cluster(2).await;
    let taylor = cluster.on(0, async || user("Taylor").await).await;
    let weekly = Leaderboard::of("weekly");

    // Saturday, then Sunday a second before the reset, then Monday at it...
    cluster.travel_to("2026-12-19T18:00:00Z");
    cluster
        .on(0, async || weekly.submit(&taylor, 30).await.unwrap())
        .await;
    cluster.travel_to("2026-12-20T23:59:59Z");
    let late = cluster
        .on(1, async || weekly.submit(&taylor, 40).await.unwrap())
        .await;
    assert_eq!(
        (late.record.period.as_str(), late.record.score),
        ("2026-12-14T00:00Z", 40)
    );
    cluster.travel_to("2026-12-21T00:00:00Z");
    let fresh = cluster
        .on(0, async || weekly.submit(&taylor, 5).await.unwrap())
        .await;
    assert!(fresh.changed, "a new period starts the record again");
    assert_eq!(
        (fresh.record.period.as_str(), fresh.record.score),
        ("2026-12-21T00:00Z", 5)
    );

    cluster
        .on(1, async || {
            let kept: Vec<_> = records("weekly")
                .await
                .into_iter()
                .map(|record| (record.period, record.score))
                .collect();
            assert_eq!(
                kept,
                [
                    ("2026-12-14T00:00Z".to_owned(), 40),
                    ("2026-12-21T00:00Z".to_owned(), 5)
                ]
            );

            // One row per period, however many servers wrote it, with its start and end...
            let periods = LeaderboardPeriod::query()
                .filter(LeaderboardPeriod::board.eq("weekly"))
                .order_by(col("period").asc())
                .get()
                .await
                .unwrap();
            assert_eq!(periods.len(), 2);
            assert_eq!(periods[0].period, "2026-12-14T00:00Z");
            assert_eq!(
                periods[0].starts_at,
                Some("2026-12-14T00:00:00Z".parse().unwrap())
            );
            assert_eq!(
                periods[0].ends_at,
                Some("2026-12-21T00:00:00Z".parse().unwrap())
            );
            assert_eq!(periods[0].announced_at, None);
            assert_eq!(
                periods[1].ends_at,
                Some("2026-12-28T00:00:00Z".parse().unwrap())
            );
        })
        .await;
}

#[tokio::test]
async fn each_kind_of_owner_has_its_own_record() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            // The first user and the first team share the key 1.
            let (taylor, reds) = (user("Taylor").await, team("Reds").await);
            Leaderboard::of("kills").submit(&taylor, 10).await.unwrap();
            Leaderboard::of("kills").submit(&reds, 20).await.unwrap();
            let kept: Vec<_> = records("kills")
                .await
                .into_iter()
                .map(|record| (record.owner_type, record.owner_id, record.score))
                .collect();
            assert_eq!(
                kept,
                [("users".to_owned(), 1, 10), ("teams".to_owned(), 1, 20)]
            );

            let record = &records("kills").await[1];
            assert_eq!(
                record
                    .owner::<common::Team>()
                    .await
                    .unwrap()
                    .map(|team| team.name),
                Some("Reds".to_owned())
            );
            assert!(
                record.owner::<common::User>().await.unwrap().is_none(),
                "a team's record isn't a user's"
            );
        })
        .await;
}

#[tokio::test]
async fn submit_for_writes_an_owner_by_its_key_without_reading_it() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (taylor, reds) = (user("Taylor").await, team("Reds").await);
            let kills = Leaderboard::of("kills");
            let by_key = kills
                .submit_for::<common::User>(taylor.id, 10)
                .await
                .unwrap();
            let by_model = kills.submit(&taylor, 20).await.unwrap();
            assert_eq!(
                by_key.record.id, by_model.record.id,
                "one record, one owner"
            );
            assert_eq!(by_model.record.score, 20);
            kills.submit_for::<common::Team>(reds.id, 5).await.unwrap();
            kills.submit_for::<common::User>(999, 1).await.unwrap();
            let kept: Vec<_> = records("kills")
                .await
                .into_iter()
                .map(|record| (record.owner_type, record.owner_id, record.score))
                .collect();
            assert_eq!(
                kept,
                [
                    ("users".to_owned(), taylor.id.cast_signed(), 20),
                    ("teams".to_owned(), reds.id, 5),
                    ("users".to_owned(), 999, 1),
                ],
                "a key no row has gets a record all the same"
            );
        })
        .await;
}

#[tokio::test]
async fn once_writes_a_submission_once_for_its_owner_and_board() {
    let cluster = cluster(1).await;
    cluster.travel_to("2026-12-18T12:00:00Z");
    let (taylor, abigail) = cluster
        .on(0, async || (user("Taylor").await, user("Abigail").await))
        .await;
    cluster
        .on(0, async || {
            let xp = Leaderboard::of("xp");
            let first = xp.submit(&taylor, 10).once("match-1").await.unwrap();
            assert!(first.changed);
            let again = xp
                .submit(&taylor, 10)
                .metadata(json!({ "again": true }))
                .once("match-1")
                .await
                .unwrap();
            assert!(!again.changed, "the second delivery writes nothing");
            assert_eq!(again.record, first.record, "the record the first left");
            // Another owner, board or key is another submission.
            assert!(
                xp.submit(&abigail, 10)
                    .once("match-1")
                    .await
                    .unwrap()
                    .changed
            );
            let lives = Leaderboard::of("lives").submit(&taylor, 1).once("match-1");
            assert!(lives.await.unwrap().changed);
            let next = xp.submit(&taylor, 5).once("match-2").await.unwrap();
            assert_eq!(next.record.score, 15);

            for key in [String::new(), "k".repeat(129), "match\n3".to_owned()] {
                let refused = xp.submit(&taylor, 1).once(key.clone()).await.unwrap_err();
                assert!(refused.is_invalid_leaderboard_input(), "{key:?}: {refused}");
            }
            assert!(xp.submit(&taylor, 1).once("k".repeat(128)).await.is_ok());
            assert_eq!(
                records("xp").await[0].score,
                16,
                "the refused wrote nothing"
            );
        })
        .await;

    // A write refused in its transaction leaves no key: the next delivery writes it. (A moment
    // later: the refusal reads the record's time, which the clock standing still would share.)
    cluster.travel_to("2026-12-18T12:00:01Z");
    cluster
        .on(0, async || {
            let xp = Leaderboard::of("xp");
            let refused = xp.submit(&taylor, i64::MAX).once("match-4").await;
            assert!(refused.unwrap_err().is_invalid_leaderboard_input());
            let written = xp.submit(&taylor, 1).once("match-4").await.unwrap();
            assert_eq!((written.changed, written.record.score), (true, 17));
        })
        .await;

    // A delivery after the reset finds the first in last week's period.
    let first = cluster
        .on(0, async || {
            Leaderboard::of("weekly")
                .submit(&taylor, 30)
                .once("match-5")
                .await
                .unwrap()
        })
        .await;
    cluster.travel_to("2026-12-22T12:00:00Z");
    cluster
        .on(0, async || {
            let late = Leaderboard::of("weekly")
                .submit(&taylor, 30)
                .once("match-5")
                .await
                .unwrap();
            assert!(!late.changed);
            assert_eq!(late.record, first.record);
            assert_eq!(late.record.period, "2026-12-14T00:00Z");
            assert_eq!(Leaderboard::of("weekly").count().await.unwrap(), 0);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deliveries_of_one_key_on_several_servers_at_once_add_it_once() {
    let cluster = cluster(4).await;
    let taylor = cluster.on(0, async || user("Taylor").await).await;
    // Ten deliveries of each of four matches, at once over four servers.
    let results = cluster
        .race(40, |i| {
            let taylor = taylor.clone();
            Box::pin(async move {
                Leaderboard::of("xp")
                    .submit(&taylor, 10)
                    .once(format!("match-{}", i % 4))
                    .await
                    .map(|submitted| submitted.changed)
            }) as std::pin::Pin<Box<dyn Future<Output = laravel::Result<bool>> + Send>>
        })
        .await;
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    let changed = results
        .iter()
        .filter(|changed| *changed.as_ref().unwrap())
        .count();
    assert_eq!(changed, 4, "one delivery of each match");
    let total = cluster.on(0, async || records("xp").await[0].score).await;
    assert_eq!(total, 40, "each match once");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn servers_writing_one_record_at_once_never_lose_a_write() {
    let cluster = cluster(8).await;
    let taylor = cluster.on(0, async || user("Taylor").await).await;

    // Eighty submissions of 1 to 80 to each board, over eight servers at once, the first of them
    // racing to insert the record and its period's row...
    let submit = |board: &'static str| {
        let taylor = taylor.clone();
        move |i: usize| {
            let taylor = taylor.clone();
            Box::pin(async move {
                let score = i64::try_from(i).unwrap() + 1;
                Leaderboard::of(board)
                    .submit(&taylor, score)
                    .subscore(score % 3)
                    .await
                    .map(|submitted| submitted.changed)
            }) as std::pin::Pin<Box<dyn Future<Output = laravel::Result<bool>> + Send>>
        }
    };
    for board in ["kills", "xp", "rating", "weekly"] {
        let results = cluster.race(80, submit(board)).await;
        assert!(results.iter().all(Result::is_ok), "{board}: {results:?}");
    }

    cluster
        .on(7, async || {
            let one = |board: &'static str| async move {
                let kept = records(board).await;
                assert_eq!(kept.len(), 1, "{board}: one record");
                kept.into_iter().next().unwrap()
            };
            let best = one("kills").await;
            assert_eq!(
                (best.score, best.subscore),
                (80, 2),
                "the best, whatever came last"
            );
            let total = one("xp").await;
            assert_eq!(
                total.score,
                (1..=80).sum::<i64>(),
                "every increment counted"
            );
            assert_eq!(
                total.subscore,
                (1..=80).map(|score: i64| score % 3).sum::<i64>()
            );
            let latest = one("rating").await;
            assert!((1..=80).contains(&latest.score));
            assert_eq!(
                latest.subscore,
                latest.score % 3,
                "the score and subscore of one submission"
            );
            one("weekly").await;

            let periods = LeaderboardPeriod::query()
                .filter(LeaderboardPeriod::organization_id.eq(0))
                .count()
                .await
                .unwrap();
            assert_eq!(periods, 4, "one row per board's period");
        })
        .await;
}
