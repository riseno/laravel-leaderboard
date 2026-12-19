//! Helpers for an app's tests: the assertions (step 4) and `end_periods` (step 3, in
//! `periods.rs`). They read the test's database, so they work with `laravel::event::fake()`.

mod periods;

pub use periods::end_periods;

use crate::HasScores;

/// Panics unless `owner`'s record on `board`, in its current period, has the score `score`.
///
/// ```no_run
/// # async fn example(user: impl laravel_leaderboard::HasScores) {
/// laravel_leaderboard::testing::assert_score(&user, "weekly-kills", 120).await;
/// # }
/// ```
pub async fn assert_score<M: HasScores>(owner: &M, board: &str, score: i64) {
    let _ = (owner, board, score);
    todo!("step 4")
}

/// Panics unless `owner` ranks `rank` on `board` in its current period.
///
/// ```no_run
/// # async fn example(user: impl laravel_leaderboard::HasScores) {
/// laravel_leaderboard::testing::assert_rank(&user, "weekly-kills", 1).await;
/// # }
/// ```
pub async fn assert_rank<M: HasScores>(owner: &M, board: &str, rank: u64) {
    let _ = (owner, board, rank);
    todo!("step 4")
}

/// Panics if `owner` has a record on `board` in its current period.
///
/// ```no_run
/// # async fn example(user: impl laravel_leaderboard::HasScores) {
/// laravel_leaderboard::testing::assert_not_ranked(&user, "weekly-kills").await;
/// # }
/// ```
pub async fn assert_not_ranked<M: HasScores>(owner: &M, board: &str) {
    let _ = (owner, board);
    todo!("step 4")
}
