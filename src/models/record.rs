use laravel::db::{self, col};
use laravel::model::model;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::HasScores;

/// One owner's score on one board in one period: its subscore, its metadata, and when it reached
/// the score, which breaks a tie. [`Leaderboard::submit`](crate::Leaderboard::submit) writes it,
/// and the reads rank it.
///
/// ```no_run
/// use laravel_leaderboard::prelude::*;
///
/// # async fn example(user: impl HasScores) -> laravel::Result<()> {
/// let submitted = Leaderboard::of("weekly-kills").submit(&user, 120).await?;
/// let record = submitted.record;
/// println!("best {} in {}, reached at {}", record.score, record.period, record.reached_at);
/// # Ok(()) }
/// ```
///
/// With the `organization` feature, a record belongs to the organization that was current when
/// it was written, and laravel-organization refuses an app's own read without its scope: read
/// them with `Record::scoped()`.
#[cfg_attr(
    feature = "organization",
    laravel_organization::belongs_to_organization
)]
#[model(table = "leaderboard_records", hooks)]
#[derive(Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct Record {
    pub id: i64,
    /// The organization it belongs to, `0` without the `organization` feature.
    #[default]
    pub organization_id: i64,
    /// The board's name.
    pub board: String,
    /// The period's key: its start, as `2026-12-14T00:00Z`, or `all` for a board that never
    /// resets.
    pub period: String,
    /// The owning model's table, such as `users`.
    pub owner_type: String,
    pub owner_id: i64,
    pub score: i64,
    /// What breaks a tie of scores, in the board's sort; 0 without one.
    #[default]
    pub subscore: i64,
    /// The application's own details of the submission that last changed it, such as the map:
    /// any JSON, `{}` for none.
    pub metadata: serde_json::Value,
    /// When it reached its score: a later submission that only ties keeps it.
    pub reached_at: Timestamp,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl Record {
    /// The model that owns it, when it's an `M`: `None` for another model's record, or one whose
    /// model was deleted.
    ///
    /// ```no_run
    /// # async fn example<User: laravel_leaderboard::HasScores>(record: laravel_leaderboard::Record) -> laravel::Result<()> {
    /// let user: Option<User> = record.owner::<User>().await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// When the database can't be read.
    pub async fn owner<M: HasScores>(&self) -> laravel::Result<Option<M>> {
        if self.owner_type != M::META.table {
            return Ok(None);
        }
        // ponytail: the default connection's table, which is the model's unless it names another.
        db::table(M::META.table)
            .filter(col(M::META.key.name()).eq(self.owner_id))
            .first::<M>()
            .await
    }
}

/// A record and its rank: 1 for the best. No two records of a board share a rank: a tie of
/// scores goes to the better subscore, then to the record that reached it first. In JSON the
/// record's fields sit beside `rank`.
///
/// ```no_run
/// use laravel_leaderboard::prelude::*;
///
/// # async fn example(user: impl HasScores) -> laravel::Result<()> {
/// if let Some(standing) = Leaderboard::of("weekly-kills").rank_of(&user).await? {
///     println!("#{} with {}", standing.rank, standing.record.score);
/// }
/// # Ok(()) }
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Standing {
    pub rank: u64,
    #[serde(flatten)]
    pub record: Record,
}

impl Standing {
    #[expect(dead_code, reason = "steps 2 and 3 rank with it")]
    pub(crate) const fn new(rank: u64, record: Record) -> Self {
        Self { rank, record }
    }
}
