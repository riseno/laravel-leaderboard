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

/// Whether each organization has a database of its own, laravel-organization's
/// `DatabasePerOrganization`: its provider sets it from its isolation.
#[cfg(feature = "organization")]
pub(crate) fn own_databases() -> bool {
    laravel::config()
        .get::<laravel_organization::OrganizationConfig>()
        .is_some_and(|config| config.own_databases)
}

/// `false`: without the `organization` feature there's one database.
#[cfg(not(feature = "organization"))]
pub(crate) const fn own_databases() -> bool {
    false
}

/// Runs `work` on the central database, where the owners' tables are whatever
/// laravel-organization's isolation: `work` builds its queries there, as a query takes its
/// connection when it's built.
#[cfg(feature = "organization")]
pub(crate) async fn central<F: IntoFuture>(work: impl FnOnce() -> F) -> F::Output {
    laravel_organization::central(work).await
}

/// Runs `work`: without the `organization` feature there's one database.
#[cfg(not(feature = "organization"))]
pub(crate) async fn central<F: IntoFuture>(work: impl FnOnce() -> F) -> F::Output {
    work().await
}

/// Runs `work` as the organization `id`, through laravel-organization's `Organization::execute`,
/// so `resolve`, the listeners and with a database for each organization the queries see it:
/// `None` when the organization is gone. `0` is no organization.
#[cfg(feature = "organization")]
pub(crate) async fn as_organization<T>(
    id: i64,
    work: impl Future<Output = laravel::Result<T>> + Send,
) -> laravel::Result<Option<T>> {
    use laravel_organization::Organization;

    if id == 0 {
        return work.await.map(Some);
    }
    match central(|| Organization::find(id)).await? {
        Some(organization) => organization.execute(|| work).await.map(Some),
        None => Ok(None),
    }
}

/// Runs `work`: without the `organization` feature, everything is organization `0`'s.
#[cfg(not(feature = "organization"))]
pub(crate) async fn as_organization<T>(
    _: i64,
    work: impl Future<Output = laravel::Result<T>> + Send,
) -> laravel::Result<Option<T>> {
    work.await.map(Some)
}

/// The package's tables, for each organization's database with laravel-organization's
/// `DatabasePerOrganization`, beside your own organizations' migrations:
///
/// ```no_run
/// # use laravel::model::model;
/// # #[model] #[derive(laravel::auth::Authenticatable)] pub struct User { pub id: i64, pub email: String, #[serde(skip)] pub password: laravel::hash::PasswordHash, #[serde(skip)] pub remember_token: Option<laravel::auth::RememberToken> }
/// # impl laravel_organization::HasOrganizations for User {}
/// use laravel_organization::{DatabasePerOrganization, OrganizationServiceProvider};
///
/// let provider = OrganizationServiceProvider::<User>::new()
///     .isolation(DatabasePerOrganization::new().migrations(laravel_leaderboard::migrations()));
/// ```
///
/// The provider migrates the central database with them too, where they hold the list of every
/// organization's periods, which `leaderboard:end-periods` and `leaderboard:prune` go through.
#[cfg(feature = "organization")]
#[must_use]
pub fn migrations() -> laravel::db::Migrations {
    crate::service_provider::migrations()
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
