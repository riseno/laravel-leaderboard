use std::fmt;
use std::sync::Arc;

use laravel::auth::{Authenticatable, RequestGuard};
use laravel::config::{Config, Env, Section};
use laravel::container::{Container, Registrar};
use laravel::foundation::ServiceProvider;
use laravel::http::{IntoMiddleware, IntoResponse, Json, MiddlewareGroup};
use laravel::time::ExactDuration;

use crate::integrations::organization::Member;
use crate::models::board::Boards;
use crate::models::period::Written;
use crate::{Board, Error, HasScores};

laravel::db::migrations!(pub(crate) fn migrations = "database/migrations");

/// What `routes::<M>()` or `tokens::<G>()` registers once the player's model is known, behind the
/// [`middleware`](LeaderboardServiceProvider::middleware) given.
type Routes = Arc<dyn Fn(&mut Registrar, &MiddlewareGroup) + Send + Sync>;

/// Registers leaderboards: the `leaderboard_*` migrations, the boards, `leaderboard:end-periods`
/// every minute and `leaderboard:prune` daily, each on one server, and the HTTP routes if it has
/// [`routes`](Self::routes); and renders the package's refusals as JSON for a request that expects
/// it. Booting fails, with an error that names what to fix, for a board that can't work and a
/// setting out of range.
///
/// ```no_run
/// use laravel::Application;
/// use laravel_leaderboard::prelude::*;
///
/// let app = Application::configure().with_providers(|providers| {
///     providers.add(
///         LeaderboardServiceProvider::new()
///             .board(Leaderboard::define("weekly-kills").resets("0 0 * * MON"))
///             .board(Leaderboard::define("xp").increment()),
///     );
/// });
/// # let _ = app;
/// ```
#[derive(Clone, Default)]
pub struct LeaderboardServiceProvider {
    boards: Vec<Board>,
    routes: Option<Routes>,
    tokens: Option<Routes>,
    middleware: MiddlewareGroup,
}

impl LeaderboardServiceProvider {
    /// The provider, with no boards yet.
    ///
    /// ```
    /// let provider = laravel_leaderboard::LeaderboardServiceProvider::new();
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Add `board`, which [`Leaderboard::of`](crate::Leaderboard::of) reads and writes by its
    /// name. Boot refuses two boards of one name.
    ///
    /// ```
    /// use laravel_leaderboard::prelude::*;
    ///
    /// let provider = LeaderboardServiceProvider::new()
    ///     .board(Leaderboard::define("speedrun").ascending().min(1_000).authoritative());
    /// ```
    #[must_use]
    pub fn board(mut self, board: Board) -> Self {
        self.boards.push(board);
        self
    }

    /// Register the HTTP routes under `LEADERBOARD_PATH`, for the owner model `M`, the app's
    /// user, whose signed-in user is the player through the app's own guard: every board's top,
    /// the player's standing, the players around them and the player's score, and the game
    /// servers' score route, which takes a key of `LEADERBOARD_SERVER_KEYS`. With the
    /// `organization` feature, `M` is also laravel-organization's `HasOrganizations`: the
    /// servers' route takes only a member of the current organization as the player, and the
    /// reads name only its members.
    ///
    /// ```no_run
    /// # use laravel::auth::{Authenticatable, RememberToken};
    /// # use laravel::hash::PasswordHash;
    /// # use laravel::model::model;
    /// use laravel_leaderboard::prelude::*;
    ///
    /// # #[model]
    /// # #[derive(Authenticatable)]
    /// # pub struct User {
    /// #     pub id: u64,
    /// #     pub email: String,
    /// #     #[serde(skip)]
    /// #     pub password: PasswordHash,
    /// #     #[serde(skip)]
    /// #     pub remember_token: Option<RememberToken>,
    /// # }
    /// # #[cfg(feature = "organization")]
    /// # impl laravel_organization::HasOrganizations for User {}
    /// impl HasScores for User {}
    ///
    /// let provider = LeaderboardServiceProvider::new()
    ///     .board(Leaderboard::define("weekly-kills"))
    ///     .routes::<User>();
    /// ```
    #[must_use]
    pub fn routes<M: HasScores + Authenticatable + Member>(mut self) -> Self {
        self.routes = Some(Arc::new(crate::http::register::<M>));
        self
    }

    /// Register the top and the player's routes again for game clients that sign in with a
    /// bearer token, in the `api` group, as Laravel's API routes are: under its `/api` prefix
    /// (`/api/leaderboards/{board}/me`), with no session, no cookie and no CSRF token, each
    /// behind `Authenticate::via::<G>()`, your guard `G`, whose user is the player. Refusals are
    /// always JSON there. Register `G` as a service, and keep [`routes`](Self::routes) for
    /// browsers and game servers.
    ///
    /// ```no_run
    /// # use laravel::auth::{Authenticatable, RememberToken};
    /// # use laravel::hash::PasswordHash;
    /// # use laravel::model::model;
    /// # #[model]
    /// # #[derive(Authenticatable)]
    /// # pub struct User { pub id: u64, pub email: String, #[serde(skip)] pub password: PasswordHash, #[serde(skip)] pub remember_token: Option<RememberToken> }
    /// # #[cfg(feature = "organization")]
    /// # impl laravel_organization::HasOrganizations for User {}
    /// # impl laravel_leaderboard::HasScores for User {}
    /// use laravel::Application;
    /// use laravel::auth::RequestGuard;
    /// use laravel::http::Request;
    /// use laravel_leaderboard::prelude::*;
    ///
    /// /// The player whose token this is, as your app issued and stores it.
    /// pub struct GameTokens;
    ///
    /// impl RequestGuard for GameTokens {
    ///     type User = User;
    ///
    ///     async fn user(&self, request: &mut Request) -> laravel::Result<Option<User>> {
    ///         # let _ = request;
    ///         // look up a hash of request.bearer_token()
    ///         # Ok(None)
    ///     }
    /// }
    ///
    /// Application::configure()
    ///     .with_services(|app| {
    ///         app.instance(GameTokens);
    ///     })
    ///     .with_providers(|providers| {
    ///         providers.add(
    ///             LeaderboardServiceProvider::new()
    ///                 .board(Leaderboard::define("weekly-kills"))
    ///                 .routes::<User>()
    ///                 .tokens::<GameTokens>(),
    ///         );
    ///     });
    /// ```
    #[must_use]
    pub fn tokens<G: RequestGuard<User: HasScores + Member>>(mut self) -> Self {
        self.tokens = Some(Arc::new(crate::http::register_tokens::<G>));
        self
    }

    /// Put `middleware` in front of the top and the player's routes, both
    /// [`routes`](Self::routes)' and [`tokens`](Self::tokens)', after the guard on the latter;
    /// never in front of the game servers' route. Call it again to add more, as Laravel's
    /// `Route::middleware` takes several. With organizations, laravel-organization's
    /// `IdentifyOrganization` goes here, so the app's other pages don't need a member.
    ///
    /// ```no_run
    /// # use laravel::auth::{Authenticatable, RememberToken};
    /// # use laravel::hash::PasswordHash;
    /// # use laravel::model::model;
    /// # #[model]
    /// # #[derive(Authenticatable)]
    /// # pub struct User { pub id: u64, pub email: String, #[serde(skip)] pub password: PasswordHash, #[serde(skip)] pub remember_token: Option<RememberToken> }
    /// # #[cfg(feature = "organization")]
    /// # impl laravel_organization::HasOrganizations for User {}
    /// # impl laravel_leaderboard::HasScores for User {}
    /// use laravel::http::middleware::Throttle;
    /// use laravel_leaderboard::prelude::*;
    ///
    /// let provider = LeaderboardServiceProvider::new()
    ///     .board(Leaderboard::define("weekly-kills"))
    ///     .routes::<User>()
    ///     .middleware(Throttle::per_minute(120));
    /// ```
    #[must_use]
    pub fn middleware(mut self, middleware: impl IntoMiddleware) -> Self {
        self.middleware.append(middleware);
        self
    }
}

impl fmt::Debug for LeaderboardServiceProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LeaderboardServiceProvider")
            .field("boards", &self.boards)
            .field("routes", &self.routes.is_some())
            .field("tokens", &self.tokens.is_some())
            .finish_non_exhaustive()
    }
}

impl ServiceProvider for LeaderboardServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        app.migrations().add(migrations());
        app.instance(Boards::new(&self.boards));
        app.instance(Written::default());
        // A refusal tells a JSON client what it is and why, in plain words, and leaves the
        // developer's message, which names the calls to make, to the log.
        app.errors().render(|refusal: &Error, request, status| {
            if status.is_server_error() {
                return None;
            }
            // The message may echo a board's name from a URL: one line in the log.
            let message = refusal.to_string().replace(char::is_control, " ");
            tracing::debug!(error = refusal.code(), "{message}");
            request
                .expects_json()
                .then(|| (status, Json(refusal.body())).into_response())
        });
        crate::console::register(app);
        for routes in self.routes.iter().chain(&self.tokens) {
            routes(app, &self.middleware);
        }
    }

    async fn boot(&self, app: &Container) -> laravel::Result<()> {
        app.config().section::<LeaderboardConfig>().check()?;
        Boards::check(&self.boards)?;
        Ok(())
    }
}

/// The package's settings, read from these variables, then changed in code if the app likes:
///
/// | Variable | Default | What it sets |
/// | --- | --- | --- |
/// | `LEADERBOARD_PATH` | `/leaderboards` | Where [`routes`](LeaderboardServiceProvider::routes) puts the routes |
/// | `LEADERBOARD_SERVER_KEYS` | none | The keys game servers send as a bearer token, comma-separated so a key can be rotated, each 32 characters or more; the servers' route refuses every request while there's none |
/// | `LEADERBOARD_SERVER_SUBMITS_PER_MINUTE` | `600` | Submissions a server key may make each minute: 1 or more |
/// | `LEADERBOARD_PLAYER_SUBMITS_PER_MINUTE` | `10` | Submissions a player may make each minute through the routes: 1 or more |
/// | `LEADERBOARD_END_GRACE_SECONDS` | `60` | How long after a period ends `PeriodEnded` waits for late writes: 0 to 3,600 |
///
/// Boot refuses a setting out of range. `Debug` never shows the server keys.
///
/// ```no_run
/// use laravel::Application;
/// use laravel_leaderboard::prelude::*;
///
/// # fn example() {
/// Application::configure().with_config(|config, _env| {
///     let leaderboards = config.section_mut::<LeaderboardConfig>();
///     leaderboards.path = "/api/leaderboards".to_owned();
/// });
/// # }
/// ```
#[derive(Clone, Section)]
#[non_exhaustive]
pub struct LeaderboardConfig {
    /// Where the routes are, such as `/leaderboards`.
    #[env("LEADERBOARD_PATH", default = "/leaderboards")]
    pub path: String,
    /// The keys a game server may send as its bearer token.
    #[env("LEADERBOARD_SERVER_KEYS", separator = ",")]
    pub server_keys: Vec<String>,
    /// Submissions a server key may make each minute.
    #[env("LEADERBOARD_SERVER_SUBMITS_PER_MINUTE", default = 600)]
    pub server_submits_per_minute: u32,
    /// Submissions a player may make each minute through the routes.
    #[env("LEADERBOARD_PLAYER_SUBMITS_PER_MINUTE", default = 10)]
    pub player_submits_per_minute: u32,
    /// How long after a period ends `PeriodEnded` waits for late writes.
    #[env("LEADERBOARD_END_GRACE_SECONDS", seconds, default = 60)]
    pub end_grace: ExactDuration,
}

impl fmt::Debug for LeaderboardConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LeaderboardConfig")
            .field("path", &self.path)
            .field("server_keys", &format!("{} hidden", self.server_keys.len()))
            .field("server_submits_per_minute", &self.server_submits_per_minute)
            .field("player_submits_per_minute", &self.player_submits_per_minute)
            .field("end_grace", &self.end_grace)
            .finish()
    }
}

impl LeaderboardConfig {
    /// The settings as the app has them.
    pub(crate) fn current() -> Self {
        laravel::config().section::<Self>().clone()
    }

    /// The settings' error, if one is out of range. It never names a key.
    fn check(&self) -> Result<(), Error> {
        let path = &self.path;
        if !path.starts_with('/') || path.ends_with('/') || path.contains(char::is_whitespace) {
            return Err(Error::config(
                "LEADERBOARD_PATH",
                format!(
                    "is {path:?}: give a path that starts with / and doesn't end with one, such as /leaderboards"
                ),
            ));
        }
        for (i, key) in self.server_keys.iter().enumerate() {
            if key.chars().count() < 32 || key.trim() != key {
                return Err(Error::config(
                    "LEADERBOARD_SERVER_KEYS",
                    format!(
                        "has a key, number {}, that's under 32 characters or has spaces around it: give each server a long random key, such as one from `openssl rand -hex 32`",
                        i + 1
                    ),
                ));
            }
        }
        for (setting, value) in [
            (
                "LEADERBOARD_SERVER_SUBMITS_PER_MINUTE",
                self.server_submits_per_minute,
            ),
            (
                "LEADERBOARD_PLAYER_SUBMITS_PER_MINUTE",
                self.player_submits_per_minute,
            ),
        ] {
            if value == 0 {
                return Err(Error::config(setting, "is 0: give 1 or more, such as 60"));
            }
        }
        let grace = self.end_grace.as_secs();
        if grace > 3_600 {
            return Err(Error::config(
                "LEADERBOARD_END_GRACE_SECONDS",
                format!("is {grace}: give 0 to 3,600, such as 60"),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use laravel::time::ToSpan;

    use super::*;

    #[test]
    fn refuses_settings_out_of_range() {
        let config = || LeaderboardConfig::default();
        assert!(config().check().is_ok());
        assert_eq!(config().path, "/leaderboards");
        assert!(config().server_keys.is_empty());
        assert_eq!(config().end_grace, 60.seconds());

        let mut path = config();
        path.path = "/api/leaderboards/".to_owned();
        assert!(
            path.check()
                .unwrap_err()
                .to_string()
                .starts_with("LEADERBOARD_PATH is")
        );

        let mut keys = config();
        keys.server_keys = vec!["k".repeat(32), "short".to_owned()];
        let error = keys.check().unwrap_err().to_string();
        assert!(
            error.contains("number 2, that's under 32 characters"),
            "{error}"
        );
        assert!(!error.contains("short"), "a key never shows: {error}");
        keys.server_keys = vec![format!(" {}", "k".repeat(32))];
        assert!(keys.check().is_err(), "a space around a key");
        assert!(
            !format!("{keys:?}").contains("kkkk"),
            "Debug hides the keys"
        );

        let mut rate = config();
        rate.player_submits_per_minute = 0;
        assert_eq!(
            rate.check().unwrap_err().to_string(),
            "LEADERBOARD_PLAYER_SUBMITS_PER_MINUTE is 0: give 1 or more, such as 60"
        );

        let mut grace = config();
        grace.end_grace = 3_601.seconds().into();
        assert!(grace.check().is_err());
        grace.end_grace = ExactDuration::default();
        assert!(grace.check().is_ok(), "0 sends it at the end");
    }
}
