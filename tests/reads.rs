//! Reading a board: the top in both sorts with every kind of tie, a page at a time, agreeing with
//! `rank_of` and `around` on every rank; `around` at the ends; `only`; other periods; the count;
//! the owners of a page; and `around` while other servers write.

mod common;

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{User, cluster, team, user};
use laravel::db;
use laravel_leaderboard::prelude::*;

/// Each standing's owner and rank.
fn ranks(standings: &[Standing]) -> Vec<(i64, u64)> {
    standings
        .iter()
        .map(|standing| (standing.record.owner_id, standing.rank))
        .collect()
}

/// `users`' keys, as records keep them.
fn ids<'a>(users: impl IntoIterator<Item = &'a User>) -> Vec<i64> {
    users
        .into_iter()
        .map(|user| user.id.cast_signed())
        .collect()
}

#[tokio::test]
async fn the_top_breaks_ties_in_both_sorts_and_agrees_with_rank_of_and_around() {
    let cluster = cluster(1).await;
    let users = cluster
        .on(0, async || {
            let mut users = Vec::new();
            for name in ["Ada", "Bo", "Cy", "Di", "Ed", "Flo"] {
                users.push(user(name).await);
            }
            users
        })
        .await;
    // Who, score, subscore, when: ties of score (Bo, Cy, Di, Ed), of the subscore too (Bo, Di,
    // Ed), and of the time too (Di, Ed), which the older record breaks...
    let submissions = [
        (0, 10, 0, "2026-12-19T10:00:00Z"),
        (1, 20, 0, "2026-12-19T10:00:00Z"),
        (5, 30, -1, "2026-12-19T10:00:00Z"),
        (2, 20, 5, "2026-12-19T11:00:00Z"),
        (3, 20, 0, "2026-12-19T11:00:00Z"),
        (4, 20, 0, "2026-12-19T11:00:00Z"),
    ];
    for (who, score, subscore, at) in submissions {
        cluster.travel_to(at);
        cluster
            .on(0, async || {
                let owner = &users[who];
                Leaderboard::of("kills")
                    .submit(owner, score)
                    .subscore(subscore)
                    .await
                    .unwrap();
                Leaderboard::of("speedrun")
                    .submit(owner, 1_000 + score)
                    .subscore(subscore)
                    .await
                    .unwrap();
            })
            .await;
    }

    cluster
        .on(0, async || {
            for (board, order) in [
                ("kills", [5, 2, 1, 3, 4, 0]),
                ("speedrun", [0, 1, 3, 4, 2, 5]),
            ] {
                let board = Leaderboard::of(board);
                let top = board.top(10).await.unwrap();
                let expected: Vec<(i64, u64)> = order
                    .iter()
                    .zip(1..)
                    .map(|(&who, rank)| (users[who].id.cast_signed(), rank))
                    .collect();
                assert_eq!(ranks(&top), expected, "{board:?}");

                let mut pages = Vec::new();
                for page in 1..=2 {
                    pages.extend(board.top(4).page(page).await.unwrap());
                }
                assert_eq!(pages, top, "{board:?}: the pages make the top");
                assert!(board.top(4).page(3).await.unwrap().is_empty());
                assert_eq!(board.top(1).await.unwrap(), top[..1]);

                for (i, standing) in top.iter().enumerate() {
                    let owner = &users[order[i]];
                    let mine = board.rank_of(owner).await.unwrap();
                    assert_eq!(mine.as_ref(), Some(standing), "{board:?}: #{}", i + 1);
                    let around = board.around(owner, 1).await.unwrap();
                    let from = i.saturating_sub(1).min(top.len() - 3);
                    assert_eq!(around, top[from..from + 3], "{board:?}: around #{}", i + 1);
                }
                assert_eq!(board.count().await.unwrap(), 6);
            }
        })
        .await;
}

#[tokio::test]
async fn a_top_of_none_or_over_a_thousand_or_page_zero_is_refused() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            let kills = Leaderboard::of("kills");
            kills.submit(&taylor, 1).await.unwrap();
            for refused in [
                kills.top(0).await.unwrap_err(),
                kills.top(1_001).await.unwrap_err(),
                kills.top(10).page(0).await.unwrap_err(),
            ] {
                assert!(refused.is_invalid_leaderboard_input(), "{refused}");
            }
            assert!(
                kills
                    .top(1_001)
                    .await
                    .unwrap_err()
                    .to_string()
                    .contains("give 1 to 1,000"),
            );
            assert_eq!(kills.top(1_000).await.unwrap().len(), 1);
        })
        .await;
}

#[tokio::test]
async fn around_fills_from_the_other_side_at_the_ends() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            // More than `around` reads at once, so it reads from the middle...
            let mut users = Vec::new();
            for i in 0..40 {
                let player = user(&format!("P{i}")).await;
                Leaderboard::of("kills")
                    .submit(&player, 1_000 - i * 10)
                    .await
                    .unwrap();
                users.push(player);
            }
            let ranks_around = async |who: usize, n| {
                let around = Leaderboard::of("kills")
                    .around(&users[who], n)
                    .await
                    .unwrap();
                let owners: Vec<i64> = around.iter().map(|it| it.record.owner_id).collect();
                let ranks: Vec<u64> = around.iter().map(|it| it.rank).collect();
                assert_eq!(
                    owners,
                    ranks
                        .iter()
                        .map(|&rank| ids(&users)[rank as usize - 1])
                        .collect::<Vec<_>>(),
                    "each standing is its rank's"
                );
                ranks
            };
            assert_eq!(ranks_around(0, 2).await, [1, 2, 3, 4, 5], "at the top");
            assert_eq!(ranks_around(1, 2).await, [1, 2, 3, 4, 5]);
            assert_eq!(
                ranks_around(29, 2).await,
                [28, 29, 30, 31, 32],
                "in the middle"
            );
            assert_eq!(ranks_around(38, 2).await, [36, 37, 38, 39, 40]);
            assert_eq!(
                ranks_around(39, 2).await,
                [36, 37, 38, 39, 40],
                "at the bottom"
            );
            assert_eq!(ranks_around(29, 0).await, [30], "the player alone");
            assert_eq!(ranks_around(29, 100).await, (1..=40).collect::<Vec<_>>());

            let newcomer = user("Newcomer").await;
            let kills = Leaderboard::of("kills");
            assert!(kills.around(&newcomer, 2).await.unwrap().is_empty());
            assert_eq!(kills.rank_of(&newcomer).await.unwrap(), None);
            let refused = kills.around(&users[4], 101).await.unwrap_err();
            assert!(refused.is_invalid_leaderboard_input(), "{refused}");
            assert!(refused.to_string().contains("give 0 to 100"), "{refused}");
        })
        .await;
}

#[tokio::test]
async fn only_ranks_among_the_owners_it_names_of_one_kind() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let kills = Leaderboard::of("kills");
            let mut users = Vec::new();
            for (name, score) in [("Ada", 50), ("Bo", 40), ("Cy", 30), ("Di", 20)] {
                let player = user(name).await;
                kills.submit(&player, score).await.unwrap();
                users.push(player);
            }
            // The first teams' keys are the first users' too.
            let (reds, blues) = (team("Reds").await, team("Blues").await);
            kills.submit(&reds, 100).await.unwrap();
            kills.submit(&blues, 35).await.unwrap();

            let nobody = 9_999;
            let friends = kills.only::<User>([users[1].id, users[3].id, nobody]);
            assert_eq!(
                ranks(&friends.top(10).await.unwrap()),
                [
                    (users[1].id.cast_signed(), 1),
                    (users[3].id.cast_signed(), 2)
                ]
            );
            assert_eq!(friends.rank_of(&users[3]).await.unwrap().unwrap().rank, 2);
            assert_eq!(
                friends.rank_of(&users[0]).await.unwrap(),
                None,
                "not a friend"
            );
            assert_eq!(
                friends.rank_of(&reds).await.unwrap(),
                None,
                "a team isn't a user, whatever its key"
            );
            assert_eq!(ranks(&friends.around(&users[3], 5).await.unwrap()).len(), 2);
            assert_eq!(friends.count().await.unwrap(), 2);

            let teams = kills.only::<common::Team>([reds.id, blues.id]);
            assert_eq!(
                ranks(&teams.top(10).await.unwrap()),
                [(reds.id, 1), (blues.id, 2)]
            );
            // Bo and the Blues share a key...
            let standing = |standing: Option<Standing>| {
                let standing = standing.unwrap();
                (standing.record.owner_type, standing.rank)
            };
            assert_eq!(
                standing(kills.rank_of(&users[1]).await.unwrap()),
                ("users".to_owned(), 3)
            );
            assert_eq!(
                standing(kills.rank_of(&blues).await.unwrap()),
                ("teams".to_owned(), 4)
            );
            assert_eq!(kills.count().await.unwrap(), 6);

            let crowd = kills.only::<User>(1..=1_001);
            let refused = [
                crowd.top(10).await.unwrap_err(),
                crowd.rank_of(&users[0]).await.unwrap_err(),
                crowd.around(&users[0], 1).await.unwrap_err(),
                crowd.count().await.unwrap_err(),
            ];
            for refused in refused {
                assert!(refused.is_invalid_leaderboard_input(), "{refused}");
            }
            assert_eq!(kills.only::<User>(1..=1_000).count().await.unwrap(), 4);
        })
        .await;
}

#[tokio::test]
async fn previous_and_period_read_another_period() {
    let cluster = cluster(1).await;
    let (ada, bo) = cluster
        .on(0, async || (user("Ada").await, user("Bo").await))
        .await;
    let weekly = Leaderboard::of("weekly");
    cluster.travel_to("2026-12-15T12:00:00Z");
    cluster
        .on(0, async || {
            weekly.submit(&ada, 50).await.unwrap();
            weekly.submit(&bo, 70).await.unwrap();
            Leaderboard::of("kills").submit(&ada, 5).await.unwrap();
        })
        .await;
    cluster.travel_to("2026-12-22T12:00:00Z");
    cluster
        .on(0, async || {
            weekly.submit(&ada, 10).await.unwrap();

            let this_week = weekly.top(10).await.unwrap();
            assert_eq!(ranks(&this_week), [(ada.id.cast_signed(), 1)]);
            assert_eq!(this_week[0].record.period, "2026-12-21T00:00Z");
            let last_week = weekly.previous().top(10).await.unwrap();
            assert_eq!(
                ranks(&last_week),
                [(bo.id.cast_signed(), 1), (ada.id.cast_signed(), 2)]
            );
            assert_eq!(last_week[1].record.score, 50);
            assert_eq!(weekly.previous().count().await.unwrap(), 2);
            assert_eq!(weekly.count().await.unwrap(), 1);
            assert_eq!(weekly.rank_of(&bo).await.unwrap(), None);

            let then = weekly.period("2026-12-14T00:00Z");
            assert_eq!(then.rank_of(&ada).await.unwrap().as_ref(), last_week.get(1));
            assert_eq!(then.around(&ada, 1).await.unwrap(), last_week);
            assert!(weekly.period("1999").top(10).await.unwrap().is_empty());

            let kills = Leaderboard::of("kills");
            assert_eq!(kills.count().await.unwrap(), 1);
            assert!(
                kills.previous().top(10).await.unwrap().is_empty(),
                "a board that never resets has no previous period"
            );
            assert_eq!(kills.previous().rank_of(&ada).await.unwrap(), None);
        })
        .await;
}

#[tokio::test]
async fn a_period_key_matches_exactly_whatever_the_databases_collation() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let ada = user("Ada").await;
            let kills = Leaderboard::of("kills");
            kills.submit(&ada, 5).await.unwrap();
            assert_eq!(kills.period("all").count().await.unwrap(), 1);
            // MySQL's default collation, utf8mb4_0900_ai_ci, reads these as "all".
            for spelling in ["ALL", "All", "all "] {
                assert_eq!(
                    kills.period(spelling).count().await.unwrap(),
                    0,
                    "{spelling:?}"
                );
                assert_eq!(kills.period(spelling).rank_of(&ada).await.unwrap(), None);
            }
        })
        .await;
}

#[tokio::test]
async fn an_unknown_board_is_refused_by_every_read() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            let unknown = Leaderboard::of("kils");
            let refused = [
                unknown.top(10).await.unwrap_err(),
                unknown.rank_of(&taylor).await.unwrap_err(),
                unknown.around(&taylor, 5).await.unwrap_err(),
                unknown.count().await.unwrap_err(),
            ];
            for refused in refused {
                assert!(refused.is_unknown_board(), "{refused}");
            }
        })
        .await;
}

#[tokio::test]
async fn owners_are_one_query_of_the_kind_asked_for() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let kills = Leaderboard::of("kills");
            // Ada has no record, but Ada's key is the team's...
            let (ada, bo, cy, di) = (
                user("Ada").await,
                user("Bo").await,
                user("Cy").await,
                user("Di").await,
            );
            let reds = team("Reds").await;
            assert_eq!(ada.id.cast_signed(), reds.id);
            for (owner, score) in [(&bo, 30), (&cy, 20), (&di, 10)] {
                kills.submit(owner, score).await.unwrap();
            }
            kills.submit(&reds, 40).await.unwrap();
            db::table("users")
                .filter(db::col("id").eq(cy.id))
                .delete()
                .await
                .unwrap();

            let top = kills.top(10).await.unwrap();
            let queries = Arc::new(AtomicUsize::new(0));
            let counted = Arc::clone(&queries);
            db::listen(move |query| {
                if query.sql.contains("users") {
                    counted.fetch_add(1, Ordering::Relaxed);
                }
            });
            let users = Standing::owners::<User>(&top).await.unwrap();
            assert_eq!(queries.load(Ordering::Relaxed), 1, "one query");
            let mut names: Vec<(i64, String)> = users
                .into_iter()
                .map(|(id, user)| (id, user.name))
                .collect();
            names.sort();
            assert_eq!(
                names,
                [
                    (bo.id.cast_signed(), "Bo".to_owned()),
                    (di.id.cast_signed(), "Di".to_owned())
                ],
                "neither the deleted user nor the team's key"
            );
            let teams = Standing::owners::<common::Team>(&top).await.unwrap();
            assert_eq!(
                teams
                    .into_iter()
                    .map(|(id, team)| (id, team.name))
                    .collect::<Vec<_>>(),
                [(reds.id, "Reds".to_owned())]
            );
            assert!(Standing::owners::<User>(&[]).await.unwrap().is_empty());
            assert_eq!(queries.load(Ordering::Relaxed), 1, "none for no standings");
        })
        .await;
}

/// What a request of the race below gave: a write's nothing, or the window `around` read for an
/// owner with `n` on each side.
type Read = laravel::Result<Option<(i64, u32, Vec<Standing>)>>;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn around_holds_the_player_while_other_servers_write() {
    let cluster = cluster(4).await;
    let players = cluster
        .on(0, async || {
            // More than `around` reads at once, so it reads from the middle...
            let mut players = Vec::new();
            for i in 0..40 {
                let player = user(&format!("P{i}")).await;
                Leaderboard::of("rating")
                    .submit(&player, i * 10)
                    .await
                    .unwrap();
                players.push(player);
            }
            Arc::new(players)
        })
        .await;

    // Every other request rates a player anew, which moves them past others, and the rest read
    // the window around one...
    let results = cluster
        .race(1_200, |i| {
            let players = Arc::clone(&players);
            Box::pin(async move {
                let player = &players[i % players.len()];
                let rating = Leaderboard::of("rating");
                if i % 2 == 0 {
                    let n = u32::try_from(i % 4).unwrap();
                    let around = rating.around(player, n).await?;
                    Ok(Some((player.id.cast_signed(), n, around)))
                } else {
                    let score = i64::try_from(i * 7_919 % 1_000).unwrap();
                    rating.submit(player, score).await.map(|_| None)
                }
            }) as Pin<Box<dyn Future<Output = Read> + Send>>
        })
        .await;

    for result in results {
        let Some((owner, n, around)) = result.unwrap() else {
            continue;
        };
        let width = if n == 0 { 1 } else { 5 };
        assert_eq!(around.len(), width, "{n} each side of {owner}");
        let ranks = ranks(&around);
        let first = ranks[0].1;
        assert!(
            ranks
                .iter()
                .map(|&(_, rank)| rank)
                .eq(first..first + width as u64),
            "one run of ranks: {ranks:?}"
        );
        assert!(
            ranks.iter().any(|&(id, _)| id == owner),
            "{owner} is in its window: {ranks:?}"
        );
    }
}

#[cfg(feature = "organization")]
mod organizations {
    use laravel_organization::OrganizationServiceProvider;
    use laravel_organization::prelude::*;

    use super::*;
    use crate::common::{application, boards, cluster_with, organization};

    impl HasOrganizations for User {}

    #[tokio::test]
    async fn each_organization_ranks_its_own_records() {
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
                let (ada, bo) = (user("Ada").await, user("Bo").await);
                let kills = Leaderboard::of("kills");
                bow.execute(|| kills.submit(&ada, 10)).await.unwrap();
                bow.execute(|| kills.submit(&bo, 20)).await.unwrap();
                leith.execute(|| kills.submit(&ada, 30)).await.unwrap();

                let bows = bow.execute(|| kills.top(10)).await.unwrap();
                assert_eq!(
                    ranks(&bows),
                    [(bo.id.cast_signed(), 1), (ada.id.cast_signed(), 2)]
                );
                let leiths = leith.execute(|| kills.top(10)).await.unwrap();
                assert_eq!(ranks(&leiths), [(ada.id.cast_signed(), 1)]);
                assert_eq!(leiths[0].record.organization_id, 2);

                let rank = async |organization: &laravel_organization::Organization| {
                    let mine = organization.execute(|| kills.rank_of(&ada)).await.unwrap();
                    mine.unwrap().rank
                };
                assert_eq!((rank(&bow).await, rank(&leith).await), (2, 1));
                assert_eq!(
                    leith.execute(|| kills.around(&ada, 5)).await.unwrap().len(),
                    1
                );
                assert_eq!(leith.execute(|| kills.count()).await.unwrap(), 1);
                assert!(
                    kills.top(10).await.unwrap().is_empty(),
                    "none outside an organization"
                );
            })
            .await;
    }
}
