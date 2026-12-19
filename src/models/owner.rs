use laravel::model::Model;

use crate::integrations::organization::current_organization;

/// Whose record: the model's table and key, and the organization whose boards it's on, `0`
/// outside one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Owner {
    pub(crate) kind: &'static str,
    pub(crate) id: i64,
    pub(crate) organization: i64,
}

impl Owner {
    /// The owner of `model`'s records, in the current organization.
    pub(crate) fn of<M: HasScores>(model: &M) -> Self {
        Self {
            kind: M::META.table,
            id: M::META.key.get(model).to_i64(),
            organization: current_organization(),
        }
    }
}

/// The key of a model that holds scores: the `u64` that `laravel new` generates, or an `i64`. A
/// record keeps it as an `i64`.
///
/// ```
/// use laravel_leaderboard::OwnerKey;
///
/// assert_eq!(42_u64.to_i64(), 42);
/// ```
pub trait OwnerKey: Copy + Send + Sync + 'static + private::Sealed {
    /// The key as a record keeps it.
    fn to_i64(self) -> i64;
}

impl OwnerKey for i64 {
    fn to_i64(self) -> i64 {
        self
    }
}

// A bijection, so a key past `i64::MAX`, which no database's sequence reaches, still names one
// model.
impl OwnerKey for u64 {
    fn to_i64(self) -> i64 {
        self.cast_signed()
    }
}

mod private {
    pub trait Sealed {}
    impl Sealed for i64 {}
    impl Sealed for u64 {}
}

/// A model that holds scores, such as the application's user, a team or a clan, as
/// laravel-rewards' `HasPoints` is. Implement it with an empty `impl`:
///
/// ```no_run
/// use laravel::model::model;
/// use laravel_leaderboard::prelude::*;
///
/// #[model]
/// pub struct User {
///     pub id: u64,
///     pub name: String,
/// }
///
/// impl HasScores for User {
///     fn leaderboard_name(&self) -> Option<String> {
///         Some(self.name.clone())
///     }
/// }
///
/// # async fn example(user: User) -> laravel::Result<()> {
/// Leaderboard::of("weekly-kills").submit(&user, 120).await?;
/// # Ok(()) }
/// ```
///
/// Its record is the model's table and key, so one board can rank users and teams, each as its
/// own. With the `organization` feature, its records are the current organization's.
pub trait HasScores: Model<Key: OwnerKey> {
    /// The name the HTTP routes show beside its score, such as the user's name: `None`, the
    /// default, shows none. Don't give a name the player shouldn't see, such as an email.
    ///
    /// ```
    /// # struct User { name: String }
    /// # impl User {
    /// fn leaderboard_name(&self) -> Option<String> {
    ///     Some(self.name.clone())
    /// }
    /// # }
    /// ```
    fn leaderboard_name(&self) -> Option<String> {
        None
    }
}
