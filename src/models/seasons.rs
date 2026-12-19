//! A board's periods and its next reset. `previous()` and `period(key)` are the foundation's, in
//! `leaderboard.rs`; `PeriodEnded` and the prune are in `console/`.

use laravel::db;
use laravel::time::Timestamp;

use crate::integrations::organization::current_organization;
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
        LeaderboardPeriod::query()
            .filter(
                LeaderboardPeriod::organization_id.eq(current_organization())
                    & LeaderboardPeriod::board.eq(self.name.as_str()),
            )
            // `all`, a board that never resets, has no start: its id orders it.
            .order_by(LeaderboardPeriod::starts_at.desc())
            .order_by(LeaderboardPeriod::id.desc())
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
        let resolved = self.resolve().await?;
        Ok(resolved.defined.period_at(resolved.now).ends_at)
    }
}

#[cfg(test)]
mod tests {
    use laravel::db::{self, values};

    use crate::Leaderboard;
    use crate::common::cluster;
    use crate::models::ranking;

    /// `previous()` and `period(key)` resolve to the records of the periods they name.
    #[tokio::test]
    async fn previous_and_a_key_read_their_own_periods() {
        let cluster = cluster(1).await;
        cluster
            .on(0, async || {
                for (period, owner) in [
                    ("2026-12-07T00:00Z", 1),
                    ("2026-12-14T00:00Z", 2),
                    ("2026-12-14T00:00Z", 3),
                ] {
                    let at: laravel::time::Timestamp = "2026-12-15T10:00:00Z".parse().unwrap();
                    db::table("leaderboard_records")
                        .insert(values! {
                            organization_id: 0, board: "weekly", period: period, owner_type: "users",
                            owner_id: owner, score: owner * 10, subscore: 0, metadata: "{}",
                            reached_at: at, created_at: at, updated_at: at,
                        })
                        .await
                        .unwrap();
                }
            })
            .await;
        // 2026-12-19 is in the week from Monday 2026-12-14.
        cluster.travel_to("2026-12-19T10:00:00Z");
        let owners = |board: Leaderboard| {
            cluster.on(0, async move || {
                let resolved = board.resolve().await.unwrap();
                let records = ranking::ordered(resolved.records(), resolved.defined.board.sort);
                let records = records.get().await.unwrap();
                (
                    resolved.period,
                    records.iter().map(|r| r.owner_id).collect::<Vec<_>>(),
                )
            })
        };
        let weekly = Leaderboard::of("weekly");
        assert_eq!(
            owners(weekly.clone()).await,
            ("2026-12-14T00:00Z".to_owned(), vec![3, 2])
        );
        assert_eq!(
            owners(weekly.previous()).await,
            ("2026-12-07T00:00Z".to_owned(), vec![1])
        );
        assert_eq!(
            owners(weekly.period("2026-12-07T00:00Z")).await,
            ("2026-12-07T00:00Z".to_owned(), vec![1])
        );
        assert_eq!(
            owners(weekly.period("2026-11-30T00:00Z")).await.1,
            Vec::<i64>::new(),
            "a key with no records is an empty board"
        );
        // A week later, what was current is the previous one.
        cluster.travel_to("2026-12-26T10:00:00Z");
        assert_eq!(owners(weekly.previous()).await.1, vec![3, 2]);
        assert_eq!(owners(weekly.clone()).await.1, Vec::<i64>::new());
        // A board that never resets has no previous period.
        assert_eq!(owners(Leaderboard::of("kills").previous()).await.0, "");
    }
}
