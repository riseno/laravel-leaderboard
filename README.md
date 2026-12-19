# laravel-leaderboard

Leaderboards for [Laravel Rust](https://github.com/laravel/rust-framework): boards defined in
code, scores kept best, latest or added up in one upsert, ranks, the players around you,
friends-only boards, and seasons that reset on a schedule, with the past ones kept and a
`PeriodEnded` event for prizes. Safe on any number of servers.

> **Pass 1 is in progress.** The foundation (setup, boards, `submit`, the tables) works. Step 2
> builds the reads (`top`, `rank_of`, `around`, `only`) and the read routes, step 3 the seasons
> (`periods`, `next_reset`, `PeriodEnded`, the prune), and step 4 the score routes and the test
> helpers; until then those calls are stubs. [`docs/api-sketch.md`](docs/api-sketch.md) is the
> design.

## At a glance

```toml
laravel-leaderboard = "0.1"   # features: organization
```

```rust,no_run
# use laravel::Application;
# use laravel_leaderboard::prelude::*;
# async fn example(user: impl HasScores) -> laravel::Result<()> {
# Application::configure().with_providers(|providers| {
providers.add(                                                  // src/app.rs; then `laravel migrate`
    LeaderboardServiceProvider::new()
        .board(Leaderboard::define("weekly-kills").resets("0 0 * * MON").winners(3))
        .board(Leaderboard::define("speedrun").ascending().min(1_000).authoritative())
        .board(Leaderboard::define("xp").increment()),
);
# });
// impl HasScores for User {}

Leaderboard::of("weekly-kills").submit(&user, 120).await?;      // keeps the best, in one upsert
let board = Leaderboard::of("weekly-kills");
let top = board.top(10).await?;                                 // Vec<Standing>: rank, record
let me = board.rank_of(&user).await?;                           // Some(Standing { rank: 4, .. })
let near = board.around(&user, 5).await?;                       // 5 above, me, 5 below
let last_week = board.previous().top(3).await?;                 // past periods stay in the table
// PeriodEnded { board, period, winners } once a week is over: pay the prizes from it
# Ok(()) }
```

Every type, method, error, setting and table is in the [reference](docs/api.md).

## Contents

- [Install](#install)
- [Define a board](#define-a-board)
- [Submit a score](#submit-a-score)
- [Read a board](#read-a-board)
- [Seasons](#seasons)
- [HTTP routes](#http-routes)
- [When a call is refused](#when-a-call-is-refused)
- [Test your app](#test-your-app)
- [Organizations](#organizations)
- [Many servers at once](#many-servers-at-once)
- [Limits](#limits)
- [Testing the crate](#testing-the-crate)

## Install

```toml
[dependencies]
laravel-leaderboard = "0.1"
# boards per laravel-organization organization: features = ["organization"]
```

```rust,no_run
# use laravel::Application;
# use laravel_leaderboard::prelude::*;
// src/app.rs
Application::configure().with_providers(|providers| {
    providers.add(LeaderboardServiceProvider::new().board(Leaderboard::define("high-scores")));
});
```

```rust,no_run
# use laravel::model::model;
# use laravel_leaderboard::prelude::*;
// src/models/user.rs: any model can hold scores, such as a user, a team or a clan
# #[model] pub struct User { pub id: u64, pub name: String }
impl HasScores for User {
    fn leaderboard_name(&self) -> Option<String> {
        Some(self.name.clone())                             // what the HTTP routes show
    }
}
```

Then `laravel migrate`: the package keeps two tables, `leaderboard_records` and
`leaderboard_periods`. It needs Laravel Rust 0.3 with a database: SQLite, PostgreSQL, or MySQL
8.0.19 or later.

## Define a board

```rust
# use laravel_leaderboard::prelude::*;
let provider = LeaderboardServiceProvider::new()
    .board(Leaderboard::define("weekly-kills").resets("0 0 * * MON"))      // highest first, keeps the best
    .board(Leaderboard::define("speedrun").ascending().min(1_000))         // lowest first: a time
    .board(Leaderboard::define("rating").keep_latest())                    // the latest, better or not
    .board(Leaderboard::define("xp").increment())                          // adds up
    .board(Leaderboard::define("ranked").authoritative());                 // never written by players
```

A board ranks `descending()` (the default) or `ascending()`, and keeps each owner's best
(`keep_best()`, the default), latest (`keep_latest()`), or adds up (`increment()`,
`decrement()`). `min(..)` and `max(..)` bound each submission. `resets(cron)` starts a new period
each time the cron fires, in UTC; without it, the board never resets. `winners(n)` is how many of
the top a `PeriodEnded` carries (10), and `keep_periods(n)` lets `leaderboard:prune` delete
older periods. Boot refuses a board that can't work, naming what to fix.

## Submit a score

```rust,no_run
# use laravel_leaderboard::prelude::*;
# use serde_json::json;
# async fn example(user: impl HasScores) -> laravel::Result<()> {
let submitted = Leaderboard::of("speedrun")
    .submit(&user, 93_512)
    .subscore(3)                                        // breaks a tie of scores
    .metadata(json!({ "map": "dust" }))                 // any JSON up to 4 KB
    .await?;
if submitted.changed {
    println!("New best: {}", submitted.record.score);
}
# Ok(()) }
```

A submission goes to the board's current period. On a board that keeps the best, a tie of
scores goes to the better subscore, then to whoever reached it first. On one that adds up, the
score and the subscore add the submission's. `changed` says whether the write changed the record.
A score outside the bounds is `ScoreOutOfRange`, and writes nothing.

## Read a board

```rust,no_run
# use laravel_leaderboard::prelude::*;
# async fn example<User: HasScores<Key = u64>>(user: User, friends: Vec<u64>) -> laravel::Result<()> {
let board = Leaderboard::of("weekly-kills");
for standing in board.top(10).page(2).await? {                  // ranks 11 to 20
    println!("#{} {}", standing.rank, standing.record.score);
}
let me = board.rank_of(&user).await?;                           // None without a score
let near = board.around(&user, 5).await?;
let friends = board.only::<User>(friends).top(50).await?;       // ranked among the ids you give
# Ok(()) }
```

_Step 2._ No two records share a rank: the order is the score, the subscore, who reached it
first, then the oldest record. A rank is an indexed count of the better records.

## Seasons

```rust,no_run
# use laravel_leaderboard::prelude::*;
# async fn example(user: impl HasScores) -> laravel::Result<()> {
let board = Leaderboard::of("weekly-kills");
board.previous().top(3).await?;                                 // last week's
board.period("2026-12-07T00:00Z").rank_of(&user).await?;        // any period by its key
board.periods().limit(10).get().await?;                         // newest first
board.next_reset().await?;                                      // Some(2026-12-21T00:00:00Z)
# Ok(()) }
```

_Step 3._ A period's key is its start, from the schedule, so every server writes into the same
period with no coordination. `leaderboard:end-periods` runs every minute on one server and sends
`PeriodEnded` with the top `winners` once a period's end is a minute past, at least once:
`event.key(&winner)` keys a prize so it's paid once, for example with laravel-rewards.

```rust,no_run
# use laravel::event::{Event, listener};
# use laravel_leaderboard::PeriodEnded;
#[listener]
async fn pay_prizes(event: Event<PeriodEnded>) -> laravel::Result<()> {
    for winner in &event.winners {
        println!("{} #{} gets a prize ({})", event.board, winner.rank, event.key(winner));
    }
    Ok(())
}
```

`leaderboard:prune` runs daily and deletes the periods older than a board's `keep_periods(n)`,
once they've been announced.

## HTTP routes

```rust,no_run
# use laravel::auth::{Authenticatable, RememberToken};
# use laravel::hash::PasswordHash;
# use laravel::model::model;
# use laravel_leaderboard::prelude::*;
# #[model]
# #[derive(Authenticatable)]
# pub struct User { pub id: u64, pub email: String, #[serde(skip)] pub password: PasswordHash, #[serde(skip)] pub remember_token: Option<RememberToken> }
# impl HasScores for User {}
// User is the app's, which signs in: the routes' player is the signed-in User
let provider = LeaderboardServiceProvider::new()
    .board(Leaderboard::define("weekly-kills"))
    .routes::<User>();
```

_Steps 2 and 4._

| Route | Who |
| --- | --- |
| `GET /leaderboards/{board}?page=1&per_page=25` | anyone |
| `GET /leaderboards/{board}/me`, `GET /leaderboards/{board}/around-me?n=5` | the signed-in player |
| `POST /leaderboards/{board}/me` `{score, subscore?, metadata?}` | the signed-in player, on a board that isn't authoritative |
| `POST /leaderboards/{board}/scores` `{player, score, ..}` | a game server, with `Authorization: Bearer` and a key of `LEADERBOARD_SERVER_KEYS` |

The reads take `?period=previous` or a period's key. The submissions are rate-limited per player
and per server key.

## When a call is refused

```rust,no_run
# use laravel_leaderboard::prelude::*;
# async fn example(user: impl HasScores) -> laravel::Result<()> {
match Leaderboard::of("speedrun").submit(&user, 12).await {
    Err(error) if error.is_score_out_of_range() => { /* below the board's min */ }
    result => { result?; }
}
# Ok(()) }
```

Each error has a check (`is_unknown_board`, `is_score_out_of_range`, ..), a plain `message()`
for the player, and a `code()`. Returned from a handler with `?`, a JSON request gets
`{"message": "That score isn't allowed on this leaderboard.", "error": "score_out_of_range", "score": 12, "min": 1000, "max": null}`;
the developer's message, which says what to do in code, goes to the log.

## Test your app

```rust,no_run
# async fn example(user: impl laravel_leaderboard::HasScores) {
laravel_leaderboard::testing::assert_score(&user, "weekly-kills", 120).await;
laravel_leaderboard::testing::assert_rank(&user, "weekly-kills", 1).await;
# }
```

_Step 4._

## Organizations

With the `organization` feature, records and periods belong to the current laravel-organization
`Organization`, so each organization has boards of its own: its own records, ranks and seasons,
with the app's board definitions. laravel-organization's guard refuses an app's own read of the
tables without the scope: read them with `Record::scoped()`.

## Many servers at once

- Every write is one upsert on `(organization, board, period, owner)`. Keeping the best is a
  `CASE` in the upsert's update, and adding up is `score + excluded.score`, so two servers that
  write one record at once never lose a write.
- A period's key comes from the schedule, so writes after the boundary land in the new period on
  every server.
- `PeriodEnded` is claimed in the database with one conditional update, on top of the
  scheduler's `on_one_runner()`, so it isn't sent twice when the cache isn't shared, and no
  cache lock is needed (Laravel Rust 0.3.0's deadlocks on MySQL).
- The tests race eight servers on one record on SQLite, PostgreSQL 16 and MySQL 8.4.

## Limits

- **Database only.** A rank is an indexed count, which is fine up to a few hundred thousand
  records a period. A Redis copy for boards of millions is for a later version.
- **Resets are in UTC**, as Laravel's scheduler reads crons.
- **A total that adds up past `i64`** fails on PostgreSQL and MySQL, and SQLite keeps it as a
  float: bound a board that adds up with `max(..)`.
- **A tie of everything** (score, subscore and the microsecond) goes to the older record.
- **No MariaDB**: the upserts read the incoming row as `excluded`, a row alias MariaDB doesn't have.

## Testing the crate

```sh
cargo test --all-features --features laravel/database-sqlite
TEST_DATABASE_URL=postgres://postgres:password@127.0.0.1:5432/leaderboard cargo test --all-features --features laravel/database-postgres --lib --tests
TEST_DATABASE_URL=mysql://root:password@127.0.0.1:3306/leaderboard cargo test --all-features --features laravel/database-mysql --lib --tests
```

Each test makes a database of its own, migrated for real, and several application instances on
it, as several servers.

## License

MIT
