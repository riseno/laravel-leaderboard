//! Eight servers on one database at once: writes to a board of each write mode while other
//! requests read the ranks, across a week's end that half the servers' clocks are already past;
//! then the end task on every server at once while the writes go on. Every write is counted
//! once, every read is one run of ranks in the order the records are stored in, and each week's
//! end is sent once.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use common::{Cluster, User, application, cluster_with, user};
use laravel::event::Event;
use laravel::testing::MakesConsoleRequests;
use laravel_leaderboard::prelude::*;

const SERVERS: usize = 8;

/// The boards, one of each write mode, and the order each ranks in.
const BOARDS: [(&str, Sort); 5] = [
    ("best", Sort::Descending),
    ("fastest", Sort::Ascending),
    ("latest", Sort::Descending),
    ("total", Sort::Descending),
    ("lives", Sort::Descending),
];

const LAST_WEEK: &str = "2026-12-14T00:00Z";
const THIS_WEEK: &str = "2026-12-21T00:00Z";

/// What a request did.
enum Done {
    /// A submission of `score` and `subscore` to `board` by `owner`, the period it went to and
    /// the score it gave back.
    Wrote {
        board: usize,
        period: String,
        owner: i64,
        score: i64,
        subscore: i64,
        kept: i64,
    },
    /// A read of `board`: the top when `of` is `None`, else the standings around `of` or its
    /// own.
    Read {
        board: usize,
        of: Option<i64>,
        standings: Vec<Standing>,
    },
}

/// Eight servers with weekly boards of each write mode, each with a listener that keeps every
/// `PeriodEnded` it hears.
async fn servers(heard: &Arc<Mutex<Vec<PeriodEnded>>>) -> Cluster {
    cluster_with(SERVERS, |url, _| {
        let heard = heard.clone();
        let weekly = |name: &str| Leaderboard::define(name).resets("0 0 * * MON").winners(3);
        let provider = LeaderboardServiceProvider::new()
            .board(weekly("best"))
            .board(weekly("fastest").ascending())
            .board(weekly("latest").keep_latest())
            .board(weekly("total").increment())
            .board(weekly("lives").decrement());
        application(url)
            .with_providers(|providers| {
                providers.add(provider);
            })
            .with_events(move |events, _| {
                events.listen(move |event: Event<PeriodEnded>| {
                    let heard = heard.clone();
                    async move { heard.lock().unwrap().push(PeriodEnded::clone(&event)) }
                });
            })
    })
    .await
}

/// `n` requests over every server at once, numbered from `first`: about three in four write,
/// and the fourth reads the top, the players around one, or one's standing.
async fn requests(
    cluster: &Cluster,
    players: &Arc<Vec<User>>,
    first: usize,
    n: usize,
) -> Vec<Done> {
    let players = players.clone();
    cluster
        .race(n, move |i| {
            let players = players.clone();
            let i = first + i;
            Box::pin(async move {
                // A spread of boards, players, requests and scores, the same each run.
                let r = i * 2_654_435_761 % 4_294_967_291;
                let board = r % BOARDS.len();
                let leaderboard = Leaderboard::of(BOARDS[board].0);
                let player = &players[r / 5 % players.len()];
                let of = Some(player.id.cast_signed());
                match (r / 60 % 4, r / 240 % 3) {
                    (3, 0) => Done::Read {
                        board,
                        of: None,
                        standings: leaderboard.top(20).await.unwrap(),
                    },
                    (3, 1) => Done::Read {
                        board,
                        of,
                        standings: leaderboard.around(player, 2).await.unwrap(),
                    },
                    (3, _) => Done::Read {
                        board,
                        of,
                        standings: leaderboard
                            .rank_of(player)
                            .await
                            .unwrap()
                            .into_iter()
                            .collect(),
                    },
                    _ => {
                        let score = i64::try_from(r / 720 % 997 + 1).unwrap();
                        let subscore = i64::try_from(r / 7 % 3).unwrap();
                        let record = leaderboard
                            .submit(player, score)
                            .subscore(subscore)
                            .await
                            .unwrap()
                            .record;
                        Done::Wrote {
                            board,
                            period: record.period,
                            owner: record.owner_id,
                            score,
                            subscore,
                            kept: record.score,
                        }
                    }
                }
            })
        })
        .await
}

/// Whether `a` ranks above `b` in `sort`: the score and the subscore in the board's sort, then
/// the earlier time, then the older record.
fn above(sort: Sort, a: &Record, b: &Record) -> bool {
    let scores = (a.score, a.subscore).cmp(&(b.score, b.subscore));
    let scores = if sort == Sort::Ascending {
        scores
    } else {
        scores.reverse()
    };
    scores
        .then(a.reached_at.cmp(&b.reached_at))
        .then(a.id.cmp(&b.id))
        .is_lt()
}

/// Panics unless `standings` of `board` are one run of ranks in its order, in one period.
fn in_order(board: usize, standings: &[Standing]) {
    let (name, sort) = BOARDS[board];
    for pair in standings.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        assert_eq!(a.rank + 1, b.rank, "{name}: one run of ranks");
        assert_eq!(a.record.period, b.record.period, "{name}: one period");
        assert!(
            above(sort, &a.record, &b.record),
            "{name}: #{} above #{}",
            a.rank,
            b.rank
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn eight_servers_write_read_and_end_a_week_at_once() {
    let heard = Arc::default();
    let cluster = servers(&heard).await;
    cluster.travel_to("2026-12-20T12:00:00Z");
    let players = cluster
        .on(0, async || {
            let mut players = Vec::new();
            for i in 0..12 {
                players.push(user(&format!("P{i}")).await);
            }
            Arc::new(players)
        })
        .await;

    // Half the servers' clocks are a second behind the others, across the week's end...
    for (i, app) in cluster.apps.iter().enumerate() {
        let at = if i < SERVERS / 2 {
            "2026-12-20T23:59:59.500Z"
        } else {
            "2026-12-21T00:00:00.500Z"
        };
        app.travel_to(at.parse::<laravel::time::Timestamp>().unwrap());
    }
    let mut done = requests(&cluster, &players, 0, 480).await;
    // ...then a minute on, every server runs the end task at once while the writes go on.
    cluster.travel_to("2026-12-21T00:01:00Z");
    let ends: Vec<_> = cluster
        .apps
        .iter()
        .map(|app| {
            let app = app.clone();
            tokio::spawn(async move { app.command("leaderboard:end-periods").await })
        })
        .collect();
    done.extend(requests(&cluster, &players, 480, 160).await);
    for end in ends {
        end.await.unwrap().assert_successful();
    }

    // Every read was one run of ranks in the order, from the top or holding its player; and
    // each board, period and owner's writes: the score, the subscore, and the score kept.
    let mut written: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for done in done {
        match done {
            Done::Read {
                board,
                of,
                standings,
            } => {
                in_order(board, &standings);
                match of {
                    None => assert!(standings.first().is_none_or(|top| top.rank == 1)),
                    Some(owner) => assert!(
                        standings.is_empty()
                            || standings
                                .iter()
                                .any(|standing| standing.record.owner_id == owner),
                        "{owner} in {:?}",
                        standings
                            .iter()
                            .map(|standing| standing.rank)
                            .collect::<Vec<_>>()
                    ),
                }
            }
            Done::Wrote {
                board,
                period,
                owner,
                score,
                subscore,
                kept,
            } => written
                .entry((board, period, owner))
                .or_default()
                .push((score, subscore, kept)),
        }
    }
    let periods: Vec<&str> = written
        .keys()
        .map(|(_, period, _)| period.as_str())
        .collect();
    assert!(periods.contains(&LAST_WEEK) && periods.contains(&THIS_WEEK));

    // Every write counted once, as each board keeps it, and `rank_of`, `around` and `count`
    // agreeing with the stored order.
    for (board, (name, _)) in BOARDS.iter().enumerate() {
        for period in [LAST_WEEK, THIS_WEEK] {
            let leaderboard = Leaderboard::of(*name).period(period);
            let (stored, count, reads) = cluster
                .on(0, async || {
                    let stored = leaderboard.top(1_000).await.unwrap();
                    let mut reads = Vec::new();
                    for standing in &stored {
                        let player = players
                            .iter()
                            .find(|player| player.id.cast_signed() == standing.record.owner_id)
                            .unwrap();
                        reads.push((
                            leaderboard.rank_of(player).await.unwrap(),
                            leaderboard.around(player, 1).await.unwrap(),
                        ));
                    }
                    (stored, leaderboard.count().await.unwrap(), reads)
                })
                .await;
            in_order(board, &stored);
            assert_eq!(count, u64::try_from(stored.len()).unwrap());
            let mut owners: Vec<i64> = stored
                .iter()
                .map(|standing| standing.record.owner_id)
                .collect();
            owners.sort_unstable();
            let wrote: Vec<i64> = written
                .keys()
                .filter(|(b, p, _)| *b == board && p == period)
                .map(|&(_, _, owner)| owner)
                .collect();
            assert_eq!(
                owners, wrote,
                "{name} {period}: a record for each who wrote"
            );

            for (at, (standing, (rank_of, around))) in stored.iter().zip(reads).enumerate() {
                let record = &standing.record;
                let writes = &written[&(board, period.to_owned(), record.owner_id)];
                let mut scores = writes.iter().map(|&(score, subscore, _)| (score, subscore));
                let kept = (record.score, record.subscore);
                match *name {
                    "best" => assert_eq!(scores.max(), Some(kept), "{name}"),
                    "fastest" => assert_eq!(scores.min(), Some(kept), "{name}"),
                    "latest" => assert!(scores.any(|score| score == kept), "{name}"),
                    _ => {
                        let (sum, subsum) = scores
                            .fold((0, 0), |(sum, subsum), (score, subscore)| {
                                (sum + score, subsum + subscore)
                            });
                        let sign = if *name == "lives" { -1 } else { 1 };
                        assert_eq!(
                            kept,
                            (sign * sum, sign * subsum),
                            "{name}: each amount once"
                        );
                        // Each write saw the ones before it, so no two gave back one total.
                        let mut totals: Vec<i64> =
                            writes.iter().map(|&(_, _, kept)| kept).collect();
                        totals.sort_unstable();
                        totals.dedup();
                        assert_eq!(totals.len(), writes.len(), "{name}");
                    }
                }
                assert_eq!(rank_of.as_ref(), Some(standing), "{name}: rank_of");
                let width = stored.len().min(3);
                let start = at.saturating_sub(1).min(stored.len() - width);
                assert_eq!(around, stored[start..start + width], "{name}: around");
            }
        }
    }

    // Each board's last week was sent once, with its top 3 as the reads rank them.
    let mut ended = heard.lock().unwrap().clone();
    ended.sort_by(|a, b| a.board.cmp(&b.board));
    let boards: Vec<(&str, &str)> = ended
        .iter()
        .map(|event| (event.board.as_str(), event.period.period.as_str()))
        .collect();
    assert_eq!(
        boards,
        [
            ("best", LAST_WEEK),
            ("fastest", LAST_WEEK),
            ("latest", LAST_WEEK),
            ("lives", LAST_WEEK),
            ("total", LAST_WEEK),
        ]
    );
    for event in &ended {
        let winners = cluster
            .on(0, async || {
                Leaderboard::of(&event.board)
                    .previous()
                    .top(3)
                    .await
                    .unwrap()
            })
            .await;
        assert_eq!(event.winners, winners, "{}", event.board);
        let periods = cluster
            .on(0, async || {
                Leaderboard::of(&event.board).periods().get().await.unwrap()
            })
            .await;
        let periods: Vec<(&str, bool)> = periods
            .iter()
            .map(|period| (period.period.as_str(), period.announced_at.is_some()))
            .collect();
        assert_eq!(
            periods,
            [(THIS_WEEK, false), (LAST_WEEK, true)],
            "{}",
            event.board
        );
    }
}
