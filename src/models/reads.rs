//! The top, a player's rank, the players around them, and the count, ranked by
//! [`ranking`](crate::models::ranking) on [`Leaderboard::resolve`]'s records.

use std::collections::HashMap;
use std::future::{Future, IntoFuture};
use std::pin::Pin;

use laravel::db::{self, col};
use serde_json::{Value, json};

use crate::integrations::organization::{Member, central, in_current_organization};
use crate::models::leaderboard::Resolved;
use crate::models::owner::Owner;
use crate::models::ranking::{self, ordered};
use crate::{Error, HasScores, Leaderboard, OwnerKey, Record, Standing};

/// The most records a page of the top holds.
const MOST_TOP: u32 = 1_000;

/// The most records `around` reads on each side of the owner's.
const MOST_AROUND: u32 = 100;

/// How many places past `around`'s count it reads on each side, for other servers' writes that
/// move the owner after the count.
const SLACK: usize = 10;

/// How many times `around` reads when the owner has moved out of what it read.
const ATTEMPTS: u32 = 5;

/// A page of a board's top to read: `.await` it for the [`Standing`]s, best first.
///
/// ```no_run
/// use laravel_leaderboard::prelude::*;
///
/// # async fn example() -> laravel::Result<()> {
/// let second_page = Leaderboard::of("weekly-kills").top(10).page(2).await?;
/// # Ok(()) }
/// ```
#[derive(Clone, Debug)]
#[must_use = "a read reads nothing until it's awaited"]
pub struct PendingTop {
    board: Leaderboard,
    per_page: u32,
    page: u32,
}

impl Leaderboard {
    /// The board's best `n`, 1 to 1,000, best first: the first page of `n`, and
    /// [`page`](PendingTop::page) for the ones after.
    ///
    /// ```no_run
    /// use laravel_leaderboard::prelude::*;
    ///
    /// # async fn example() -> laravel::Result<()> {
    /// for standing in Leaderboard::of("weekly-kills").top(10).await? {
    ///     println!("#{} {} with {}", standing.rank, standing.record.owner_id, standing.record.score);
    /// }
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// Awaited: [`UnknownBoard`](crate::Error::UnknownBoard) for a board no provider defined, and
    /// [`Invalid`](crate::Error::Invalid) for an `n` of 0 or above 1,000, or a page of 0.
    pub fn top(&self, n: u32) -> PendingTop {
        PendingTop {
            board: self.clone(),
            per_page: n,
            page: 1,
        }
    }

    /// The `owner`'s standing in the period: its rank and record, or `None` without a record, or
    /// when the board is narrowed with [`only`](Self::only) to owners the `owner` isn't one of.
    ///
    /// ```no_run
    /// use laravel_leaderboard::prelude::*;
    ///
    /// # async fn example(user: impl HasScores) -> laravel::Result<()> {
    /// let rank = Leaderboard::of("weekly-kills").rank_of(&user).await?.map(|standing| standing.rank);
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// [`UnknownBoard`](crate::Error::UnknownBoard) for a board no provider defined.
    pub async fn rank_of<M: HasScores>(&self, owner: &M) -> laravel::Result<Option<Standing>> {
        let owner = Owner::of(owner);
        let resolved = self.resolve().await?;
        let Some(record) = record_of(&resolved, &owner).await? else {
            return Ok(None);
        };
        let rank = ranking::rank(&resolved, &record).await?;
        Ok(Some(Standing::new(rank, record)))
    }

    /// Up to `n` records above the `owner`'s and `n` below, 0 to 100, with the owner's between,
    /// filled from the other side near the top or the bottom: empty without a record. The window
    /// is one statement's read, so it holds the owner, ranked as they stood at one moment, while
    /// other servers write.
    ///
    /// ```no_run
    /// use laravel_leaderboard::prelude::*;
    ///
    /// # async fn example(user: impl HasScores) -> laravel::Result<()> {
    /// let neighbours = Leaderboard::of("weekly-kills").around(&user, 5).await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// [`UnknownBoard`](crate::Error::UnknownBoard) for a board no provider defined,
    /// [`Invalid`](crate::Error::Invalid) for an `n` above 100, and an error to read it again when
    /// other servers' writes moved the owner past what it read 5 times running.
    pub async fn around<M: HasScores>(&self, owner: &M, n: u32) -> laravel::Result<Vec<Standing>> {
        if n > MOST_AROUND {
            return Err(Error::invalid(
                "That's too many players to show at once.",
                format!(".around(&owner, {n}) asks for {n} on each side: give 0 to 100"),
            )
            .into());
        }
        let owner = Owner::of(owner);
        let resolved = self.resolve().await?;
        let (n, width) = (n as usize, 2 * n as usize + 1);
        // 2n each side of the owner's rank fills either side at the ends, and `SLACK` more each
        // way keeps the owner in what's read when other servers' writes move it after the count.
        let reach = (2 * n + SLACK) as u64;
        for _ in 0..ATTEMPTS {
            let Some(record) = record_of(&resolved, &owner).await? else {
                return Ok(Vec::new());
            };
            let rank = ranking::rank(&resolved, &record).await?;
            let from = rank.saturating_sub(reach).max(1);
            let read = ordered(resolved.records(), resolved.defined.board.sort)
                .offset(from - 1)
                .limit(2 * reach + 1)
                .get()
                .await?;
            // One statement's read is one moment's order: the owner's place in it is its rank
            // then, whatever it was when it was counted.
            if let Some(at) = read.iter().position(|found| found.id == record.id) {
                let start = at.saturating_sub(n).min(read.len().saturating_sub(width));
                let window = read.into_iter().skip(start).take(width).collect();
                return Ok(ranked(from + start as u64, window));
            }
        }
        Err(laravel::Error::msg(format!(
            "other servers' writes moved the owner past what .around(..) read on {:?}, {ATTEMPTS} times running: read it again",
            resolved.defined.board.name
        )))
    }

    /// How many records the period has, among the [`only`](Self::only) owners if it's narrowed.
    ///
    /// ```no_run
    /// use laravel_leaderboard::prelude::*;
    ///
    /// # async fn example() -> laravel::Result<()> {
    /// let players = Leaderboard::of("weekly-kills").count().await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// [`UnknownBoard`](crate::Error::UnknownBoard) for a board no provider defined.
    pub async fn count(&self) -> laravel::Result<u64> {
        self.resolve().await?.records().count().await
    }
}

impl PendingTop {
    /// The page `page` of the top, from 1: ranks `(page - 1) × n + 1` to `page × n`. A page past
    /// the last record is empty.
    ///
    /// ```no_run
    /// # async fn example() -> laravel::Result<()> {
    /// let ranks_11_to_20 = laravel_leaderboard::Leaderboard::of("weekly-kills").top(10).page(2).await?;
    /// # Ok(()) }
    /// ```
    pub const fn page(mut self, page: u32) -> Self {
        self.page = page;
        self
    }

    async fn read(self) -> laravel::Result<Vec<Standing>> {
        let Self {
            board,
            per_page,
            page,
        } = self;
        if !(1..=MOST_TOP).contains(&per_page) {
            return Err(Error::invalid(
                "That's not a number of players we can show.",
                format!(".top({per_page}): give 1 to 1,000, and .page(..) for the ones after"),
            )
            .into());
        }
        if page == 0 {
            return Err(Error::invalid(
                "Pages start at 1.",
                ".page(0): pages count from 1, the best n",
            )
            .into());
        }
        let resolved = board.resolve().await?;
        let skipped = u64::from(page - 1) * u64::from(per_page);
        let records = ordered(resolved.records(), resolved.defined.board.sort)
            .offset(skipped)
            .limit(per_page.into())
            .get()
            .await?;
        Ok(ranked(skipped + 1, records))
    }
}

impl IntoFuture for PendingTop {
    type Output = laravel::Result<Vec<Standing>>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(self.read())
    }
}

impl Standing {
    /// The `M`s that own `standings`, in one query, by `owner_id`, from the central database
    /// with laravel-organization's `DatabasePerOrganization`: a standing of another kind of
    /// owner, or of a deleted model, has none. On a board of several kinds of owner, check the
    /// standing's `owner_type` too, as another kind's `owner_id` can be the same number.
    ///
    /// ```no_run
    /// use laravel_leaderboard::prelude::*;
    ///
    /// # async fn example<User: HasScores>() -> laravel::Result<()> {
    /// let top = Leaderboard::of("weekly-kills").top(10).await?;
    /// let users = Standing::owners::<User>(&top).await?;
    /// for standing in &top {
    ///     let name = users.get(&standing.record.owner_id).and_then(HasScores::leaderboard_name);
    /// }
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// When the database can't be read.
    pub async fn owners<M: HasScores>(standings: &[Self]) -> laravel::Result<HashMap<i64, M>> {
        let ids: Vec<i64> = standings
            .iter()
            .filter(|standing| standing.record.owner_type == M::META.table)
            .map(|standing| standing.record.owner_id)
            .collect();
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        // ponytail: the central database's table, as `owner::find` reads it.
        let owners: Vec<M> = central(|| {
            db::table(M::META.table)
                .filter(col(M::META.key.name()).is_in(ids))
                .get()
        })
        .await?;
        Ok(owners
            .into_iter()
            .map(|owner| (M::META.key.get(&owner).to_i64(), owner))
            .collect())
    }

    /// `standings` as the routes show them, a JSON array of `{rank, owner_id, name, score,
    /// subscore, metadata, reached_at}`: `name` is the `M`'s
    /// [`leaderboard_name`](HasScores::leaderboard_name), read as [`owners`](Self::owners) reads
    /// them, and `null` for another kind of owner, a deleted one, or with the `organization`
    /// feature one that isn't a member of the current organization (`M` is laravel-organization's
    /// `HasOrganizations` then). For a route of the app's own, such as a friends-only board:
    ///
    /// ```no_run
    /// # use laravel::model::model;
    /// use laravel::http::Json;
    /// use laravel_leaderboard::prelude::*;
    /// use serde_json::{Value, json};
    ///
    /// # #[model] pub struct User { pub id: u64, pub name: String }
    /// # impl HasScores for User {}
    /// # #[cfg(feature = "organization")] impl laravel_organization::HasOrganizations for User {}
    /// async fn friends(user: User, friends: Vec<u64>) -> laravel::Result<Json<Value>> {
    ///     let top = Leaderboard::of("weekly-kills").only::<User>(friends).top(50).await?;
    ///     Ok(Json(json!({ "data": Standing::to_json::<User>(&top).await? })))
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// When the database can't be read.
    pub async fn to_json<M: HasScores + Member>(standings: &[Self]) -> laravel::Result<Value> {
        let mut names = HashMap::new();
        for (id, owner) in Self::owners::<M>(standings).await? {
            // ponytail: a membership read per owner with organizations; one for the page if
            // laravel-organization gets a read of several members.
            if let Some(name) = owner.leaderboard_name()
                && in_current_organization(&owner).await?
            {
                names.insert(id, name);
            }
        }
        Ok(standings
            .iter()
            .map(|Self { rank, record }| {
                let named = record.owner_type == M::META.table;
                json!({
                    "rank": rank,
                    "owner_id": record.owner_id,
                    "name": named.then(|| names.get(&record.owner_id)).flatten(),
                    "score": record.score,
                    "subscore": record.subscore,
                    "metadata": record.metadata,
                    "reached_at": record.reached_at,
                })
            })
            .collect())
    }
}

/// The `owner`'s record among `resolved`'s, if it has one there.
pub(crate) async fn record_of(
    resolved: &Resolved,
    owner: &Owner,
) -> laravel::Result<Option<Record>> {
    resolved
        .records()
        .filter(Record::owner_type.eq(owner.kind) & Record::owner_id.eq(owner.id))
        .first()
        .await
}

/// `records`, best first, as standings from the rank `first`.
fn ranked(first: u64, records: Vec<Record>) -> Vec<Standing> {
    (first..)
        .zip(records)
        .map(|(rank, record)| Standing::new(rank, record))
        .collect()
}
