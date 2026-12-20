//! Seasons: a board's periods and its next reset, `PeriodEnded` once a period is over (once, with
//! its winners in rank order, after the grace, again after a listener's error, once on several
//! servers at once), and the prune.

mod common;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use common::{Cluster, application, boards, cluster, cluster_with, user};
use laravel::db::{self, values};
use laravel::event::Event;
use laravel::foundation::ApplicationBuilder;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use laravel_leaderboard::prelude::*;

fn at(time: &str) -> Timestamp {
    time.parse().unwrap()
}

/// The harness's boards, a weekly one with three winners, and a daily one that keeps two periods.
fn seasons() -> LeaderboardServiceProvider {
    boards()
        .board(
            Leaderboard::define("weekly-kills")
                .resets("0 0 * * MON")
                .winners(3),
        )
        .board(
            Leaderboard::define("daily")
                .resets("0 0 * * *")
                .keep_periods(2),
        )
}

/// What every server's `PeriodEnded` listener heard, and the prizes it paid once each by
/// `event.key(..)`, as laravel-rewards' `.key(..)` would. It fails while `failing` is set.
#[derive(Clone, Default)]
struct Listener {
    heard: Arc<Mutex<Vec<PeriodEnded>>>,
    paid: Arc<Mutex<HashSet<String>>>,
    failing: Arc<AtomicBool>,
}

impl Listener {
    fn heard(&self) -> Vec<PeriodEnded> {
        self.heard.lock().unwrap().clone()
    }

    fn fail(&self, failing: bool) {
        self.failing.store(failing, Ordering::SeqCst);
    }
}

/// An instance with [`seasons`] and `listener` on `PeriodEnded`.
fn server(url: &str, listener: &Listener) -> ApplicationBuilder {
    let listener = listener.clone();
    application(url)
        .with_providers(|providers| {
            providers.add(seasons());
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
                    if listener.failing.load(Ordering::SeqCst) {
                        // Two lines and long, as an HTTP client's error can be.
                        let body = "x".repeat(2_000);
                        return Err(laravel::Error::msg(format!(
                            "the prize service is down\n{body}"
                        )));
                    }
                    let mut paid = listener.paid.lock().unwrap();
                    for winner in &event.winners {
                        paid.insert(event.key(winner));
                    }
                    Ok(())
                }
            });
        })
}

/// `n` servers with [`seasons`], each with `listener` on `PeriodEnded`.
async fn servers(n: usize, listener: &Listener) -> Cluster {
    cluster_with(n, |url, _| server(url, listener)).await
}

/// Submit `score` with `subscore` for a new user named `name` to `board`, at `time`.
async fn submit(
    cluster: &Cluster,
    time: &str,
    board: &str,
    name: &str,
    score: i64,
    subscore: i64,
) -> i64 {
    cluster.travel_to(time);
    cluster
        .on(0, async || {
            let player = user(name).await;
            let submitted = Leaderboard::of(board)
                .submit(&player, score)
                .subscore(subscore)
                .await
                .unwrap();
            submitted.record.owner_id
        })
        .await
}

/// The board's periods as `periods()` lists them.
async fn periods(cluster: &Cluster, board: &str) -> Vec<LeaderboardPeriod> {
    cluster
        .on(0, async || {
            Leaderboard::of(board).periods().get().await.unwrap()
        })
        .await
}

/// Run `leaderboard:end-periods` on server 0 at `time`.
async fn end_periods(cluster: &Cluster, time: &str) -> laravel::testing::TestCommandResult {
    cluster.travel_to(time);
    cluster.apps[0].command("leaderboard:end-periods").await
}

#[tokio::test]
async fn the_next_reset_follows_the_schedule() {
    let cluster = cluster(1).await;
    // A Saturday: the week started on Monday the 14th.
    cluster.travel_to("2026-12-19T10:00:00Z");
    cluster
        .on(0, async || {
            let weekly = Leaderboard::of("weekly").next_reset().await.unwrap();
            assert_eq!(weekly, Some(at("2026-12-21T00:00:00Z")));
            assert_eq!(Leaderboard::of("kills").next_reset().await.unwrap(), None);
            let unknown = Leaderboard::of("monthly").next_reset().await.unwrap_err();
            assert!(unknown.is_unknown_board(), "{unknown}");
        })
        .await;
    // At the reset itself, the next one is a week on.
    cluster.travel_to("2026-12-21T00:00:00Z");
    let next = cluster
        .on(0, async || {
            Leaderboard::of("weekly").next_reset().await.unwrap()
        })
        .await;
    assert_eq!(next, Some(at("2026-12-28T00:00:00Z")));
}

#[tokio::test]
async fn periods_are_listed_newest_first() {
    let cluster = cluster(1).await;
    for (time, name) in [
        ("2026-12-01T10:00:00Z", "Taylor"),
        ("2026-12-09T10:00:00Z", "Abigail"),
        ("2026-12-10T10:00:00Z", "Mohamed"),
        ("2026-12-15T10:00:00Z", "Jess"),
    ] {
        submit(&cluster, time, "weekly", name, 10, 0).await;
        submit(&cluster, time, "kills", name, 10, 0).await;
    }
    let weekly = periods(&cluster, "weekly").await;
    let keys: Vec<&str> = weekly.iter().map(|period| period.period.as_str()).collect();
    assert_eq!(
        keys,
        [
            "2026-12-14T00:00Z",
            "2026-12-07T00:00Z",
            "2026-11-30T00:00Z"
        ]
    );
    assert_eq!(
        (weekly[0].starts_at, weekly[0].ends_at),
        (
            Some(at("2026-12-14T00:00:00Z")),
            Some(at("2026-12-21T00:00:00Z"))
        )
    );
    assert_eq!((weekly[0].announced_at, weekly[0].attempts), (None, 0));

    let (latest, all_time) = cluster
        .on(0, async || {
            let latest = Leaderboard::of("weekly")
                .periods()
                .limit(1)
                .get()
                .await
                .unwrap();
            let all_time = Leaderboard::of("kills").periods().get().await.unwrap();
            (latest, all_time)
        })
        .await;
    assert_eq!(latest, weekly[..1]);
    assert_eq!(
        all_time.len(),
        1,
        "a board that never resets has one period"
    );
    assert_eq!(
        (
            all_time[0].period.as_str(),
            all_time[0].starts_at,
            all_time[0].ends_at
        ),
        ("all", None, None)
    );
}

#[tokio::test]
async fn a_period_ends_once_with_its_winners_in_rank_order_after_the_grace() {
    let listener = Listener::default();
    let cluster = servers(1, &listener).await;
    // Ties of score go to the subscore, then to who reached it first, then to the older record.
    let early = submit(
        &cluster,
        "2026-12-15T09:00:00Z",
        "weekly-kills",
        "Early",
        50,
        0,
    )
    .await;
    let first = submit(
        &cluster,
        "2026-12-15T10:00:00Z",
        "weekly-kills",
        "First",
        50,
        0,
    )
    .await;
    submit(
        &cluster,
        "2026-12-15T10:00:00Z",
        "weekly-kills",
        "Second",
        50,
        0,
    )
    .await;
    let best = submit(
        &cluster,
        "2026-12-16T10:00:00Z",
        "weekly-kills",
        "Best",
        50,
        1,
    )
    .await;
    submit(
        &cluster,
        "2026-12-16T10:00:00Z",
        "weekly-kills",
        "Low",
        10,
        0,
    )
    .await;

    // Not before the period's end, and not within the minute's grace after it...
    for time in ["2026-12-20T23:59:59Z", "2026-12-21T00:00:59Z"] {
        end_periods(&cluster, time)
            .await
            .assert_successful()
            .assert_error_output_contains("Periods ended: 0.");
    }
    assert!(listener.heard().is_empty());
    // ...and a write after the reset goes to the new period, which isn't over.
    submit(
        &cluster,
        "2026-12-21T00:00:30Z",
        "weekly-kills",
        "Late",
        99,
        0,
    )
    .await;

    end_periods(&cluster, "2026-12-21T00:01:00Z")
        .await
        .assert_successful()
        .assert_error_output_contains("Periods ended: 1.");
    let heard = listener.heard();
    assert_eq!(heard.len(), 1);
    let event = &heard[0];
    assert_eq!(
        (
            event.board.as_str(),
            event.period.period.as_str(),
            event.organization_id
        ),
        ("weekly-kills", "2026-12-14T00:00Z", 0)
    );
    assert_eq!(event.period.attempts, 1);
    let winners: Vec<(u64, i64)> = event
        .winners
        .iter()
        .map(|winner| (winner.rank, winner.record.owner_id))
        .collect();
    assert_eq!(winners, [(1, best), (2, early), (3, first)]);

    for time in ["2026-12-21T00:02:00Z", "2026-12-28T00:05:00Z"] {
        end_periods(&cluster, time).await.assert_successful();
    }
    let heard = listener.heard();
    assert_eq!(
        heard.len(),
        2,
        "the week ending on the 28th, and never the 14th's again"
    );
    assert_eq!(heard[1].period.period, "2026-12-21T00:00Z");
    let periods = periods(&cluster, "weekly-kills").await;
    for period in &periods {
        assert!(period.announced_at.is_some(), "{}", period.period);
        assert_eq!((period.locked_until, period.attempts), (None, 1));
        assert_eq!(period.last_error, None);
    }
}

#[tokio::test]
async fn the_test_helper_takes_the_grace_as_passed() {
    let cluster = cluster(1).await;
    submit(&cluster, "2026-12-15T10:00:00Z", "weekly", "Taylor", 10, 0).await;
    end_periods(&cluster, "2026-12-21T00:00:01Z")
        .await
        .assert_successful()
        .assert_error_output_contains("Periods ended: 0.");
    cluster
        .on(0, async || {
            let events = laravel::event::fake();
            laravel_leaderboard::testing::end_periods().await;
            events.assert_dispatched_times::<PeriodEnded>(1);
            events.assert_dispatched_where::<PeriodEnded>(|event| {
                event.period.period == "2026-12-14T00:00Z" && event.winners.len() == 1
            });
            laravel_leaderboard::testing::end_periods().await;
            events.assert_dispatched_times::<PeriodEnded>(1);
        })
        .await;
}

#[tokio::test]
async fn a_listener_s_error_sends_it_again_after_the_backoff() {
    let listener = Listener::default();
    let cluster = servers(1, &listener).await;
    submit(&cluster, "2026-12-15T10:00:00Z", "weekly", "Taylor", 10, 0).await;
    listener.fail(true);

    end_periods(&cluster, "2026-12-21T00:01:00Z")
        .await
        .assert_failed()
        .assert_error_output_contains("the prize service is down")
        .assert_error_output_contains("sends again after a backoff");
    let period = &periods(&cluster, "weekly").await[0];
    assert_eq!(period.announced_at, None);
    assert_eq!(period.attempts, 1);
    assert_eq!(
        period.locked_until,
        Some(at("2026-12-21T00:02:00Z")),
        "a minute"
    );
    let kept = period.last_error.as_deref().unwrap();
    assert!(
        kept.starts_with("the prize service is down xxx"),
        "one line: {kept}"
    );
    assert_eq!(kept.chars().count(), 1_000);

    // Not again within the backoff...
    end_periods(&cluster, "2026-12-21T00:01:59Z")
        .await
        .assert_successful();
    assert_eq!(listener.heard().len(), 1);
    // ...then again, and twice as long after a second error...
    end_periods(&cluster, "2026-12-21T00:02:00Z")
        .await
        .assert_failed();
    assert_eq!(listener.heard().len(), 2);
    let period = &periods(&cluster, "weekly").await[0];
    assert_eq!(
        (period.attempts, period.locked_until),
        (2, Some(at("2026-12-21T00:04:00Z")))
    );
    // ...until a listener takes it.
    listener.fail(false);
    end_periods(&cluster, "2026-12-21T00:04:00Z")
        .await
        .assert_successful()
        .assert_error_output_contains("Periods ended: 1.");
    let period = &periods(&cluster, "weekly").await[0];
    assert_eq!(period.announced_at, Some(at("2026-12-21T00:04:00Z")));
    assert_eq!(
        (
            period.attempts,
            period.locked_until,
            period.last_error.as_deref()
        ),
        (3, None, None)
    );
    assert_eq!(listener.heard().len(), 3);
    assert_eq!(listener.heard()[2].period.attempts, 3);

    end_periods(&cluster, "2026-12-22T00:00:00Z")
        .await
        .assert_successful();
    assert_eq!(listener.heard().len(), 3, "never once it's announced");
}

#[tokio::test]
async fn several_servers_at_once_send_each_period_once() {
    let listener = Listener::default();
    let cluster = servers(4, &listener).await;
    for (time, name) in [
        ("2026-11-24T10:00:00Z", "Taylor"),
        ("2026-12-01T10:00:00Z", "Abigail"),
        ("2026-12-08T10:00:00Z", "Mohamed"),
    ] {
        for board in ["weekly", "weekly-kills"] {
            submit(&cluster, time, board, name, 10, 0).await;
        }
    }
    // Six periods are over: eight runs of the command on four servers at once, with no
    // scheduler's lock between them.
    cluster.travel_to("2026-12-15T00:01:00Z");
    let runs: Vec<_> = (0..8)
        .map(|i| {
            let app = cluster.apps[i % 4].clone();
            tokio::spawn(async move { app.command("leaderboard:end-periods").await })
        })
        .collect();
    for run in runs {
        run.await.unwrap().assert_successful();
    }
    let mut sent: Vec<(String, String)> = listener
        .heard()
        .into_iter()
        .map(|event| (event.board, event.period.period))
        .collect();
    sent.sort();
    let mut expected = Vec::new();
    for board in ["weekly", "weekly-kills"] {
        for week in [
            "2026-11-23T00:00Z",
            "2026-11-30T00:00Z",
            "2026-12-07T00:00Z",
        ] {
            expected.push((board.to_owned(), week.to_owned()));
        }
    }
    assert_eq!(sent, expected, "each period once");
}

#[tokio::test]
async fn a_period_whose_records_are_gone_sends_no_winners() {
    let listener = Listener::default();
    let cluster = servers(1, &listener).await;
    submit(&cluster, "2026-12-15T10:00:00Z", "weekly", "Taylor", 10, 0).await;
    cluster
        .on(0, async || Record::query().delete().await.unwrap())
        .await;
    end_periods(&cluster, "2026-12-21T00:01:00Z")
        .await
        .assert_successful();
    let heard = listener.heard();
    assert_eq!(heard.len(), 1);
    assert!(heard[0].winners.is_empty());
}

#[tokio::test]
async fn a_run_ends_the_oldest_hundred_and_a_retired_board_s_period_quietly() {
    let listener = Listener::default();
    // With no grace, a period ends at its end.
    let cluster = cluster_with(1, |url, _| {
        server(url, &listener).with_env("LEADERBOARD_END_GRACE_SECONDS", "0")
    })
    .await;
    cluster
        .on(0, async || {
            let start = at("2026-12-01T00:00:00Z");
            let minute = laravel::time::SignedDuration::from_mins(1);
            let mut rows: Vec<_> = (0..101)
                .map(|i| {
                    let starts_at = start + minute * i;
                    values! {
                        organization_id: 0, board: "weekly", period: format!("{i:03}"),
                        starts_at: starts_at, ends_at: starts_at + minute, attempts: 0,
                        created_at: start, updated_at: start,
                    }
                })
                .collect();
            // And one of a board the app no longer defines, last.
            rows.push(values! {
                organization_id: 0, board: "retired", period: "2026-12-14T00:00Z",
                starts_at: at("2026-12-14T00:00:00Z"), ends_at: at("2026-12-21T00:00:00Z"),
                attempts: 0, created_at: start, updated_at: start,
            });
            db::table("leaderboard_periods").insert(rows).await.unwrap();
        })
        .await;

    end_periods(&cluster, "2026-12-21T00:00:00Z")
        .await
        .assert_successful()
        .assert_error_output_contains("Periods ended: 100.");
    let keys = |heard: Vec<PeriodEnded>| {
        heard
            .into_iter()
            .map(|event| event.period.period)
            .collect::<Vec<_>>()
    };
    let expected: Vec<String> = (0..100).map(|i| format!("{i:03}")).collect();
    assert_eq!(keys(listener.heard()), expected, "the oldest first");

    end_periods(&cluster, "2026-12-21T00:00:00Z")
        .await
        .assert_successful()
        .assert_error_output_contains("Periods ended: 2.");
    assert_eq!(
        keys(listener.heard())[100..],
        ["100"],
        "nothing for the retired board"
    );
    let retired = periods(&cluster, "retired").await;
    assert!(
        retired[0].announced_at.is_some(),
        "it's marked, so it isn't tried again"
    );
}

#[tokio::test]
#[should_panic(expected = "the prize service is down")]
async fn the_test_helper_panics_with_a_listener_s_error() {
    let listener = Listener::default();
    let cluster = servers(1, &listener).await;
    submit(&cluster, "2026-12-15T10:00:00Z", "weekly", "Taylor", 10, 0).await;
    listener.fail(true);
    cluster.travel_to("2026-12-21T00:00:00Z");
    cluster
        .on(0, async || {
            laravel_leaderboard::testing::end_periods().await
        })
        .await;
}

#[tokio::test]
async fn a_prize_keyed_by_the_event_is_paid_once_when_the_event_comes_twice() {
    let listener = Listener::default();
    let cluster = servers(1, &listener).await;
    for name in ["Taylor", "Abigail", "Mohamed", "Jess"] {
        submit(
            &cluster,
            "2026-12-15T10:00:00Z",
            "weekly-kills",
            name,
            10,
            0,
        )
        .await;
    }
    end_periods(&cluster, "2026-12-21T00:01:00Z")
        .await
        .assert_successful();
    // As if the server stopped after the listeners ran and before the period was marked sent.
    cluster
        .on(0, async || {
            LeaderboardPeriod::query()
                .update()
                .announced_at(None::<Timestamp>)
                .await
                .unwrap()
        })
        .await;
    end_periods(&cluster, "2026-12-21T00:02:00Z")
        .await
        .assert_successful();
    let heard = listener.heard();
    assert_eq!(heard.len(), 2, "at least once");
    assert_eq!(heard[0].winners, heard[1].winners);
    let paid = listener.paid.lock().unwrap().clone();
    let expected: HashSet<String> = heard[0]
        .winners
        .iter()
        .map(|winner| heard[0].key(winner))
        .collect();
    assert_eq!(paid.len(), 3, "three winners, each paid once");
    assert_eq!(paid, expected);
    assert!(
        paid.iter()
            .all(|key| key.starts_with("leaderboard:0:weekly-kills:2026-12-14T00:00Z:users:"))
    );
}

#[tokio::test]
async fn the_prune_keeps_the_newest_periods_and_never_one_not_yet_announced() {
    let cluster = cluster_with(1, |url, _| {
        application(url).with_providers(|providers| {
            providers.add(seasons());
        })
    })
    .await;
    for day in 1..=5 {
        for name in ["Taylor", "Abigail"] {
            submit(
                &cluster,
                &format!("2026-12-0{day}T10:00:00Z"),
                "daily",
                name,
                10,
                0,
            )
            .await;
        }
        submit(
            &cluster,
            &format!("2026-12-0{day}T10:00:00Z"),
            "kills",
            "Jess",
            day,
            0,
        )
        .await;
    }
    // More records than a statement deletes, in the oldest period.
    cluster
        .on(0, async || {
            let reached_at = at("2026-12-01T11:00:00Z");
            for chunk in 0..5 {
                let rows: Vec<_> = (0..500)
                    .map(|i| {
                        values! {
                            organization_id: 0, board: "daily", period: "2026-12-01T00:00Z",
                            owner_type: "teams", owner_id: chunk * 500 + i, score: 1, subscore: 0,
                            metadata: "{}", reached_at: reached_at, created_at: reached_at,
                            updated_at: reached_at,
                        }
                    })
                    .collect();
                db::table("leaderboard_records").insert(rows).await.unwrap();
            }
        })
        .await;
    cluster.travel_to("2026-12-05T12:00:00Z");
    cluster
        .on(0, async || {
            laravel_leaderboard::testing::end_periods().await;
            // The 2nd's PeriodEnded hasn't gone out, as if its listener kept failing.
            LeaderboardPeriod::query()
                .filter(LeaderboardPeriod::period.eq("2026-12-02T00:00Z"))
                .update()
                .announced_at(None::<Timestamp>)
                .await
                .unwrap();
        })
        .await;

    cluster.apps[0]
        .command("leaderboard:prune")
        .await
        .assert_successful()
        .assert_error_output_contains("Periods pruned: 2, with 2504 records.");
    let kept = periods(&cluster, "daily").await;
    let kept: Vec<&str> = kept.iter().map(|period| period.period.as_str()).collect();
    // The newest two, the 5th (still current) and the 4th, and the 2nd, not yet announced.
    assert_eq!(
        kept,
        [
            "2026-12-05T00:00Z",
            "2026-12-04T00:00Z",
            "2026-12-02T00:00Z"
        ]
    );
    let (daily, kills) = cluster
        .on(0, async || {
            let records = |board: &'static str| {
                Record::query()
                    .filter(Record::board.eq(board))
                    .pluck(Record::period)
            };
            (
                records("daily").await.unwrap(),
                records("kills").await.unwrap(),
            )
        })
        .await;
    let daily: HashSet<String> = daily.into_iter().collect();
    let expected: HashSet<String> = kept.iter().map(|key| (*key).to_owned()).collect();
    assert_eq!(
        daily, expected,
        "the deleted periods' records went with them"
    );
    assert_eq!(
        kills.len(),
        5,
        "a board without keep_periods keeps every record"
    );

    cluster.apps[0]
        .command("leaderboard:prune")
        .await
        .assert_successful()
        .assert_error_output_contains("Periods pruned: 0, with 0 records.");
}

#[tokio::test]
async fn the_prune_forgets_a_submission_key_with_its_period_or_after_30_days() {
    let cluster = cluster_with(1, |url, _| {
        application(url).with_providers(|providers| {
            providers.add(seasons());
        })
    })
    .await;
    cluster.travel_to("2026-12-01T10:00:00Z");
    let taylor = cluster.on(0, async || user("Taylor").await).await;
    let submit = async |board: &str, key: &str| {
        cluster
            .on(0, async || {
                Leaderboard::of(board)
                    .submit(&taylor, 10)
                    .once(key)
                    .await
                    .unwrap()
                    .changed
            })
            .await
    };
    submit("xp", "match-0").await;
    for day in 1..=4 {
        cluster.travel_to(&format!("2026-12-0{day}T10:00:00Z"));
        submit("daily", &format!("match-{day}")).await;
    }
    cluster.travel_to("2026-12-04T12:00:00Z");
    cluster
        .on(0, laravel_leaderboard::testing::end_periods)
        .await;
    cluster.apps[0]
        .command("leaderboard:prune")
        .await
        .assert_successful()
        .assert_error_output_contains("Periods pruned: 2, with 2 records.")
        .assert_error_output_contains("Submission keys pruned: 2.");

    // 30 days on, the never-resetting board's key goes too, and its next delivery is written.
    cluster.travel_to("2026-12-31T10:00:01Z");
    cluster.apps[0]
        .command("leaderboard:prune")
        .await
        .assert_successful()
        .assert_error_output_contains("Submission keys pruned: 1.");
    assert!(
        !submit("daily", "match-4").await,
        "a key of a kept period stays"
    );
    assert!(submit("xp", "match-0").await, "written again");
}

#[tokio::test]
async fn the_commands_run_on_one_server_on_their_schedules() {
    let cluster = cluster(1).await;
    let listed = cluster.apps[0].command("schedule:list --json").await;
    listed.assert_successful();
    let tasks: Vec<serde_json::Value> = serde_json::from_str(listed.output()).unwrap();
    for (name, expression) in [
        ("leaderboard:end-periods", "* * * * *"),
        ("leaderboard:prune", "0 0 * * *"),
    ] {
        let task = tasks
            .iter()
            .find(|task| task["description"] == name)
            .unwrap_or_else(|| panic!("{name} isn't scheduled: {tasks:?}"));
        assert_eq!(task["expression"], expression, "{name}");
        assert_eq!(task["on_one_server"], true, "{name}");
    }
}

#[cfg(feature = "organization")]
mod organizations {
    use laravel::model::create;
    use laravel_organization::prelude::*;
    use laravel_organization::{Organization, OrganizationServiceProvider};

    use super::*;
    use crate::common::{User, organization};

    impl HasOrganizations for User {}

    #[tokio::test]
    async fn each_organization_ends_its_own_periods_as_itself() {
        // The organization each listener ran in, beside its event.
        let heard: Arc<Mutex<Vec<(i64, PeriodEnded)>>> = Arc::default();
        let cluster = {
            let heard = heard.clone();
            cluster_with(1, move |url, _| {
                let heard = heard.clone();
                application(url)
                    .with_env("ORGANIZATION_PROJECTS", "false")
                    .with_providers(|providers| {
                        providers.add(OrganizationServiceProvider::<User>::new());
                        providers.add(seasons());
                    })
                    .with_events(move |events, _| {
                        events.listen(move |event: Event<PeriodEnded>| {
                            let heard = heard.clone();
                            async move {
                                let current = Organization::current()
                                    .map_or(0, |organization| organization.id);
                                heard
                                    .lock()
                                    .unwrap()
                                    .push((current, PeriodEnded::clone(&event)));
                            }
                        });
                    })
            })
            .await
        };
        cluster.travel_to("2026-12-15T10:00:00Z");
        let (bow, leith) = cluster
            .on(0, async || {
                let owner = user("Owner").await;
                let owner_id = i64::try_from(owner.id).unwrap();
                let bow = create!(Organization {
                    name: "Bow",
                    owner_id
                })
                .await
                .unwrap();
                let leith = create!(Organization {
                    name: "Leith",
                    owner_id
                })
                .await
                .unwrap();
                // One that's gone by the time its period ends.
                let gone = organization(999, "Gone");
                for (score, organization) in (10..).zip([&bow, &leith, &gone]) {
                    let player = user("Taylor").await;
                    organization
                        .execute(|| Leaderboard::of("weekly").submit(&player, score))
                        .await
                        .unwrap();
                }
                // And one outside any organization.
                Leaderboard::of("weekly").submit(&owner, 5).await.unwrap();
                (bow, leith)
            })
            .await;

        // Each lists its own periods.
        let listed = cluster
            .on(0, async || {
                bow.execute(|| async { Leaderboard::of("weekly").periods().get().await })
                    .await
                    .unwrap()
            })
            .await;
        assert_eq!(listed.len(), 1);
        assert_eq!(
            (listed[0].organization_id, listed[0].period.as_str()),
            (bow.id, "2026-12-14T00:00Z")
        );

        end_periods(&cluster, "2026-12-21T00:01:00Z")
            .await
            .assert_successful();
        let mut heard = heard.lock().unwrap().clone();
        heard.sort_by_key(|(current, _)| *current);
        assert!(heard.iter().all(|(_, event)| event.winners.len() == 1));
        let seen: Vec<(i64, i64, i64)> = heard
            .iter()
            .map(|(current, event)| {
                (
                    *current,
                    event.organization_id,
                    event.winners[0].record.score,
                )
            })
            .collect();
        assert_eq!(
            seen,
            [(0, 0, 5), (bow.id, bow.id, 10), (leith.id, leith.id, 11)]
        );

        // The gone organization's period is marked sent, and nothing is left to send.
        let unsent = cluster
            .on(0, async || {
                laravel_organization::without_organization_scope(
                    LeaderboardPeriod::query()
                        .filter(LeaderboardPeriod::announced_at.is_null())
                        .count(),
                )
                .await
                .unwrap()
            })
            .await;
        assert_eq!(unsent, 0);
    }
}
