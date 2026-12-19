use std::sync::Arc;

use laravel::db;
use laravel::time::Timestamp;

use crate::integrations::organization::current_organization;
use crate::models::board::{Boards, Defined};
use crate::{Board, Error, HasScores, OwnerKey, Record};

/// The most owners [`only`](Leaderboard::only) narrows a board to.
const MOST_ONLY: usize = 1_000;

/// A board, to read and write: [`define`](Self::define) one for the provider, then
/// [`of`](Self::of) reads and writes it by name. A handle is a name and a period, with no I/O
/// until it's awaited, so the common case is one line:
///
/// ```no_run
/// use laravel_leaderboard::prelude::*;
///
/// # async fn example(user: impl HasScores) -> laravel::Result<()> {
/// Leaderboard::of("weekly-kills").submit(&user, 120).await?;
/// # Ok(()) }
/// ```
///
/// An unknown name fails when the handle is awaited, with
/// [`UnknownBoard`](crate::Error::UnknownBoard).
#[derive(Clone, Debug, PartialEq, Eq)]
#[must_use]
pub struct Leaderboard {
    pub(crate) name: String,
    pub(crate) period: Which,
    pub(crate) only: Option<Only>,
}

/// Which period a handle reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Which {
    /// The one the schedule is in now: the one submissions go to.
    Current,
    /// The one before it.
    Previous,
    /// The one with this key.
    Key(String),
}

/// The owners a handle is narrowed to: one kind of model, by key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Only {
    pub(crate) owner_type: &'static str,
    pub(crate) ids: Vec<i64>,
}

impl Leaderboard {
    /// Start a board's definition, for
    /// [`LeaderboardServiceProvider::board`](crate::LeaderboardServiceProvider::board):
    /// descending, keeping each owner's best, never reset and with no bounds, unless it says
    /// otherwise. `name` is 1 to 64 of `a-z`, `0-9`, `-`, `_` and `.`, which boot checks.
    ///
    /// ```
    /// use laravel_leaderboard::prelude::*;
    ///
    /// let provider = LeaderboardServiceProvider::new()
    ///     .board(Leaderboard::define("weekly-kills").resets("0 0 * * MON"));
    /// ```
    pub fn define(name: impl Into<String>) -> Board {
        Board::new(name.into())
    }

    /// The board named `name`, in its current period: the one submissions go to.
    ///
    /// ```no_run
    /// use laravel_leaderboard::prelude::*;
    ///
    /// # async fn example(user: impl HasScores) -> laravel::Result<()> {
    /// let board = Leaderboard::of("weekly-kills");
    /// board.submit(&user, 120).await?;
    /// # Ok(()) }
    /// ```
    pub fn of(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            period: Which::Current,
            only: None,
        }
    }

    /// The same board in the period before the current one, such as last week's; a board that
    /// never resets has none, so its reads are empty.
    ///
    /// ```no_run
    /// use laravel_leaderboard::prelude::*;
    ///
    /// # async fn example() -> laravel::Result<()> {
    /// let last_week = Leaderboard::of("weekly-kills").previous().top(10).await?;
    /// # Ok(()) }
    /// ```
    pub fn previous(&self) -> Self {
        Self {
            period: Which::Previous,
            ..self.clone()
        }
    }

    /// The same board in the period `key`, as a record's `period` and
    /// [`periods`](Self::periods) give it, such as `2026-12-07T00:00Z`. A key with no records is
    /// an empty board.
    ///
    /// ```no_run
    /// use laravel_leaderboard::prelude::*;
    ///
    /// # async fn example(user: impl HasScores) -> laravel::Result<()> {
    /// let then = Leaderboard::of("weekly-kills").period("2026-12-07T00:00Z").rank_of(&user).await?;
    /// # Ok(()) }
    /// ```
    pub fn period(&self, key: impl Into<String>) -> Self {
        Self {
            period: Which::Key(key.into()),
            ..self.clone()
        }
    }

    /// The same board narrowed to the `M`s with these keys, such as the app's friends list, up to
    /// 1,000: every read of the handle ranks among them. It doesn't change where a submission
    /// goes.
    ///
    /// ```no_run
    /// use laravel_leaderboard::prelude::*;
    ///
    /// # async fn example<User: HasScores<Key = u64>>(friends: Vec<u64>) -> laravel::Result<()> {
    /// let among_friends = Leaderboard::of("weekly-kills").only::<User>(friends).top(50).await?;
    /// # Ok(()) }
    /// ```
    pub fn only<M: HasScores>(&self, ids: impl IntoIterator<Item = M::Key>) -> Self {
        Self {
            only: Some(Only {
                owner_type: M::META.table,
                ids: ids.into_iter().map(OwnerKey::to_i64).collect(),
            }),
            ..self.clone()
        }
    }

    /// The board's definition, the period's key and the organization, for a read or a write:
    /// `UnknownBoard` for a name no board has.
    pub(crate) async fn resolve(&self) -> laravel::Result<Resolved> {
        let boards = laravel::resolve::<Boards>().await.map_err(|_| {
            Error::config(
                "LeaderboardServiceProvider",
                "isn't registered: add it with providers.add(LeaderboardServiceProvider::new().board(Leaderboard::define(..)))",
            )
        })?;
        let defined = boards.get(&self.name)?;
        if let Some(only) = &self.only
            && only.ids.len() > MOST_ONLY
        {
            return Err(Error::invalid(
                "That's too many players to compare at once.",
                format!(
                    ".only(..) has {} ids: give 1,000 at most, such as a page of the friends list",
                    only.ids.len()
                ),
            )
            .into());
        }
        // To the microsecond, as the databases keep it, so a record read back compares equal.
        let now = laravel::now().timestamp();
        let now = Timestamp::from_microsecond(now.as_microsecond()).unwrap_or(now);
        let period = match &self.period {
            Which::Current => defined.period_at(now).key,
            // No record has the empty key, so a board that never resets reads empty.
            Which::Previous => defined
                .period_before(now)
                .map_or_else(String::new, |span| span.key),
            Which::Key(key) => key.clone(),
        };
        Ok(Resolved {
            defined,
            now,
            period,
            organization: current_organization(),
            only: self.only.clone(),
        })
    }
}

/// A handle resolved: what a read or a write runs on.
#[derive(Debug)]
pub(crate) struct Resolved {
    pub(crate) defined: Arc<Defined>,
    /// The app's clock when it was resolved, to the microsecond: the time `period` holds for the
    /// current period.
    pub(crate) now: Timestamp,
    /// The period's key.
    #[cfg_attr(not(test), expect(dead_code, reason = "steps 2 and 3 read it"))]
    pub(crate) period: String,
    pub(crate) organization: i64,
    #[cfg_attr(not(test), expect(dead_code, reason = "step 2 reads it"))]
    pub(crate) only: Option<Only>,
}

impl Resolved {
    /// The board's records in the period, in the organization, narrowed by `only`: a query with
    /// no order, for [`ranking`](crate::models::ranking) to order.
    #[cfg_attr(not(test), expect(dead_code, reason = "steps 2 and 3 read with it"))]
    pub(crate) fn records(&self) -> db::Builder<Record> {
        let records = Record::query().filter(
            Record::organization_id.eq(self.organization)
                & Record::board.eq(self.defined.board.name.as_str())
                & Record::period.eq(self.period.as_str()),
        );
        match &self.only {
            Some(only) => records.filter(
                Record::owner_type.eq(only.owner_type) & Record::owner_id.is_in(only.ids.clone()),
            ),
            None => records,
        }
    }
}
