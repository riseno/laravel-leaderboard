//! Step 2: the top, a player's rank, the players around them, and the count, ranked by
//! [`ranking`](crate::models::ranking) on [`Leaderboard::resolve`]'s records.

use std::collections::HashMap;
use std::future::{Future, IntoFuture};
use std::pin::Pin;

use crate::{HasScores, Leaderboard, Standing};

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
    #[expect(dead_code, reason = "step 2 reads them")]
    board: Leaderboard,
    #[expect(dead_code, reason = "step 2 reads them")]
    per_page: u32,
    page: u32,
}

impl Leaderboard {
    /// The board's best `n`, 1 to 1,000, best first: the first page of `n`.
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
    pub fn top(&self, n: u32) -> PendingTop {
        PendingTop {
            board: self.clone(),
            per_page: n,
            page: 1,
        }
    }

    /// The `owner`'s standing in the period: its rank and record, or `None` without a record.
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
        let _ = owner;
        todo!("step 2")
    }

    /// Up to `n` records above the `owner`'s and `n` below, 0 to 100, with the owner's between,
    /// filled from the other side near the top or the bottom: empty without a record.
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
    /// [`UnknownBoard`](crate::Error::UnknownBoard) for a board no provider defined, and
    /// [`Invalid`](crate::Error::Invalid) for an `n` above 100.
    pub async fn around<M: HasScores>(&self, owner: &M, n: u32) -> laravel::Result<Vec<Standing>> {
        let _ = (owner, n);
        todo!("step 2")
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
        todo!("step 2")
    }
}

impl PendingTop {
    /// The page `page` of the top, from 1: ranks `(page - 1) × n + 1` to `page × n`.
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
        todo!("step 2")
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
    /// The `M`s that own `standings`, in one query, by `owner_id`: a standing of another kind of
    /// owner, or of a deleted model, has none.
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
        let _ = standings;
        todo!("step 2")
    }
}
