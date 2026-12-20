//! A cluster of application instances in one process, sharing one database the way separate
//! servers do: each `Application` has its own connection pool, container and clock, and the
//! database is the only thing they share. Every test gets a database of its own, migrated and
//! committed for real, so concurrent writes meet as they do in production. The unit tests use it
//! too, as `crate::common`.
//!
//! The database is SQLite in a file, or the server `TEST_DATABASE_URL` names, as CI's PostgreSQL
//! and MySQL jobs do: each test creates its own database there.

#![allow(dead_code, reason = "each test file uses some of these")]

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};

use laravel::auth::{Authenticatable, RememberToken, RequestGuard};
use laravel::db;
use laravel::foundation::ApplicationBuilder;
use laravel::hash::PasswordHash;
use laravel::model::{create, model};
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use laravel_leaderboard::prelude::*;

laravel::db::migrations!(fn migrations = "tests/migrations");

/// The key `laravel new` generates is a `u64`, so the tests' user has one. It signs in, as the
/// routes' players do.
#[model]
#[derive(Authenticatable)]
pub struct User {
    pub id: u64,
    pub name: String,
    pub email: String,
    #[serde(skip)]
    pub password: PasswordHash,
    #[serde(skip)]
    pub remember_token: Option<RememberToken>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl HasScores for User {
    fn leaderboard_name(&self) -> Option<String> {
        Some(self.name.clone())
    }
}

/// The app's own guard for game clients, which signs a player in by their bearer token. Here a
/// token is `game-token-{id}`; an app looks up a hash of a token it issued.
pub struct GameTokens;

impl RequestGuard for GameTokens {
    type User = User;

    async fn user(&self, request: &mut laravel::http::Request) -> laravel::Result<Option<User>> {
        let id = request
            .bearer_token()
            .and_then(|token| token.strip_prefix("game-token-"))
            .and_then(|id| id.parse::<u64>().ok());
        match id {
            Some(id) => User::query().filter(User::id.eq(id)).first().await,
            None => Ok(None),
        }
    }
}

/// A second kind of owner, with an `i64` key.
#[model]
pub struct Team {
    pub id: i64,
    pub name: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl HasScores for Team {}

/// The boards most tests use: one of each sort and write mode, and a weekly one.
pub fn boards() -> LeaderboardServiceProvider {
    LeaderboardServiceProvider::new()
        .board(Leaderboard::define("kills"))
        .board(Leaderboard::define("speedrun").ascending().min(1_000))
        .board(Leaderboard::define("rating").keep_latest())
        .board(Leaderboard::define("xp").increment().min(0))
        .board(Leaderboard::define("lives").decrement())
        .board(Leaderboard::define("weekly").resets("0 0 * * MON"))
        .board(Leaderboard::define("bounded").min(0).max(100))
}

/// Several instances of one application on one database.
pub struct Cluster {
    pub apps: Vec<Application>,
    pub url: String,
    database: Database,
}

/// Where a test's database lives, to delete it afterwards.
enum Database {
    File(String),
    /// The server's URL and the database's name.
    Server(String, String),
}

impl Cluster {
    /// The first instance, for work that any instance could do.
    pub fn app(&self) -> &Application {
        &self.apps[0]
    }

    /// Run `work` on instance `i`, as a request to that server would.
    pub async fn on<T>(&self, i: usize, work: impl AsyncFnOnce() -> T) -> T {
        self.apps[i % self.apps.len()].scope(work).await
    }

    /// Move every instance's clock to `time`, where it stands still.
    pub fn travel_to(&self, time: &str) {
        let at: Timestamp = time
            .parse()
            .expect("a timestamp such as 2026-12-11T09:00:00Z");
        for app in &self.apps {
            app.travel_to(at);
        }
    }

    /// Every result of `work`, run once for each of `n` requests, spread over the servers, all
    /// at once.
    pub async fn race<T: Send + 'static>(
        &self,
        n: usize,
        work: impl Fn(usize) -> Pin<Box<dyn Future<Output = T> + Send>>,
    ) -> Vec<T> {
        let tasks: Vec<_> = (0..n)
            .map(|i| {
                let app = self.apps[i % self.apps.len()].clone();
                let job = work(i);
                tokio::spawn(async move { app.scope(async || job.await).await })
            })
            .collect();
        let mut results = Vec::with_capacity(n);
        for task in tasks {
            results.push(task.await.expect("a request panicked"));
        }
        results
    }
}

impl Drop for Cluster {
    fn drop(&mut self) {
        match &self.database {
            // With laravel-organization's database for each organization, theirs are beside it,
            // `{name}_organization{id}.sqlite`.
            Database::File(file) => {
                let path = std::path::Path::new(file);
                let ours = path.file_stem().unwrap_or_default().to_string_lossy();
                let ours = [format!("{ours}.sqlite"), format!("{ours}_organization")];
                let entries = path
                    .parent()
                    .and_then(|directory| directory.read_dir().ok());
                for entry in entries.into_iter().flatten().flatten() {
                    let name = entry.file_name();
                    if ours
                        .iter()
                        .any(|ours| name.to_string_lossy().starts_with(ours.as_str()))
                    {
                        let _ = std::fs::remove_file(entry.path());
                    }
                }
            }
            // A runtime of its own, as `Drop` can't await, connected to the server's own
            // database, as a database can't be dropped from inside it; and its organizations'
            // databases, `{name}_organization{id}`.
            Database::Server(server, name) => {
                let (server, name) = (server.clone(), name.clone());
                let dropped = std::thread::spawn(move || {
                    let postgres = server.starts_with("postgres");
                    let maintenance = if postgres { "postgres" } else { "mysql" };
                    let app = Application::configure()
                        .for_testing(env!("CARGO_MANIFEST_DIR"))
                        .with_env("DATABASE_URL", format!("{server}/{maintenance}"))
                        .create();
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .expect("a runtime to drop the database");
                    runtime.block_on(app.scope(async || {
                        let connection = db::default_connection()?;
                        let listed = if postgres {
                            "SELECT datname::text AS name FROM pg_database WHERE datname LIKE $1"
                        } else {
                            "SELECT schema_name AS name FROM information_schema.schemata WHERE schema_name LIKE ?"
                        };
                        let mut names = vec![name.clone()];
                        for row in connection
                            .query(listed)
                            .bind(format!("{name}_organization%"))
                            .select()
                            .await?
                            .iter()
                        {
                            names.push(row.try_get("name")?);
                        }
                        for name in names {
                            let sql = if postgres {
                                format!("DROP DATABASE IF EXISTS \"{name}\" WITH (FORCE)")
                            } else {
                                format!("DROP DATABASE IF EXISTS `{name}`")
                            };
                            connection.query(db::AssertSqlSafe(sql)).statement().await?;
                        }
                        Ok::<_, laravel::Error>(())
                    }))
                });
                if let Ok(Err(error)) = dropped.join() {
                    eprintln!("couldn't drop the test database: {error}");
                }
            }
        }
    }
}

static DATABASES: AtomicU64 = AtomicU64::new(0);

/// A new database's URL: a file for SQLite, or a database on `TEST_DATABASE_URL`'s server.
fn new_database() -> (String, Database) {
    let name = format!(
        "leaderboard_{}_{}",
        std::process::id(),
        DATABASES.fetch_add(1, Ordering::Relaxed)
    );
    match std::env::var("TEST_DATABASE_URL") {
        Ok(url) => {
            let (server, _) = url
                .rsplit_once('/')
                .expect("TEST_DATABASE_URL names a database");
            (
                format!("{server}/{name}"),
                Database::Server(server.to_owned(), name),
            )
        }
        Err(_) => {
            let file = std::env::temp_dir().join(format!("{name}.sqlite"));
            let file = file.to_string_lossy().into_owned();
            (
                format!("sqlite://{file}?mode=rwc&journal_mode=wal&busy_timeout=20000"),
                Database::File(file),
            )
        }
    }
}

/// An instance's settings and the tests' own migrations, without the package's provider.
pub fn application(url: &str) -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([("DATABASE_URL", url), ("DB_MAX_CONNECTIONS", "4")])
        .with_migrations(migrations())
}

/// `n` instances on a new, migrated database, with [`boards`].
pub async fn cluster(n: usize) -> Cluster {
    cluster_of(n, boards()).await
}

/// `n` instances on a new, migrated database, with `provider`.
pub async fn cluster_of(n: usize, provider: LeaderboardServiceProvider) -> Cluster {
    cluster_with(n, |url, _| {
        let provider = provider.clone();
        application(url).with_providers(move |providers| {
            providers.add(provider);
        })
    })
    .await
}

/// `n` instances on a new, migrated database, each made by `make` from the database's URL and
/// the instance's number.
pub async fn cluster_with(n: usize, make: impl Fn(&str, usize) -> ApplicationBuilder) -> Cluster {
    let (url, database) = new_database();
    let apps: Vec<Application> = (0..n).map(|i| make(&url, i).create()).collect();
    apps[0]
        .command("migrate:fresh --force")
        .await
        .assert_successful();
    Cluster {
        apps,
        url,
        database,
    }
}

static USERS: AtomicU64 = AtomicU64::new(0);

pub async fn user(name: &str) -> User {
    let n = USERS.fetch_add(1, Ordering::Relaxed);
    create!(User {
        name,
        email: format!("{}{n}@example.com", name.to_lowercase()),
        password: PasswordHash::from("not a real hash"),
    })
    .await
    .unwrap()
}

pub async fn team(name: &str) -> Team {
    create!(Team { name }).await.unwrap()
}

/// The package's error inside a `laravel::Error`, or a panic naming the error that isn't one.
pub fn error(error: &laravel::Error) -> Error {
    Error::from_laravel(error)
        .cloned()
        .unwrap_or_else(|| panic!("not the package's error: {error}"))
}

/// An organization, as laravel-organization's `Organization::find` would read it.
#[cfg(feature = "organization")]
pub fn organization(id: i64, name: &str) -> laravel_organization::Organization {
    serde_json::from_value(serde_json::json!({
        "id": id, "owner_id": 1, "name": name, "slug": name.to_lowercase(), "personal": false,
        "settings": {}, "deleted_at": null, "suspended_at": null,
        "created_at": "2026-12-19T09:00:00Z", "updated_at": "2026-12-19T09:00:00Z",
    }))
    .unwrap()
}
