//! Step 3: a board's periods and its next reset. `previous()` and `period(key)` are the
//! foundation's, in `leaderboard.rs`; `PeriodEnded` and the prune are in `console/`.

use laravel::db;
use laravel::time::Timestamp;

use crate::{Leaderboard, LeaderboardPeriod};

impl Leaderboard {
    /// The board's periods in the current organization, newest first: a query, so `.limit(10)`
    /// and filters such as `LeaderboardPeriod::announced_at.is_not_null()` work on it. A period
    /// is listed once it has a record.
    ///
    /// ```no_run
    /// use laravel_leaderboard::prelude::*;
    ///
    /// # async fn example() -> laravel::Result<()> {
    /// let recent = Leaderboard::of("weekly-kills").periods().limit(10).get().await?;
    /// # Ok(()) }
    /// ```
    pub fn periods(&self) -> db::Builder<LeaderboardPeriod> {
        todo!("step 3")
    }

    /// When the board next starts a new period, by its schedule and the app's clock: `None` for
    /// a board that never resets.
    ///
    /// ```no_run
    /// use laravel_leaderboard::prelude::*;
    ///
    /// # async fn example() -> laravel::Result<()> {
    /// if let Some(reset) = Leaderboard::of("weekly-kills").next_reset().await? {
    ///     println!("Resets at {reset}");
    /// }
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// [`UnknownBoard`](crate::Error::UnknownBoard) for a board no provider defined.
    pub async fn next_reset(&self) -> laravel::Result<Option<Timestamp>> {
        todo!("step 3")
    }
}
