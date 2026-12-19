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
