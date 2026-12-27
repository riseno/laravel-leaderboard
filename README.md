# laravel-leaderboard

Leaderboards for [Laravel Rust](https://github.com/laravel/rust-framework): boards defined in
code, scores kept best, latest or added up in one upsert, ranks, the players around you,
friends-only boards, and seasons that reset on a schedule, with the past ones kept and a
`PeriodEnded` event for prizes. Safe on any number of servers.

## At a glance

```toml
laravel-leaderboard = "0.3"   # features: organization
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

It needs Laravel Rust 0.7, which `laravel new` makes an app on (0.2 is for Laravel Rust 0.5 and 0.1
for Laravel Rust 0.4). Add the package next to the app's `laravel-rust` line:

```toml
[dependencies]
laravel-leaderboard = "0.3"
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

Then `laravel migrate`: the package keeps three tables, `leaderboard_records`,
`leaderboard_periods` and `leaderboard_submission_keys`, on SQLite, PostgreSQL, or MySQL 8.0.19 or
later.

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
is `ScoreOutOfRange` and a subscore outside its own `SubscoreOutOfRange`, each a `422` with the
value and the bounds; a total that would add up past `i64` is `Invalid` (`422`, naming the limit);
each writes nothing.

**Once per key**, for an event that comes at least once, such as laravel-game-server's
`MatchCompleted`, and **by key**, for a result that names its players by id:

```rust,no_run
# use laravel_leaderboard::prelude::*;
# async fn example<User: HasScores<Key = u64>>(match_id: &str, player: &str) -> laravel::Result<()> {
Leaderboard::of("xp")
    .submit_for::<User>(player.parse()?, 30)            // the user with that key, not read
    .once(match_id)                                     // a second delivery adds nothing
    .await?;
# Ok(()) }
```

`.once(key)` writes the submission once for its owner and board: another with the key gives back
the record the first one left, with `changed: false`, even after the period reset. The same key
for another player or board is another submission, so one match's id serves every player and
board it scores. The key is 1 to 128 characters; `leaderboard:prune` forgets it after 30 days, or
with its period. `submit_for::<M>(key, score)` takes the key as `only::<M>(ids)` does and doesn't
read the model, so a key no row has gets a record all the same.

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
the oldest record, so `top`, `rank_of` and `around` agree on every rank. For a route of your own,
such as the friends-only board, `Standing::to_json::<User>(&friends).await?` shows standings as
the [routes](#http-routes) do. A rank is an indexed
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
so it's paid once, for example with laravel-rewards 0.2 or later, its first release on Laravel
Rust 0.4.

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
  `keep_periods(n)`, with their records and submission keys, once they've been announced; never
  one that hasn't. It forgets the [`.once(key)`](#submit-a-score) keys 30 days old too.
- The commands print `Periods ended: 1.`, and `Periods pruned: 1, with 40 records.` then
  `Submission keys pruned: 12.`

## HTTP routes

```rust,no_run
# use laravel::auth::{Authenticatable, RememberToken};
# use laravel::hash::PasswordHash;
# use laravel::model::model;
# use laravel_leaderboard::prelude::*;
# #[model]
# #[derive(Authenticatable)]
# pub struct User { pub id: u64, pub email: String, #[serde(skip)] pub password: PasswordHash, #[serde(skip)] pub remember_token: Option<RememberToken> }
# #[cfg(feature = "organization")]
# impl laravel_organization::HasOrganizations for User {}
# impl HasScores for User {}
// User is the app's, which signs in: the routes' player is the signed-in User
let provider = LeaderboardServiceProvider::new()
    .board(Leaderboard::define("weekly-kills"))
    .routes::<User>();
```

A refusal is JSON when the request asks for JSON (`Accept: application/json`), as in any Laravel
app, and Laravel's error page otherwise; the [token routes](#game-clients-with-tokens) always
answer JSON.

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
- The top is in no group, so it starts no session: a client polling it writes nothing. With the
  `organization` feature it's in the `web` group, whose session `IdentifyOrganization` reads.
- `.middleware(..)` puts route middleware in front of the top and the player's routes, never the
  servers': `.routes::<User>().middleware(Throttle::per_minute(120))`. The package doesn't
  rate-limit the top, so throttle it there, or in front of the app, if clients poll it.
- The top is public, and every standing shows its owner's key (`owner_id`), `name` and
  `metadata`: keep anything private out of the metadata, and out of `leaderboard_name()`.
- The player's `POST` is refused in this order: `401` for a guest, `404 unknown_board`,
  `403 authoritative_board`, with the `organization` feature a `500` when no organization is
  current ([Organizations](#organizations)), `429` past `LEADERBOARD_PLAYER_SUBMITS_PER_MINUTE`
  (10) for that player on that board, `422` for a body of the wrong type, then the submission's
  own refusals (`422 score_out_of_range`, `422 subscore_out_of_range`, too much metadata).

The servers' route is in no group: no session, no CSRF. A game server sends its key as a bearer
token and asks for JSON:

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
  a `player` no row has, or with organizations who isn't a member of the current one,
  `404 unknown_board`, then the submission's own. A server may write an authoritative board.
- **The rate limits need a shared cache store** (`CACHE_STORE=database` or `redis`): the default,
  `memory`, counts on each server alone, so a player gets the limit once per server.

### Game clients with tokens

A game client that signs in with a bearer token, not a session, needs the app's own
`RequestGuard` (Laravel Rust has no Sanctum). Give it to `.tokens::<G>()`, which registers the
top and the player's routes again in the `api` group, as Laravel's API routes are: under its `/api`
prefix, with no session, no cookie and no CSRF token, each behind `Authenticate::via::<G>()`.

```rust,no_run
# use laravel::auth::{Authenticatable, RememberToken};
# use laravel::hash::PasswordHash;
# use laravel::model::model;
# #[model]
# #[derive(Authenticatable)]
# pub struct User { pub id: u64, pub email: String, #[serde(skip)] pub password: PasswordHash, #[serde(skip)] pub remember_token: Option<RememberToken> }
# #[cfg(feature = "organization")]
# impl laravel_organization::HasOrganizations for User {}
# impl laravel_leaderboard::HasScores for User {}
use laravel::auth::RequestGuard;
use laravel::http::Request;
use laravel_leaderboard::prelude::*;

/// Your guard: the player whose token this is, as your app issued and stores it.
pub struct GameTokens;

impl RequestGuard for GameTokens {
    type User = User;

    async fn user(&self, request: &mut Request) -> laravel::Result<Option<User>> {
        # let _ = request;
        // look up a hash of request.bearer_token()
        # Ok(None)
    }
}

// src/app.rs
# let app = laravel::Application::configure()
.with_services(|app| {
    app.instance(GameTokens);
})
.with_providers(|providers| {
    providers.add(
        LeaderboardServiceProvider::new()
            .board(Leaderboard::define("weekly-kills"))
            .routes::<User>()                   // browsers and game servers
            .tokens::<GameTokens>(),            // game clients
    );
})
# ;
```

| Route | Answers |
| --- | --- |
| `GET /api/leaderboards/{board}?page=1&per_page=25` | the top, as above |
| `GET /api/leaderboards/{board}/me`, `/around-me?n=5` | the player's standing, the players around them |
| `POST /api/leaderboards/{board}/me` `{score, subscore?, metadata?}` | `{data: {record, changed, rank}}`, the same limit as the web route's |

- Each needs the token, the top's too: one that isn't a player's is a `401`, and a browser's
  session signs no one in there. Every refusal is JSON.
- A request writes nothing but its score: no session row, no cookie for the client to keep.
- `.middleware(..)` runs after the guard, so `IdentifyOrganization` sees the token's player.
- A browser game on another origin needs CORS for them: Laravel Rust's default, `api/*`, covers
  them.

**On the web routes too.** If your game clients must call the web routes, put this in the `web`
group in place of `PreventRequestForgery`: a request with a bearer token is signed in by the token
and needs no CSRF token, unless it has a cookie and an `Origin` header, as a browser page's
request to another site has; every other request, a browser's, is checked for its CSRF token as
before.

```rust,no_run
# use laravel::auth::{Authenticatable, RememberToken};
# use laravel::hash::PasswordHash;
# use laravel::model::model;
# #[model]
# #[derive(Authenticatable)]
# pub struct User { pub id: u64, pub email: String, #[serde(skip)] pub password: PasswordHash, #[serde(skip)] pub remember_token: Option<RememberToken> }
# pub struct GameTokens;
# impl laravel::auth::RequestGuard for GameTokens {
#     type User = User;
#     async fn user(&self, _: &mut laravel::http::Request) -> laravel::Result<Option<User>> { Ok(None) }
# }
use laravel::auth::Authenticate;
use laravel::http::middleware::PreventRequestForgery;
use laravel::http::{Middleware, Next, Request, Response};

/// A game client, with its token, signs in by the token and needs no CSRF token; a browser's
/// request, with a cookie and an Origin, is checked as before.
#[derive(Default)]
pub struct GameClients(PreventRequestForgery);

impl Middleware for GameClients {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let browser = request.header("cookie").is_some() && request.header("origin").is_some();
        if request.bearer_token().is_some() && !browser {
            return Authenticate::via::<GameTokens>().handle(request, next).await;
        }
        self.0.handle(request, next).await
    }
}

// src/app.rs
# let app = laravel::Application::configure()
.with_middleware(|middleware, _| {
    middleware.web(|web| {
        web.remove::<PreventRequestForgery>().append(GameClients::default());
    });
})
# ;
```

- A token that isn't one is a `401`, never a fallback to the session.
- A browser sends the page's `Origin`, with its cookies, on every request a script makes to
  another site, so another site's page can't skip the check by adding a token. A game client sends
  no `Origin`, so it signs in by its token even when its HTTP stack keeps the session cookie the
  `web` group gives it. Sanctum, too, tells a browser from an API client by where the request
  comes from.
- Each of these requests still starts a session, as the `web` group does; the token routes start
  none.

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

With the `organization` feature, `.in_organization(&acme)` checks one as that organization, from a
test with none current, its database too with a database for each:

```rust,no_run
# #[cfg(feature = "organization")]
# async fn example(user: impl laravel_leaderboard::HasScores, acme: laravel_organization::Organization) {
laravel_leaderboard::testing::assert_score(&user, "weekly-kills", 120).in_organization(&acme).await;
# }
```

The assertions read the current period in the current organization, and panic saying where your
test asked and what they found: `tests/players.rs:12:5: users 7 on "weekly-kills" in
2026-12-14T00:00Z has the score 90, not 120`, or `in its only period` on a board that never
resets. `end_periods` runs `leaderboard:end-periods` as if the grace had passed, and panics with a
listener's error; a period whose listener failed still waits out its backoff, so travel past it to
send it again.

Test a game client with its token alone, `app.post(..).token(&token)`, never with `acting_as`:
Laravel Rust 0.4's test client lets the user `acting_as` gives through `Authenticate::via::<G>()`
whatever `G` says, so `.acting_as(&player).token("not-a-token")` passes where a real client's is a
`401`.

## Organizations

With the `organization` feature, records and periods belong to the current laravel-organization
`Organization`, so each organization has boards of its own: its own records, ranks and seasons,
with the app's board definitions. `PeriodEnded` goes out once per organization and period, and
its listeners run in that organization. laravel-organization's guard refuses an app's own read of
the tables without the scope: read them with `Record::scoped()`.

```rust,no_run
# #[cfg(feature = "organization")]
# fn example<User: laravel_leaderboard::HasScores + laravel::auth::Authenticatable + laravel_organization::HasOrganizations>() {
use laravel_leaderboard::prelude::*;
use laravel_organization::IdentifyOrganization;

// User is laravel-organization's user too: impl HasOrganizations for User {}
let provider = LeaderboardServiceProvider::new()
    .board(Leaderboard::define("weekly-kills"))
    .routes::<User>()
    .middleware(IdentifyOrganization);                  // or ::guests(), to let guests read the top
# }
```

- The routes run in the request's current organization: put `IdentifyOrganization` in front of
  them with `.middleware(..)`, so the app's other pages, a login page among them, stay a guest's.
  `IdentifyOrganization` needs a signed-in member, so guests are refused the top (see `guests()`
  below). On the [token routes](#game-clients-with-tokens) it runs after the guard, so it sees
  the token's player.
- **The routes take and name only members.** The servers' route refuses a `player` who isn't a
  member of the current organization with the same `422` as a player no row has, so a key can't
  probe another organization's users; the reads name only the organization's members, and show
  `name: null` for anyone else's record, such as one app code wrote.
- **Both score routes fail closed**: with no organization current they answer a `500` and write
  nothing; the log, and the error page with `APP_DEBUG`, say what to put in front of them.
- **A server key writes to any organization**: `LEADERBOARD_SERVER_KEYS` are the app's, not an
  organization's, and the servers' route writes to whichever organization is current. So the
  global middleware in front of it must make it current from something the server can't choose,
  such as the organization your app keeps for each key, never from a header the server sends, or
  one tenant's game server could write another's boards. Compare the key as the package does,
  each key in constant time (with `sha2` and `subtle` in your app's dependencies):

```rust,no_run
# #[cfg(feature = "organization")]
# mod example {
use laravel::http::{Middleware, Next, Request, Response};
use laravel_organization::Organization;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// Makes a game server's studio current from its key: STUDIO_SERVER_KEYS=acme:<key>,globex:<key>,
/// each key in LEADERBOARD_SERVER_KEYS too.
pub struct StudioServers;

impl Middleware for StudioServers {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let token = Sha256::digest(request.bearer_token().unwrap_or_default());
        let mut studio = None;
        for pair in std::env::var("STUDIO_SERVER_KEYS").unwrap_or_default().split(',') {
            if let Some((slug, key)) = pair.split_once(':')
                && bool::from(Sha256::digest(key).as_slice().ct_eq(token.as_slice()))
            {
                studio = Some(slug.to_owned());
            }
        }
        let organization = match studio {
            Some(slug) => Organization::first_where(Organization::slug.eq(slug)).await?,
            None => None,
        };
        match organization {
            // The rest of the request as the studio, on its database with a database for each.
            Some(organization) => organization.execute(|| async { Ok(next.run(request).await) }).await,
            None => Ok(next.run(request).await),
        }
    }
}

// src/app.rs: .with_middleware(|middleware, _| { middleware.append(StudioServers); })
# }
```

- laravel-organization's `IdentifyOrganization::guests()` finds the organization by its
  domain, subdomain, path or header without a signed-in user, so guests can read an organization's
  top. Give it to `.middleware(..)` in place of `IdentifyOrganization`: a request that names no
  organization, or one that doesn't exist, is a `404`. It doesn't fix the servers' route: a game
  server sends the header, subdomain or host that `guests()` reads, so a key holder could pick any
  organization. Keep the middleware above that makes an organization current from the key.
- The player's rate limit is per board and player across organizations, and the server's per key.

**A database for each organization**: with laravel-organization's `DatabasePerOrganization`, give
each organization's database the package's tables beside yours:

```rust,no_run
# #[cfg(feature = "organization")] fn main() {
# use laravel::auth::{Authenticatable, RememberToken};
# use laravel::hash::PasswordHash;
# use laravel::model::model;
# #[model]
# #[derive(Authenticatable)]
# pub struct User { pub id: i64, pub email: String, #[serde(skip)] pub password: PasswordHash, #[serde(skip)] pub remember_token: Option<RememberToken> }
# impl laravel_organization::HasOrganizations for User {}
# laravel::db::migrations!(fn studio_migrations = "database/migrations");
use laravel_organization::{DatabasePerOrganization, OrganizationServiceProvider};

let organizations = OrganizationServiceProvider::<User>::new().isolation(
    DatabasePerOrganization::new()
        .migrations(laravel_leaderboard::migrations())
        .migrations(studio_migrations()),                  // and yours
);
# }
# #[cfg(not(feature = "organization"))] fn main() {}
```

- Each organization's records, periods and submission keys are in its database; the owners, such
  as your users, are read from the central one, for the routes' names, `Standing::owners`,
  `Standing::to_json`, `record.owner::<M>()` and the servers' `player`.
- The central database gets the tables too, where they list every organization's periods: a
  submission writes its period's row in both. `leaderboard:end-periods` reads the list and opens
  only the databases of organizations with a period due, ending them there as each organization,
  and the list waits out a listener's backoff as the period does. `leaderboard:prune` goes
  through each listed organization's database.
- `make_current()` keeps the central database, so a middleware that picks an organization, such
  as the servers' one above, runs the rest of the request in `organization.execute(..)`, as that
  example does.

## Many servers at once

- Every write is one upsert on `(organization, board, period, owner)`. Keeping the best is a
  `CASE` in the upsert's update, and adding up is `score + excluded.score`, so two servers that
  write one record at once never lose a write.
- A period's key comes from the schedule, so writes after the boundary land in the new period on
  every server, and `PeriodEnded` waits out a grace for a server whose clock is a little behind.
- `PeriodEnded` is claimed in the database with one conditional update, on top of the
  scheduler's `on_one_runner()`, so it isn't sent twice when the cache isn't shared, and no
  cache lock is needed (Laravel Rust's database cache lock deadlocks on MySQL).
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
