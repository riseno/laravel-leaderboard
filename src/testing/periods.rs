//! Step 3: ending periods from a test.

/// Runs `leaderboard:end-periods` now, as if `LEADERBOARD_END_GRACE_SECONDS` had passed, so a
/// test that travels past a reset gets its `PeriodEnded`.
///
/// ```no_run
/// # async fn example() {
/// laravel_leaderboard::testing::end_periods().await;
/// # }
/// ```
pub async fn end_periods() {
    todo!("step 3")
}
