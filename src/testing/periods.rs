//! Ending periods from a test.

use laravel::time::SignedDuration;

/// Runs `leaderboard:end-periods` now, as if `LEADERBOARD_END_GRACE_SECONDS` had passed, so a
/// test that travels past a reset gets its `PeriodEnded`. A period whose listener failed still
/// waits out its backoff: travel past it to send it again.
///
/// ```no_run
/// # async fn example() {
/// laravel_leaderboard::testing::end_periods().await;
/// # }
/// ```
///
/// # Panics
///
/// When a `PeriodEnded` listener fails, with its error, or the database can't be read.
pub async fn end_periods() {
    if let Err(error) = crate::console::end_periods::end(SignedDuration::ZERO).await {
        panic!("leaderboard:end-periods failed: {error}");
    }
}
