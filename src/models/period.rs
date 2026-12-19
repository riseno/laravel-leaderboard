use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use laravel::db::{self, values};
use laravel::model::model;
use laravel::time::Timestamp;
use serde::Deserialize;

use crate::integrations::organization::upserting;
use crate::models::board::Span;

/// One period of one board: its key, its start and end by the board's schedule, and when its
/// [`PeriodEnded`](crate::PeriodEnded) went out. The period's first submission writes it, so a
/// board's periods are the ones that have a record.
///
/// ```no_run
/// use laravel_leaderboard::prelude::*;
///
/// # async fn example() -> laravel::Result<()> {
/// for period in Leaderboard::of("weekly-kills").periods().limit(10).get().await? {
///     println!("{}: {:?} to {:?}", period.period, period.starts_at, period.ends_at);
/// }
/// # Ok(()) }
/// ```
#[cfg_attr(
    feature = "organization",
    laravel_organization::belongs_to_organization
)]
#[model(table = "leaderboard_periods", hooks)]
#[derive(Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct LeaderboardPeriod {
    pub id: i64,
    /// The organization it belongs to, `0` without the `organization` feature.
    #[default]
    pub organization_id: i64,
    /// The board's name.
    pub board: String,
    /// Its key, as a record's `period` holds it: `2026-12-14T00:00Z`, or `all`.
    pub period: String,
    /// When it started; `None` for a board that never resets.
    pub starts_at: Option<Timestamp>,
    /// When it ends; `None` for a board that never resets.
    pub ends_at: Option<Timestamp>,
    /// When its `PeriodEnded` went out; `None` until then.
    pub announced_at: Option<Timestamp>,
    /// How many times `PeriodEnded` was tried.
    #[default]
    pub attempts: i32,
    /// Until when a server holds it to send `PeriodEnded`.
    pub locked_until: Option<Timestamp>,
    /// The last listener's error, when `PeriodEnded` failed.
    pub last_error: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// Write the row of `span`, the period of `board` a submission goes to: `insert_or_ignore`, so
/// servers that write it at once make one.
pub(crate) async fn write(organization: i64, board: &str, span: &Span) -> laravel::Result<()> {
    let now = laravel::now().timestamp();
    upserting(db::table("leaderboard_periods").insert_or_ignore(values! {
        organization_id: organization,
        board: board,
        period: span.key.as_str(),
        starts_at: span.starts_at,
        ends_at: span.ends_at,
        attempts: 0,
        created_at: now,
        updated_at: now,
    }))
    .await
    .map(drop)
}

/// The periods whose row this server has written and committed, so a submission writes it once
/// per server, not every time: a container instance, one per application.
#[derive(Clone, Debug, Default)]
pub(crate) struct Written(Arc<Mutex<HashSet<(i64, String, String)>>>);

impl Written {
    /// Whether this server has written the row of `board`'s period `key`.
    pub(crate) fn has(&self, organization: i64, board: &str, key: &str) -> bool {
        let written = self.0.lock().expect("never poisoned");
        written.contains(&(organization, board.to_owned(), key.to_owned()))
    }

    /// Remember that the row of `board`'s period `key` is written and committed.
    pub(crate) fn add(&self, organization: i64, board: &str, key: &str) {
        let mut written = self.0.lock().expect("never poisoned");
        // ponytail: one entry per organization, board and period, forgotten all at once past
        // 10,000; an LRU if a server ever writes more periods than that at once.
        if written.len() >= 10_000 {
            written.clear();
        }
        written.insert((organization, board.to_owned(), key.to_owned()));
    }
}
