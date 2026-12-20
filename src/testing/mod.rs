//! Helpers for an app's tests: the assertions and `end_periods` (in `periods.rs`). They read the
//! test's database, so they work with `laravel::event::fake()`.

mod periods;

use std::future::{Future, IntoFuture};
use std::panic::Location;
use std::pin::Pin;

pub use periods::end_periods;

use crate::models::leaderboard::Resolved;
use crate::models::owner::Owner;
use crate::models::ranking;
use crate::models::reads::record_of;
use crate::{HasScores, Leaderboard, Record};

/// An assertion: `.await` it to check it in the current organization, or with the
/// `organization` feature [`in_organization`](Self::in_organization) to check it as another.
///
/// ```no_run
/// # async fn example(user: impl laravel_leaderboard::HasScores) {
/// laravel_leaderboard::testing::assert_score(&user, "weekly-kills", 120).await;
/// # }
/// ```
#[must_use = "an assertion checks nothing until it's awaited"]
pub struct PendingAssertion<'a> {
    check: Pin<Box<dyn Future<Output = ()> + Send + 'a>>,
    #[cfg(feature = "organization")]
    organization: Option<laravel_organization::Organization>,
}

impl<'a> PendingAssertion<'a> {
    fn new(check: impl Future<Output = ()> + Send + 'a) -> Self {
        Self {
            check: Box::pin(check),
            #[cfg(feature = "organization")]
            organization: None,
        }
    }

    /// Check it as `organization`, as `organization.execute(..)` runs code, from a test with no
    /// organization current: its records, and with a database for each organization its
    /// database.
    ///
    /// ```no_run
    /// # async fn example(user: impl laravel_leaderboard::HasScores, acme: laravel_organization::Organization) {
    /// laravel_leaderboard::testing::assert_score(&user, "weekly-kills", 120)
    ///     .in_organization(&acme)
    ///     .await;
    /// # }
    /// ```
    #[cfg(feature = "organization")]
    pub fn in_organization(mut self, organization: &laravel_organization::Organization) -> Self {
        self.organization = Some(organization.clone());
        self
    }
}

impl<'a> IntoFuture for PendingAssertion<'a> {
    type Output = ();
    type IntoFuture = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

    fn into_future(self) -> Self::IntoFuture {
        #[cfg(feature = "organization")]
        if let Some(organization) = self.organization {
            let check = self.check;
            return Box::pin(async move {
                let checked = organization
                    .execute(|| async {
                        check.await;
                        Ok(())
                    })
                    .await;
                if let Err(error) = checked {
                    panic!(
                        "the assertion couldn't run as {:?}: {error}",
                        organization.slug
                    );
                }
            });
        }
        self.check
    }
}

/// Panics unless `owner`'s record on `board`, in its current period and the current
/// organization, has the score `score`, saying where the test asked and what it found: no
/// record, or another score.
///
/// ```no_run
/// # async fn example(user: impl laravel_leaderboard::HasScores) {
/// laravel_leaderboard::testing::assert_score(&user, "weekly-kills", 120).await;
/// # }
/// ```
#[track_caller]
pub fn assert_score<'a, M: HasScores>(
    owner: &'a M,
    board: &'a str,
    score: i64,
) -> PendingAssertion<'a> {
    let asked = Location::caller();
    PendingAssertion::new(async move {
        let (_, record, who) = record(owner, board, asked).await;
        match record {
            None => panic!("{who} has no record, so no score of {score}"),
            Some(record) => assert!(
                record.score == score,
                "{who} has the score {}, not {score}",
                record.score
            ),
        }
    })
}

/// Panics unless `owner` ranks `rank` on `board`, in its current period and the current
/// organization, saying where the test asked and what it found: no record, or another rank.
///
/// ```no_run
/// # async fn example(user: impl laravel_leaderboard::HasScores) {
/// laravel_leaderboard::testing::assert_rank(&user, "weekly-kills", 1).await;
/// # }
/// ```
#[track_caller]
pub fn assert_rank<'a, M: HasScores>(
    owner: &'a M,
    board: &'a str,
    rank: u64,
) -> PendingAssertion<'a> {
    let asked = Location::caller();
    PendingAssertion::new(async move {
        let (resolved, record, who) = record(owner, board, asked).await;
        let Some(record) = record else {
            panic!("{who} has no record, so no rank of {rank}");
        };
        let ranks = ranking::rank(&resolved, &record)
            .await
            .unwrap_or_else(|error| panic!("{who}'s rank couldn't be read: {error}"));
        assert!(
            ranks == rank,
            "{who} ranks {ranks} with {}, not {rank}",
            record.score
        );
    })
}

/// Panics if `owner` has a record on `board`, in its current period and the current
/// organization, saying where the test asked and its score.
///
/// ```no_run
/// # async fn example(user: impl laravel_leaderboard::HasScores) {
/// laravel_leaderboard::testing::assert_not_ranked(&user, "weekly-kills").await;
/// # }
/// ```
#[track_caller]
pub fn assert_not_ranked<'a, M: HasScores>(owner: &'a M, board: &'a str) -> PendingAssertion<'a> {
    let asked = Location::caller();
    PendingAssertion::new(async move {
        let (_, record, who) = record(owner, board, asked).await;
        if let Some(record) = record {
            panic!("{who} has a record, with the score {}", record.score);
        }
    })
}

/// `board` resolved to its current period, `owner`'s record there, and who it is for a panic's
/// message, after where the test `asked`, such as `tests/players.rs:12:5: users 7 on
/// "weekly-kills" in 2026-12-14T00:00Z`.
async fn record<M: HasScores>(
    owner: &M,
    board: &str,
    asked: &Location<'_>,
) -> (Resolved, Option<Record>, String) {
    let resolved = Leaderboard::of(board)
        .resolve()
        .await
        .unwrap_or_else(|error| panic!("{asked}: {error}"));
    let owner = Owner::of(owner);
    let period = match resolved.defined.schedule {
        Some(_) => resolved.period.clone(),
        None => "its only period".to_owned(),
    };
    let who = format!(
        "{asked}: {} {} on {board:?} in {period}",
        owner.kind, owner.id
    );
    let record = record_of(&resolved, &owner)
        .await
        .unwrap_or_else(|error| panic!("{who}'s record couldn't be read: {error}"));
    (resolved, record, who)
}
