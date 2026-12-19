# laravel-leaderboard

Leaderboards for [Laravel Rust](https://github.com/laravel/rust-framework): boards defined in
code, scores kept best, latest or added up in one upsert, ranks, the players around you,
friends-only boards, and seasons that reset on a schedule, with the past ones kept and a
`PeriodEnded` event for prizes. Safe on any number of servers.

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
    .board(Leaderboard::define("quiz").max(100).subscore_max(600))         // bounds on what a player claims
    .board(Leaderboard::define("ranked").authoritative());                 // never written by players
```

A board ranks `descending()` (the default) or `ascending()`, and keeps each owner's best
(`keep_best()`, the default), latest (`keep_latest()`), or adds up (`increment()`,
`decrement()`). `min(..)` and `max(..)` bound each submission's score, and `subscore_min(..)` and
`subscore_max(..)` its subscore; on a board that adds up, each submission's amount. `resets(cron)`
starts a new period each time the cron fires, in UTC; without it, the board never resets.
`winners(n)` is how many of the top a `PeriodEnded` carries (10), and `keep_periods(n)` lets
`leaderboard:prune` delete older periods. Boot refuses a board that can't work, naming what to fix.

A board players write through the [routes](#http-routes) takes whatever their client sends, so
give it bounds, or make it `authoritative()` and take scores from your game servers: without
`max(..)` a player can claim `i64::MAX`; without `subscore_max(..)` a player who reaches the max
wins every tie with the largest subscore; and on a board that decrements, without `min(0)` a
player sends a negative amount and adds to their total.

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
score and the subscore add the submission's. `changed` says whether the write changed the record;
a submission that isn't a best changes nothing, `updated_at` included. A score outside the bounds
is `ScoreOutOfRange`; a subscore outside its bounds, and a total that would add up past `i64`,
are `Invalid` (`422`, naming the limit); each writes nothing.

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
let players = board.count().await?;
# Ok(()) }
```

No two records share a rank: the order is the score, the subscore, who reached it first, then
the oldest record, so `top`, `rank_of` and `around` agree on every rank. A rank is an indexed
count of the better records. `around` reads its window in one statement, so it holds the player
even while other servers write; if their writes move the player more than 10 places between its
count and its read five times running, it fails with an error that says to read again.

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

A period's key is its start, from the schedule, so every server writes into the same period with
no coordination, and a write after the reset lands in the new period. `leaderboard:end-periods`
runs every minute on one server and sends `PeriodEnded` with the top `winners` once a period's
end is `LEADERBOARD_END_GRACE_SECONDS` (60) past, at least once: `event.key(&winner)` keys a prize
so it's paid once, for example with laravel-rewards.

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

- A listener's error keeps the period unannounced, with the error in its `last_error`, and it's
  sent again after a backoff: a minute, doubling up to 32. The run sends the other periods, then
  fails naming each one that failed, so the scheduler reports it. `event.period.attempts` counts
  the tries, 1 the first time.
- A period of a board that's no longer defined, or of an organization that's gone, is marked
  announced without an event, with a warning in the log.
- `leaderboard:prune` runs daily and deletes the periods older than a board's newest
  `keep_periods(n)`, with their records, once they've been announced; never one that hasn't.
- The commands print `Periods ended: 1.` and `Periods pruned: 1, with 40 records.`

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

| Route | Who | Answers |
| --- | --- | --- |
| `GET /leaderboards/{board}?page=1&per_page=25` | anyone | `{data: [standing, ..], page, per_page}` |
| `GET /leaderboards/{board}/me` | the signed-in player | `{data: standing}`, or `404 not_ranked` |
| `GET /leaderboards/{board}/around-me?n=5` | the signed-in player | `{data: [standing, ..]}`, `[]` without a score |
| `POST /leaderboards/{board}/me` `{score, subscore?, metadata?}` | the signed-in player, on a board that isn't authoritative | `{data: {record, changed, rank}}` |
| `POST /leaderboards/{board}/scores` `{player, score, subscore?, metadata?}` | a game server, with a key of `LEADERBOARD_SERVER_KEYS` | `{data: {record, changed, rank}}` |

- A standing is `{rank, owner_id, name, score, subscore, metadata, reached_at}`, `name` from
  `leaderboard_name()`, `null` for another kind of owner than the routes' player. The reads take
  `?period=previous` or a period's key. A number out of range goes to its nearest bound
  (`per_page` 1 to 100, `n` 0 to 100), and one that isn't a number to its default.
- The player's routes are in the `web` group, where the app's session guard signs the player in.
  A browser's `POST` needs its CSRF token: send the `XSRF-TOKEN` cookie back as `X-XSRF-TOKEN`,
  as Axios does. A game client that signs in with a bearer token instead: see
  [Game clients with tokens](#game-clients-with-tokens).
- The top is public, and every standing shows its owner's key (`owner_id`), `name` and
  `metadata`: keep anything private out of the metadata, and out of `leaderboard_name()`.
- The player's `POST` is refused in this order: `401` for a guest, `404 unknown_board`,
  `403 authoritative_board`, with the `organization` feature a `500` when no organization is
  current ([Organizations](#organizations)), `429` past `LEADERBOARD_PLAYER_SUBMITS_PER_MINUTE`
  (10) for that player on that board, `422` for a body of the wrong type, then the submission's
  own refusals (`422 score_out_of_range`, a subscore out of bounds, too much metadata).

The servers' route is in no group: no session, no CSRF. A game server sends its key as a bearer
token and asks for JSON, or its refusals come as error pages:

```sh
curl https://example.com/leaderboards/speedrun/scores \
  -H "Authorization: Bearer $LEADERBOARD_SERVER_KEY" -H "Accept: application/json" \
  -H "Content-Type: application/json" -d '{"player": 42, "score": 93512, "subscore": 3}'
# {"data": {"record": {"score": 93512, ..}, "changed": true, "rank": 4}}
```

- `LEADERBOARD_SERVER_KEYS` is comma-separated, so a key can be rotated, each 32 characters or
  more. A key is compared whole with every key, in constant time.
- It's refused in this order: `401 unknown_server_key` (one answer for a wrong key, none, or none
  set), with the `organization` feature a `500` when no organization is current
  ([Organizations](#organizations)), `429` past `LEADERBOARD_SERVER_SUBMITS_PER_MINUTE` (600) for
  that key across boards, `422` for a body of the wrong type, `422 invalid_leaderboard_input` for
  a `player` no row has, `404 unknown_board`, then the submission's own. A server may write an
  authoritative board.
- **The rate limits need a shared cache store** (`CACHE_STORE=database` or `redis`): the default,
  `memory`, counts on each server alone, so a player gets the limit once per server.
- The routes are in the `web` group, so a request without a cookie starts a session, as in any
  Laravel app: the public top isn't rate-limited by the package, so throttle it in front of the
  app if clients poll it.

### Game clients with tokens

A game client that signs in with a bearer token, not a session, needs the app's own
`RequestGuard` (Laravel Rust 0.3 has no Sanctum), and no CSRF token, as it has no cookie for
another site's page to ride. Put this in the `web` group in place of `PreventRequestForgery`: a
request with a bearer token and no cookie is signed in by the token, and every other request, a
browser's, is checked for its CSRF token as before.

```rust,no_run
# use laravel::auth::{Authenticatable, RememberToken};
# use laravel::hash::PasswordHash;
# use laravel::model::model;
# #[model]
# #[derive(Authenticatable)]
# pub struct User { pub id: u64, pub email: String, #[serde(skip)] pub password: PasswordHash, #[serde(skip)] pub remember_token: Option<RememberToken> }
use laravel::auth::{Authenticate, RequestGuard};
use laravel::http::middleware::PreventRequestForgery;
use laravel::http::{Middleware, Next, Request, Response};

/// Your guard: the player whose token this is, as your app issued and stores it.
pub struct GameTokens;

impl RequestGuard for GameTokens {
    type User = User;

    async fn user(&self, request: &Request) -> laravel::Result<Option<User>> {
        # let _ = request;
        // look up a hash of request.bearer_token()
        # Ok(None)
    }
}

/// A game client, with its token and no cookie, signs in by the token and needs no CSRF token;
/// anything else is a browser's request, checked as before.
#[derive(Default)]
pub struct GameClients(PreventRequestForgery);

impl Middleware for GameClients {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        if request.bearer_token().is_some() && request.header("cookie").is_none() {
            return Authenticate::via::<GameTokens>().handle(request, next).await;
        }
        self.0.handle(request, next).await
    }
}

// src/app.rs
# let app = laravel::Application::configure()
.with_services(|app| {
    app.instance(GameTokens);
})
.with_middleware(|middleware, _| {
    middleware.web(|web| {
        web.remove::<PreventRequestForgery>().append(GameClients::default());
    });
})
# ;
```

- A token that isn't one is a `401`, never a fallback to the session.
- A request with a cookie is a browser's, bearer token or not: another site's page can't skip the
  check by adding a token, as the browser sends the player's cookie with it.
- A game client sends no cookies (most HTTP clients don't unless asked). A browser game on another
  origin also needs CORS for the `Authorization` header.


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
use laravel_leaderboard::testing;

testing::assert_score(&user, "weekly-kills", 120).await;
testing::assert_rank(&user, "weekly-kills", 1).await;
testing::assert_not_ranked(&user, "weekly-kills").await;
testing::end_periods().await;                       // PeriodEnded for a period a test travelled past
# }
```

The assertions read the current period in the current organization, and panic saying what they
found: `users 7 on "weekly-kills" in 2026-12-14T00:00Z has the score 90, not 120`. `end_periods`
runs `leaderboard:end-periods` as if the grace had passed, and panics with a listener's error; a
period whose listener failed still waits out its backoff, so travel past it to send it again.

## Organizations

With the `organization` feature, records and periods belong to the current laravel-organization
`Organization`, so each organization has boards of its own: its own records, ranks and seasons,
with the app's board definitions. `PeriodEnded` goes out once per organization and period, and
its listeners run in that organization. laravel-organization's guard refuses an app's own read of
the tables without the scope: read them with `Record::scoped()`.

- The routes run in the request's current organization: put laravel-organization's
  `IdentifyOrganization` in the `web` group for the player's routes. In laravel-organization 0.2
  it needs a signed-in member, so guests are refused, the public top included.
- **Both score routes fail closed**: with no organization current they answer `500
  leaderboard_misconfigured`, saying what to put in front of them; neither writes a score outside
  an organization.
- **A server key writes to any organization**: `LEADERBOARD_SERVER_KEYS` are the app's, not an
  organization's, and the servers' route writes to whichever organization is current. So the
  global middleware in front of it must make it current from something the server can't choose,
  such as the organization your app keeps for each key, never from a header the server sends,
  or one tenant's game server could write another's boards.
- laravel-organization 0.3, being built, adds `IdentifyOrganization::guests()`, which picks the
  organization by subdomain or header without a signed-in user, for the servers' route and for
  guests on the top. This README will show it once 0.3 is out.
- The player's rate limit is per board and player across organizations, and the server's per key.

## Many servers at once

- Every write is one upsert on `(organization, board, period, owner)`. Keeping the best is a
  `CASE` in the upsert's update, and adding up is `score + excluded.score`, so two servers that
  write one record at once never lose a write.
- A period's key comes from the schedule, so writes after the boundary land in the new period on
  every server, and `PeriodEnded` waits out a grace for a server whose clock is a little behind.
- `PeriodEnded` is claimed in the database with one conditional update, on top of the
  scheduler's `on_one_runner()`, so it isn't sent twice when the cache isn't shared, and no
  cache lock is needed (Laravel Rust 0.3.0's deadlocks on MySQL).
- A rank leaves out the record's own row, so a submission's answer ranks its own write even when
  another server raised the record since.
- The tests run eight servers on one database: every write mode at once while others read ranks,
  across a week's end that half their clocks are past, and the end task on all eight at once, on
  SQLite, PostgreSQL 16 and MySQL 8.4.

## Limits

- **Database only.** A rank is an indexed count, which is fine up to a few hundred thousand
  records a period. A Redis copy for boards of millions is for a later version.
- **Resets are in UTC**, as Laravel's scheduler reads crons.
- **A total that would add up past `i64`** is refused with a `422` naming the limit, and the
  record keeps its total: bound a board that adds up with `max(..)`.
- **A tie of everything** (score, subscore and the microsecond) goes to the older record.
- **A listener that runs longer than a minute** can see its event again from another server: key
  what it pays with `event.key(..)`.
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
