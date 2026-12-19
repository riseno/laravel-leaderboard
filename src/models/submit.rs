use std::future::{Future, IntoFuture};
use std::pin::Pin;

use laravel::db::{self, Raw, Values, values};
use serde::Serialize;
use serde_json::{Value, json};

use crate::integrations::organization::upserting;
use crate::models::leaderboard::Which;
use crate::models::owner::Owner;
use crate::models::period::{self, Written};
use crate::{Error, HasScores, Leaderboard, Record, Sort, WriteMode};

/// How many times a write is tried when the database refuses it for a deadlock, as MySQL may when
/// servers insert one owner's first record at once.
const ATTEMPTS: u32 = 5;

/// The most metadata a submission carries, as JSON.
const MOST_METADATA: usize = 4_096;

/// The unique key a record is upserted on.
const OWNER_KEY: [&str; 5] = [
    "organization_id",
    "board",
    "period",
    "owner_type",
    "owner_id",
];

/// A submission to write: give it a subscore and metadata, then `.await` it for the
/// [`Submitted`] record.
///
/// ```no_run
/// use laravel_leaderboard::prelude::*;
/// use serde_json::json;
///
/// # async fn example(user: impl HasScores) -> laravel::Result<()> {
/// let submitted = Leaderboard::of("speedrun")
///     .submit(&user, 93_512)
///     .subscore(3)
///     .metadata(json!({ "map": "dust" }))
///     .await?;
/// if submitted.changed {
///     println!("A new best: {}", submitted.record.score);
/// }
/// # Ok(()) }
/// ```
#[derive(Clone, Debug)]
#[must_use = "a submission writes nothing until it's awaited"]
pub struct PendingSubmit {
    board: Leaderboard,
    owner: Owner,
    score: i64,
    subscore: i64,
    metadata: Value,
}

/// What a submission gives back: the record as the board keeps it, and whether this submission
/// changed it.
///
/// ```no_run
/// use laravel_leaderboard::prelude::*;
///
/// # async fn example(user: impl HasScores) -> laravel::Result<()> {
/// let submitted = Leaderboard::of("weekly-kills").submit(&user, 120).await?;
/// println!("{} (new best: {})", submitted.record.score, submitted.changed);
/// # Ok(()) }
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Submitted {
    /// The record after the write.
    pub record: Record,
    /// Whether the write changed it: always on a board that keeps the latest or adds up, and
    /// on one that keeps the best when the submission was better than the record, or the first.
    pub changed: bool,
}

impl Leaderboard {
    /// Submit `score` for `owner` to the board's current period, which keeps it as the board's
    /// [`WriteMode`] says: the best, the latest, or added up. The write is one upsert, so servers
    /// that write one record at once never lose a write.
    ///
    /// ```no_run
    /// use laravel_leaderboard::prelude::*;
    ///
    /// # async fn example(user: impl HasScores) -> laravel::Result<()> {
    /// Leaderboard::of("weekly-kills").submit(&user, 120).await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// [`UnknownBoard`](Error::UnknownBoard) for a board no provider defined;
    /// [`ScoreOutOfRange`](Error::ScoreOutOfRange) outside the board's bounds, for the amount on a
    /// board that adds up; [`Invalid`](Error::Invalid) for a subscore outside the board's subscore
    /// bounds, metadata over 4 KB, a handle of a past period, `i64::MIN` on a board that
    /// decrements, or a total that would add up past `i64`. Nothing is written then.
    pub fn submit<M: HasScores>(&self, owner: &M, score: i64) -> PendingSubmit {
        PendingSubmit {
            board: self.clone(),
            owner: Owner::of(owner),
            score,
            subscore: 0,
            metadata: json!({}),
        }
    }
}

impl PendingSubmit {
    /// What breaks a tie of scores, in the board's sort: 0 unless it's set. A board that adds up
    /// adds it up too.
    ///
    /// ```no_run
    /// # async fn example(user: impl laravel_leaderboard::HasScores) -> laravel::Result<()> {
    /// laravel_leaderboard::Leaderboard::of("speedrun").submit(&user, 93_512).subscore(3).await?;
    /// # Ok(()) }
    /// ```
    pub const fn subscore(mut self, subscore: i64) -> Self {
        self.subscore = subscore;
        self
    }

    /// The application's own details, such as the map or the match: any JSON up to 4 KB. The
    /// record keeps the metadata of the submission that last changed it, `{}` without one.
    ///
    /// ```no_run
    /// # async fn example(user: impl laravel_leaderboard::HasScores) -> laravel::Result<()> {
    /// laravel_leaderboard::Leaderboard::of("weekly-kills")
    ///     .submit(&user, 120)
    ///     .metadata(serde_json::json!({ "match": 812 }))
    ///     .await?;
    /// # Ok(()) }
    /// ```
    pub fn metadata(mut self, metadata: Value) -> Self {
        self.metadata = metadata;
        self
    }

    async fn write(self) -> laravel::Result<Submitted> {
        if self.board.period != Which::Current {
            return Err(Error::invalid(
                "Scores can only be submitted to the current period.",
                format!(
                    "a handle of a past period got .submit(..): submit through Leaderboard::of({:?})",
                    self.board.name
                ),
            )
            .into());
        }
        let resolved = self.board.resolve().await?;
        let board = &resolved.defined.board;
        if board.min.is_some_and(|min| self.score < min)
            || board.max.is_some_and(|max| self.score > max)
        {
            return Err(Error::ScoreOutOfRange {
                score: self.score,
                min: board.min,
                max: board.max,
            }
            .into());
        }
        if board.subscore_min.is_some_and(|min| self.subscore < min)
            || board.subscore_max.is_some_and(|max| self.subscore > max)
        {
            return Err(Error::invalid(
                "That subscore isn't allowed on this leaderboard.",
                format!(
                    "the subscore {} is outside the board's subscore bounds ({}..={}): submit a subscore the board allows, or change its .subscore_min(..) and .subscore_max(..)",
                    self.subscore,
                    board.subscore_min.map_or(String::new(), |min| min.to_string()),
                    board.subscore_max.map_or(String::new(), |max| max.to_string())
                ),
            )
            .into());
        }
        let size = serde_json::to_string(&self.metadata).map_or(usize::MAX, |json| json.len());
        if size > MOST_METADATA {
            return Err(Error::invalid(
                "That's too much metadata.",
                format!(".metadata(..) is {size} bytes as JSON: give 4,096 at most"),
            )
            .into());
        }
        // A board that takes off stores the amount negated, so its upsert adds as an increment's.
        let (score, subscore) = match board.write_mode {
            WriteMode::Decrement => match (self.score.checked_neg(), self.subscore.checked_neg()) {
                (Some(score), Some(subscore)) => (score, subscore),
                _ => {
                    return Err(Error::invalid(
                        "That score is too large.",
                        "a decrement of i64::MIN can't be taken off: give a smaller amount, or bound the board with .min(..)",
                    )
                    .into());
                }
            },
            _ => (self.score, self.subscore),
        };

        let now = resolved.now;
        let span = resolved.defined.period_at(now);
        let (organization, name) = (resolved.organization, board.name.as_str());
        let row = values! {
            organization_id: organization,
            board: name,
            period: span.key.as_str(),
            owner_type: self.owner.kind,
            owner_id: self.owner.id,
            score: score,
            subscore: subscore,
            metadata: self.metadata,
            reached_at: now,
            created_at: now,
            updated_at: now,
        };
        let updates = updates(board.write_mode, board.sort);
        let adds_up = matches!(
            board.write_mode,
            WriteMode::Increment | WriteMode::Decrement
        );
        let written = laravel::resolve::<Written>().await?;
        let owner = &self.owner;
        let (record, committed) = db::transaction_with_attempts(
            ATTEMPTS,
            async |transaction: &mut db::Transaction<'_>| {
                if !written.has(organization, name, &span.key) {
                    period::write(organization, name, &span).await?;
                }
                upserting(db::table("leaderboard_records").upsert(
                    row.clone(),
                    OWNER_KEY,
                    updates.clone(),
                ))
                .await?;
                // Inside the upsert's transaction, which holds the row's lock until it commits,
                // so this is the record as this write left it.
                let record = Record::query()
                    .filter(
                        Record::organization_id.eq(organization)
                            & Record::board.eq(name)
                            & Record::period.eq(span.key.as_str())
                            & Record::owner_type.eq(owner.kind)
                            & Record::owner_id.eq(owner.id),
                    )
                    .first()
                    .await?
                    .ok_or_else(|| {
                        laravel::Error::msg("the record wasn't there after its upsert")
                    })?;
                // A total that adds up past i64 leaves the record as it was, its time too: refuse
                // it, and roll back.
                if adds_up && record.reached_at != now {
                    return Err(past_i64(name, &record, score, subscore).into());
                }
                // Committed when this call returns only if it's the outermost transaction.
                Ok((record, transaction.level() == 1))
            },
        )
        .await?;
        if committed {
            written.add(organization, name, &span.key);
        }
        let changed = match board.write_mode {
            // The record has this submission's time only if this submission set it.
            WriteMode::KeepBest => {
                record.reached_at == now && record.score == score && record.subscore == subscore
            }
            WriteMode::KeepLatest | WriteMode::Increment | WriteMode::Decrement => true,
        };
        Ok(Submitted { record, changed })
    }
}

impl IntoFuture for PendingSubmit {
    type Output = laravel::Result<Submitted>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(self.write())
    }
}

/// What the upsert sets on a record that's there: `excluded` is the submission, and the record's
/// own columns are qualified with the table, as PostgreSQL needs.
fn updates(mode: WriteMode, sort: Sort) -> Values {
    let latest = |column: &str| db::excluded(column);
    match mode {
        // MySQL applies the assignments left to right, each seeing those before it, where
        // PostgreSQL and SQLite read the row as it was: so each `CASE` reads only columns set
        // after it, and the score, which the others' `better` reads, is set last. The score's
        // own `CASE` needn't read the subscore: on a tie of scores either score is the same.
        // `updated_at` is one of them, as Eloquent's: a submission that isn't better changes
        // nothing.
        WriteMode::KeepBest => {
            let (better, higher) = match sort {
                Sort::Descending => (
                    "excluded.score > leaderboard_records.score OR (excluded.score = leaderboard_records.score AND excluded.subscore > leaderboard_records.subscore)",
                    "excluded.score > leaderboard_records.score",
                ),
                Sort::Ascending => (
                    "excluded.score < leaderboard_records.score OR (excluded.score = leaderboard_records.score AND excluded.subscore < leaderboard_records.subscore)",
                    "excluded.score < leaderboard_records.score",
                ),
            };
            Values::new()
                .set("metadata", keep_if(better, "metadata"))
                .set("reached_at", keep_if(better, "reached_at"))
                .set("updated_at", keep_if(better, "updated_at"))
                .set("subscore", keep_if(better, "subscore"))
                .set("score", keep_if(higher, "score"))
        }
        WriteMode::KeepLatest => Values::new()
            .set("metadata", latest("metadata"))
            .set("reached_at", latest("reached_at"))
            .set("subscore", latest("subscore"))
            .set("score", latest("score"))
            .set("updated_at", latest("updated_at")),
        // Each total adds the submission only when the sum fits in i64, and the time is the
        // submission's only when both do, so a total that would overflow, which PostgreSQL and
        // MySQL refuse and SQLite makes a float, leaves the record's time for `write` to see.
        // The time reads both totals, so it's set before them, for MySQL.
        WriteMode::Increment | WriteMode::Decrement => Values::new()
            .set("metadata", latest("metadata"))
            .set(
                "reached_at",
                keep_if(
                    &format!("{} AND {}", fits("score"), fits("subscore")),
                    "reached_at",
                ),
            )
            .set("subscore", added("subscore"))
            .set("score", added("score"))
            .set("updated_at", latest("updated_at")),
    }
}

/// `column` from the submission when `better`, a condition in SQL, holds, else the record's own.
fn keep_if(better: &str, column: &str) -> Raw {
    // The package's own SQL, never a player's.
    db::raw!(db::AssertSqlSafe(format!(
        "CASE WHEN {better} THEN excluded.{column} ELSE leaderboard_records.{column} END"
    )))
}

/// Whether the record's `column` plus the submission's fits in i64, in SQL that can't overflow
/// itself: each `CASE` branch subtracts only on the side away from the limit it compares with.
fn fits(column: &str) -> String {
    format!(
        "(CASE WHEN excluded.{column} > 0 THEN leaderboard_records.{column} <= {max} - excluded.{column} ELSE leaderboard_records.{column} >= -{max} - 1 - excluded.{column} END)",
        max = i64::MAX
    )
}

/// The record's `column` plus the submission's, or the record's own when the sum wouldn't fit.
fn added(column: &str) -> Raw {
    db::raw!(db::AssertSqlSafe(format!(
        "CASE WHEN {} THEN leaderboard_records.{column} + excluded.{column} ELSE leaderboard_records.{column} END",
        fits(column)
    )))
}

/// The refusal of a submission whose `score` or `subscore`, as stored (negated for a decrement),
/// takes `record`'s total past i64.
fn past_i64(board: &str, record: &Record, score: i64, subscore: i64) -> Error {
    let (field, total, amount, bounds) = match record.score.checked_add(score) {
        None => ("score", record.score, score, ".min(..) and .max(..)"),
        Some(_) => (
            "subscore",
            record.subscore,
            subscore,
            ".subscore_min(..) and .subscore_max(..)",
        ),
    };
    let limit = if amount > 0 { i64::MAX } else { i64::MIN };
    Error::invalid(
        format!("That would take the {field} past {limit}, which a leaderboard can't hold."),
        format!(
            "{board:?}: the record's {field} {total} plus {amount} passes {limit}: bound the board's submissions with {bounds}"
        ),
    )
}
