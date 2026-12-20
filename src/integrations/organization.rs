//! The `organization` feature: each laravel-organization `Organization` has boards of its own.
//! Without the feature, everything is organization `0`.

#[cfg(feature = "organization")]
use laravel::model::Changes;
use laravel::model::{Draft, Hooks};

use crate::{LeaderboardPeriod, Record};

/// The current organization's id, or `0` outside one.
#[cfg(feature = "organization")]
pub(crate) fn current_organization() -> i64 {
    laravel_organization::Organization::current().map_or(0, |organization| organization.id)
}

/// `0`: without the `organization` feature there's one set of boards.
#[cfg(not(feature = "organization"))]
pub(crate) const fn current_organization() -> i64 {
    0
}

/// What the routes need of their player, and [`Standing::to_json`](crate::Standing::to_json) of
/// the owners it names: with the `organization` feature, laravel-organization's
/// `HasOrganizations`, so only the current organization's members are taken or named.
#[cfg(feature = "organization")]
pub use laravel_organization::HasOrganizations as Member;

/// What the routes need of their player, and [`Standing::to_json`](crate::Standing::to_json) of
/// the owners it names: nothing without the `organization` feature, so every model is one.
#[cfg(not(feature = "organization"))]
pub trait Member {}

#[cfg(not(feature = "organization"))]
impl<M> Member for M {}

/// Whether `owner` is a member of the current organization, or there's none current.
#[cfg(feature = "organization")]
pub(crate) async fn in_current_organization<M: Member>(owner: &M) -> laravel::Result<bool> {
    match laravel_organization::Organization::current() {
        Some(organization) => owner.is_member_of(&organization).await,
        None => Ok(true),
    }
}

/// `true`: without the `organization` feature every owner is in the only set of boards.
#[cfg(not(feature = "organization"))]
pub(crate) async fn in_current_organization<M>(_: &M) -> laravel::Result<bool> {
    Ok(true)
}

/// Runs `write`, an upsert or `insert_or_ignore` that names its organization itself, past
/// laravel-organization's guard, which refuses every upsert as one that could change another
/// organization's rows. The unique keys start with `organization_id`, so these can't.
#[cfg(feature = "organization")]
pub(crate) async fn upserting<F: IntoFuture>(write: F) -> F::Output {
    laravel_organization::without_organization_scope(write).await
}

/// Runs `write`: without the `organization` feature there's no guard.
#[cfg(not(feature = "organization"))]
pub(crate) async fn upserting<F: IntoFuture>(write: F) -> F::Output {
    write.await
}

// With the feature, `#[belongs_to_organization]` makes the tables known to laravel-organization's
// guard, and its hooks, called last as it asks, check an app's own writes through the models.
macro_rules! hooks {
    ($($model:ty),*) => {$(
        /// A new one belongs to the current organization, unless the create names one. With the
        /// `organization` feature, a write to another organization's row is refused.
        impl Hooks for $model {
            async fn creating(draft: &mut Draft<Self>) -> laravel::Result<()> {
                if draft.get(Self::organization_id).is_none() {
                    draft.set(Self::organization_id, current_organization());
                }
                #[cfg(feature = "organization")]
                laravel_organization::hooks::creating(draft)?;
                Ok(())
            }

            #[cfg(feature = "organization")]
            async fn updating(&mut self, changes: &Changes<Self>) -> laravel::Result<()> {
                laravel_organization::hooks::updating(self, changes).await
            }

            #[cfg(feature = "organization")]
            async fn deleting(&self) -> laravel::Result<()> {
                laravel_organization::hooks::deleting(self).await
            }
        }
    )*};
}

hooks!(Record, LeaderboardPeriod);
