//! Helpers for an app's tests: the assertions and `end_periods` (in `periods.rs`). They read the
//! test's database, so they work with `laravel::event::fake()`.

mod periods;

pub use periods::end_periods;

use crate::models::leaderboard::Resolved;
use crate::models::owner::Owner;
use crate::models::ranking;
use crate::{HasScores, Leaderboard, Record};

/// Panics unless `owner`'s record on `board`, in its current period and the current
/// organization, has the score `score`, saying what it found: no record, or another score.
///
/// ```no_run
/// # async fn example(user: impl laravel_leaderboard::HasScores) {
/// laravel_leaderboard::testing::assert_score(&user, "weekly-kills", 120).await;
/// # }
/// ```
pub async fn assert_score<M: HasScores>(owner: &M, board: &str, score: i64) {
    let (_, record, who) = record(owner, board).await;
    match record {
        None => panic!("{who} has no record, so no score of {score}"),
        Some(record) => assert!(
            record.score == score,
            "{who} has the score {}, not {score}",
            record.score
        ),
    }
}

/// Panics unless `owner` ranks `rank` on `board`, in its current period and the current
/// organization, saying what it found: no record, or another rank.
///
/// ```no_run
/// # async fn example(user: impl laravel_leaderboard::HasScores) {
/// laravel_leaderboard::testing::assert_rank(&user, "weekly-kills", 1).await;
/// # }
/// ```
pub async fn assert_rank<M: HasScores>(owner: &M, board: &str, rank: u64) {
    let (resolved, record, who) = record(owner, board).await;
    let Some(record) = record else {
        panic!("{who} has no record, so no rank of {rank}");
    };
    let ranks = ranking::rank(&resolved, &record)
        .await
        .unwrap_or_else(|error| panic!("{who}'s rank couldn't be read: {error}"));
    assert!(
        ranks == rank,
        "{who} ranks {ranks} with {}, not {rank}",
        record.score
    );
}

/// Panics if `owner` has a record on `board`, in its current period and the current
/// organization, saying its score.
///
/// ```no_run
/// # async fn example(user: impl laravel_leaderboard::HasScores) {
/// laravel_leaderboard::testing::assert_not_ranked(&user, "weekly-kills").await;
/// # }
/// ```
pub async fn assert_not_ranked<M: HasScores>(owner: &M, board: &str) {
    let (_, record, who) = record(owner, board).await;
    if let Some(record) = record {
        panic!("{who} has a record, with the score {}", record.score);
    }
}

/// `board` resolved to its current period, `owner`'s record there, and who it is for a panic's
/// message, such as `users 7 on "weekly-kills" in 2026-12-14T00:00Z`.
async fn record<M: HasScores>(owner: &M, board: &str) -> (Resolved, Option<Record>, String) {
    let resolved = Leaderboard::of(board)
        .resolve()
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let owner = Owner::of(owner);
    let who = format!(
        "{} {} on {board:?} in {}",
        owner.kind, owner.id, resolved.period
    );
    let record = resolved
        .records()
        .filter(Record::owner_type.eq(owner.kind) & Record::owner_id.eq(owner.id))
        .first()
        .await
        .unwrap_or_else(|error| panic!("{who}'s record couldn't be read: {error}"));
    (resolved, record, who)
}
