//! What the package dispatches.

use laravel::event::Event;
use serde::{Deserialize, Serialize};

use crate::{LeaderboardPeriod, Standing};

/// A board's period is over: `leaderboard:end-periods` sends it once the period's end is
/// `LEADERBOARD_END_GRACE_SECONDS` past, with the period's top
/// [`winners`](crate::Board::winners), so the app can pay prizes. It goes out once per
/// organization and period, and at least once: only a crash after its listeners ran and before
/// it was marked sent sends it again, so a listener keys what it pays with [`key`](Self::key).
///
/// ```no_run
/// use laravel::event::{Event, listener};
/// use laravel_leaderboard::PeriodEnded;
///
/// #[listener]
/// pub async fn announce(event: Event<PeriodEnded>) -> laravel::Result<()> {
///     for winner in &event.winners {
///         println!("{} #{}: {} ({})", event.board, winner.rank, winner.record.owner_id, event.key(winner));
///     }
///     Ok(())
/// }
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Event)]
#[non_exhaustive]
pub struct PeriodEnded {
    /// The board's name.
    pub board: String,
    /// The period that ended.
    pub period: LeaderboardPeriod,
    /// Its best, best first: as many as the board's `winners`, or fewer.
    pub winners: Vec<Standing>,
    /// The organization whose board it is, `0` without the `organization` feature.
    pub organization_id: i64,
}

impl PeriodEnded {
    /// The key of `winner`'s prize: the organization, the board, the period and the owner, as
    /// `leaderboard:0:weekly-kills:2026-12-14T00:00Z:users:42`, for laravel-rewards' `.key(..)` or
    /// any once-only store, so a prize is paid once if the event comes twice.
    ///
    /// ```no_run
    /// # fn example(event: &laravel_leaderboard::PeriodEnded) {
    /// let first = &event.winners[0];
    /// let key = event.key(first);
    /// # }
    /// ```
    #[must_use]
    pub fn key(&self, winner: &Standing) -> String {
        format!(
            "leaderboard:{}:{}:{}:{}:{}",
            self.organization_id,
            self.board,
            self.period.period,
            winner.record.owner_type,
            winner.record.owner_id
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prize_key_names_the_organization_board_period_and_owner() {
        let period: LeaderboardPeriod = serde_json::from_value(serde_json::json!({
            "id": 1, "organization_id": 0, "board": "weekly-kills", "period": "2026-12-14T00:00Z",
            "starts_at": "2026-12-14T00:00:00Z", "ends_at": "2026-12-21T00:00:00Z",
            "announced_at": null, "attempts": 0, "locked_until": null, "last_error": null,
            "created_at": "2026-12-14T00:00:00Z", "updated_at": "2026-12-14T00:00:00Z",
        }))
        .unwrap();
        let winner: Standing = serde_json::from_value(serde_json::json!({
            "rank": 1, "id": 9, "organization_id": 0, "board": "weekly-kills",
            "period": "2026-12-14T00:00Z", "owner_type": "users", "owner_id": 42, "score": 120,
            "subscore": 0, "metadata": {}, "reached_at": "2026-12-15T10:00:00Z",
            "created_at": "2026-12-15T10:00:00Z", "updated_at": "2026-12-15T10:00:00Z",
        }))
        .unwrap();
        let event = PeriodEnded {
            board: "weekly-kills".into(),
            period,
            winners: vec![winner.clone()],
            organization_id: 0,
        };
        assert_eq!(
            event.key(&winner),
            "leaderboard:0:weekly-kills:2026-12-14T00:00Z:users:42"
        );
        assert_eq!(winner.rank, 1);
        assert_eq!(winner.record.score, 120);
    }
}
