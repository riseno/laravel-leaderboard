# laravel-leaderboard reference

The [README](../README.md) is the guide; this is the lookup. Every item here has a doc comment with
an example: `cargo doc --open --all-features --features laravel/database-sqlite`.

- [The prelude](#the-prelude)
- [Setup](#setup)
- [Settings](#settings)
- [Owners](#owners)
- [Writing](#writing)
- [Reading](#reading)
- [Seasons](#seasons)
- [Events](#events)
- [Commands](#commands)
- [HTTP routes](#http-routes)
- [Testing your app](#testing-your-app)
- [Organizations](#organizations) (`organization`)
- [Errors](#errors)
- [Tables](#tables)

## The prelude

`use laravel_leaderboard::prelude::*;` brings `Leaderboard`, `Board`, `Sort`, `WriteMode`,
`HasScores`, `Record`, `Standing`, `Submitted`, `LeaderboardPeriod`, `PeriodEnded`,
`LeaderboardServiceProvider`, `LeaderboardConfig`, `Error` and the `LeaderboardError` checks.
`OwnerKey`, `PendingSubmit` and `PendingTop` are at the crate's root, and with `organization`
`migrations()`.

## Setup

```rust,ignore
LeaderboardServiceProvider::new()            // migrations, boards, commands, error rendering, the boot check
    .board(Board)                            // boot refuses two of one name
    .routes::<M: HasScores + Authenticatable>()   // the HTTP routes, with the signed-in M as the player
    .tokens::<G: RequestGuard>()             // the top and the player's routes again for G's users, in the api group
    .middleware(impl IntoMiddleware)         // in front of the top and the player's routes, not the servers'

Leaderboard::define(name) -> Board
```

With `organization`, `.routes::<M>()`'s `M` and `.tokens::<G>()`'s `G::User` are laravel-organization's
`HasOrganizations` too.

| `Board` method | Default | What it does |
| --- | --- | --- |
| `.descending()` / `.ascending()` | descending | Highest first, or lowest first (a time); the subscore sorts the same way |
| `.keep_best()` / `.keep_latest()` / `.increment()` / `.decrement()` | keep best | What a submission does to the record: [Writing](#writing) |
| `.resets(cron)` / `.never_resets()` | never | A new period each time the five-field cron fires, in UTC; a day of the month and a day of the week together fire on either |
| `.min(i64)` / `.max(i64)` | none | Inclusive bounds on each submission's score, the amount when it adds up |
| `.subscore_min(i64)` / `.subscore_max(i64)` | none | The same for its subscore |
| `.authoritative()` | off | Players can't submit to it over HTTP (`403`) |
| `.winners(u32)` | 10 | How many of the top `PeriodEnded` carries: 1 to 1,000 |
| `.keep_periods(u32)` | every period | How many periods `leaderboard:prune` keeps: 1 or more |

Boot refuses, naming the board and what to fix: a name that isn't 1 to 64 of `a-z`, `0-9`, `-`, `_`
and `.`; two boards of one name; `min` above `max`, or `subscore_min` above `subscore_max`; a cron
that doesn't parse or never fires; `winners` out of range; `keep_periods(0)`; a setting out of
range.

## Settings

`LeaderboardConfig`, from these variables; change it in code with
`config.section_mut::<LeaderboardConfig>()`.

| Variable | Field | Default | What it sets |
| --- | --- | --- | --- |
| `LEADERBOARD_PATH` | `path` | `/leaderboards` | Where the routes are: starts with `/` and doesn't end with one |
| `LEADERBOARD_SERVER_KEYS` | `server_keys` | none | Game servers' bearer tokens, comma-separated, each 32 characters or more; none refuses every server request |
| `LEADERBOARD_SERVER_SUBMITS_PER_MINUTE` | `server_submits_per_minute` | `600` | Per server key: 1 or more |
| `LEADERBOARD_PLAYER_SUBMITS_PER_MINUTE` | `player_submits_per_minute` | `10` | Per player, through the routes: 1 or more |
| `LEADERBOARD_END_GRACE_SECONDS` | `end_grace` | `60` | How long after a period's end `PeriodEnded` waits for late writes: 0 to 3,600 |

`Debug` shows how many server keys there are, never a key.

## Owners

```rust,ignore
pub trait HasScores: Model<Key: OwnerKey> {
    fn leaderboard_name(&self) -> Option<String> { None }   // what the routes show
}
OwnerKey: i64, u64                                          // sealed; .to_i64()
record.owner::<M>() -> Option<M>                            // None for another kind of owner, or a deleted one
Standing::owners::<M>(&[Standing]) -> HashMap<i64, M>       // one query, by owner_id
Standing::to_json::<M>(&[Standing]) -> serde_json::Value    // as the routes show them, names from owners
```

A record's owner is the model's table (`owner_type`) and key (`owner_id`), so one board can rank
users and teams, each as its own. The owners are read from the central database, with
laravel-organization's `DatabasePerOrganization` too.

## Writing

```rust,ignore
Leaderboard::of(name) -> Leaderboard                         // a name and a period; no I/O
leaderboard.submit(&M, score: i64) -> PendingSubmit
leaderboard.submit_for::<M>(key: M::Key, score: i64) -> PendingSubmit   // by key, the model not read
PendingSubmit .subscore(i64) .metadata(serde_json::Value)    // awaits to Submitted
PendingSubmit .once(key)                                     // once per owner, board and key
Submitted { record: Record, changed: bool }
```

| `WriteMode` | The record after a submission | `changed` |
| --- | --- | --- |
| `KeepBest` | The submission's score, subscore, metadata and time if it's better: a better score, or the same score and a better subscore, in the board's sort; else unchanged, `updated_at` too | when it was better, or the first |
| `KeepLatest` | The submission | always |
| `Increment` | The score and the subscore plus the submission's; its metadata and time | always |
| `Decrement` | The score and the subscore less the submission's; its metadata and time | always |

- The submission goes to the board's current period, by its schedule and the app's clock.
- It is one upsert in a transaction that reads the record back while it holds the row's lock.
- Refused, writing nothing: a score outside the bounds (`ScoreOutOfRange`); a subscore outside
  its bounds (`SubscoreOutOfRange`); metadata over 4,096 bytes of JSON, a handle of a past period,
  `i64::MIN` on a board that decrements, a total that would add up past `i64` (`Invalid`,
  naming the limit), or a `once` key that's empty, over 128 characters or has a control
  character (`Invalid`); an unknown board (`UnknownBoard`).
- `metadata` is `{}` without one; `subscore` is 0.
- `.once(key)`: the key is written with the record, in its transaction, so a second submission
  with it for the same owner on the same board writes nothing and answers the record the first
  left (in its period, after a reset too), `changed: false`. `leaderboard:prune` forgets a key
  30 days after it was written, or with its period.
- `submit_for::<M>(key, ..)` is `submit` for the `M` whose key is `key`, as `only::<M>(ids)`
  takes keys; nothing checks a row has it.

## Reading

```rust,ignore
leaderboard.top(n: u32) -> PendingTop            // 1 to 1,000
PendingTop .page(u32)                            // from 1; awaits to Vec<Standing>, best first
leaderboard.rank_of(&M) -> Option<Standing>
leaderboard.around(&M, n: u32) -> Vec<Standing>  // 0 to 100: up to 2n + 1, filled from the other side at the ends
leaderboard.only::<M>(ids) -> Leaderboard        // up to 1,000 ids; ranks among them
leaderboard.count() -> u64
Standing { rank: u64, record: Record }           // JSON: the record's fields beside rank
```

The order is total: the score, then the subscore (both in the board's sort), then `reached_at`,
earliest first, then `id`. A rank is 1 + the count of the better records, the record's own row
left out. `top(n)` out of 1 to 1,000, `page(0)`, `around` past 100 and `only` past 1,000 ids are
`Invalid`. `around` reads its window in one statement, so it holds the owner while other servers
write; when their writes move the owner more than 10 places between its count and its read five
times running, it fails with an error that says to read again.

## Seasons

```rust,ignore
leaderboard.previous() -> Leaderboard            // the period before; a board that never resets has none
leaderboard.period(key) -> Leaderboard           // any period by its key
leaderboard.periods() -> db::Builder<LeaderboardPeriod>   // newest first, in the organization
leaderboard.next_reset() -> Option<Timestamp>    // None for a board that never resets
```

A period's key is its start in UTC, `2026-12-14T00:00Z`, or `all` for a board that never resets.
The period's first submission on each server writes its `leaderboard_periods` row.

## Events

| Event | Fields | When |
| --- | --- | --- |
| `PeriodEnded` | `board`, `period: LeaderboardPeriod`, `winners: Vec<Standing>`, `organization_id` | once a period's end is `LEADERBOARD_END_GRACE_SECONDS` past, at least once, per organization |

`event.key(&winner)` is `leaderboard:{organization}:{board}:{period}:{owner_type}:{owner_id}`, the
key to pay a prize once with. `winners` are the top `winners(n)` as `top` ranks them;
`event.period` is the row as claimed, with `attempts` counting this try (1 the first time).

## Commands

Registered and scheduled by the provider, each with `on_one_runner()`.

| Command | When | What it does | Prints |
| --- | --- | --- | --- |
| `leaderboard:end-periods` | every minute | Claims each period whose end is the grace past with a 60-second lease, up to 100 a run, oldest first; sends `PeriodEnded`; marks it announced | `Periods ended: N.` |
| `leaderboard:prune` | daily | Deletes the announced periods older than a board's newest `keep_periods(n)`, in each organization, their records 1,000 a statement and their submission keys, then the row; then the submission keys 30 days old | `Periods pruned: N, with M records.` then `Submission keys pruned: K.` |

- A listener's error keeps the period unannounced, its error in `last_error` (one line, up to 1,000
  characters), and the period waits a backoff of 60 seconds doubling with each try, up to 32
  minutes. The run sends the rest, then fails (exit 1) naming each failed period.
- A period of a board that's no longer defined, or of an organization `Organization::find` doesn't
  find, is marked announced without an event, with a `warn!`.
- Neither touches a period that isn't announced, and the prune never deletes a board's `all`.

## HTTP routes

With `.routes::<M>()`, under `LEADERBOARD_PATH`. The player's routes are in the `web` group (the
app's session guard, CSRF on `POST`); the top and the servers' route are in none (no session, no
CSRF), and with `organization` the top is in `web`, for `IdentifyOrganization`. A refusal is JSON
when the request asks for it (`Accept: application/json`), an error page otherwise.
`.middleware(..)` goes in front of the top and the player's routes.

| Route | Who | Answers |
| --- | --- | --- |
| `GET {path}/{board}?page=&per_page=&period=` | anyone | `{data: [standing], page, per_page}`; `page` from 1 (1), `per_page` 1 to 100 (25) |
| `GET {path}/{board}/me?period=` | the signed-in `M` | `{data: standing}`; `404 not_ranked` without a record |
| `GET {path}/{board}/around-me?n=&period=` | the signed-in `M` | `{data: [standing]}`, `n` 0 to 100 (5); `{data: []}` without a record |
| `POST {path}/{board}/me` | the signed-in `M` | `{score, subscore?, metadata?}` to `{data: {record, changed, rank}}` |
| `POST {path}/{board}/scores` | a game server | `{player, score, subscore?, metadata?}`, `Authorization: Bearer <key>`, to `{data: {record, changed, rank}}` |

- `period` is `previous` or a key. A number out of range is its nearest bound, and one that isn't
  a number its default; the top echoes the `page` and `per_page` it used.
- A standing is `{rank, owner_id, name, score, subscore, metadata, reached_at}`, `name` from
  `leaderboard_name()` of the page's `M`s (one query), `null` for another kind of owner.
- `rank` in a submission's answer is the record's rank in its period.
- The player's `POST`, refused in order: `401`, `404 unknown_board`, `403 authoritative_board`, with
  `organization` a `500` when no organization is current, `429` past
  `LEADERBOARD_PLAYER_SUBMITS_PER_MINUTE` per player and board (with `Retry-After`), `422` for a
  body of the wrong type (`errors.<field>`), then `submit`'s refusals.
- The servers' `POST`, refused in order: `401 unknown_server_key` (a key compared whole, in
  constant time, with every key; one answer whatever's wrong), with `organization` a `500` when
  no organization is current, `429` past `LEADERBOARD_SERVER_SUBMITS_PER_MINUTE` per key (the
  limiter's key is the key's SHA-256), `422` for a body of the wrong type,
  `422 invalid_leaderboard_input` for a `player` that isn't an `M`'s key, or with `organization`
  a member of the current organization, then `submit`'s refusals (`404 unknown_board` first).
  It writes authoritative boards too. A server sends `Accept: application/json` for JSON
  refusals.
- The limits are counted in the app's cache store, which the servers must share
  (`CACHE_STORE=database` or `redis`; the default, `memory`, counts per server).
- The top is public: every standing's `owner_id`, `name` and `metadata` are anyone's to read.
- `name` with `organization`: only for members of the current organization; the servers' route
  refuses another organization's `player` as one no row has.

With `.tokens::<G>()`, again in the `api` group, under its prefix (`/api{path}`): no session, no
cookie, no CSRF token, every refusal JSON, each behind `Authenticate::via::<G>()` and then
`.middleware(..)`.

| Route | Who | Answers |
| --- | --- | --- |
| `GET /api{path}/{board}?page=&per_page=&period=` | a `G` user | as `GET {path}/{board}` |
| `GET /api{path}/{board}/me?period=` | a `G` user | as `GET {path}/{board}/me` |
| `GET /api{path}/{board}/around-me?n=&period=` | a `G` user | as `GET {path}/{board}/around-me` |
| `POST /api{path}/{board}/me` | a `G` user | as `POST {path}/{board}/me`, the same limit |

On the `web` routes, a game client with a bearer token needs the README's "Game clients with
tokens" middleware in place of `PreventRequestForgery`.

## Testing your app

`laravel_leaderboard::testing`, each awaited:

```rust,ignore
assert_score(&M, board, score)      // the current period's record has that score
assert_rank(&M, board, rank)
assert_not_ranked(&M, board)
PendingAssertion .in_organization(&Organization)   // with organization: as that organization
end_periods()                       // runs leaderboard:end-periods now, past the grace
```

The assertions read the current period in the current organization, or with `.in_organization(..)`
as that organization (`Organization::execute`, so its database too), and panic saying where the
test asked (`tests/players.rs:12:5: ..`) and what they found. `end_periods` panics with a
listener's error, and doesn't skip a backoff. Test a game client with `.token(..)` alone: the test
client's `acting_as` passes `Authenticate::via::<G>()` whatever `G` says.

## Organizations

With `organization`, records and periods belong to the current laravel-organization
`Organization` (`0` outside one), each with its own records, ranks and seasons. Both models are
`#[belongs_to_organization]`, so the guard refuses an app's own unscoped read: use
`Record::scoped()` and `LeaderboardPeriod::scoped()`. The package's upserts name their
organization and pass the guard's opt-out, as their unique keys start with `organization_id`.

- The routes write and read in the request's current organization: `.middleware(IdentifyOrganization)`.
  Both score routes refuse with a `500` when none is current, rather than writing outside one.
- `.routes::<M>()` needs `M: HasOrganizations`: the servers' route takes only a member of the
  current organization as `player` (else the `422` of a missing one), and the reads name only
  members (`name: null` otherwise), each checked with `is_member_of`.
- A server key isn't an organization's: the servers' route writes to whichever organization the
  app's middleware makes current, so that middleware takes it from the key, never from the
  request.
- `leaderboard:end-periods` runs each period as its organization (`Organization::execute`), so
  `PeriodEnded`'s listeners see it; the prune goes through every organization.
- With `DatabasePerOrganization`, give its `.migrations(..)` `laravel_leaderboard::migrations()`:
  each organization's records, periods and submission keys are in its database, and the owners
  are read from the central one. The central database lists every organization's periods (a
  submission writes its period's row there too): the end task opens only the databases of
  organizations with a period due, ends them there, then copies each period's lease and
  announcement onto the list, which drops a period whose organization or row is gone; the prune
  goes through each listed organization's database. A request's middleware that picks an
  organization runs the rest in `organization.execute(..)`: `make_current()` keeps the central
  database. Submissions outside any organization land in the central database and have no
  `PeriodEnded`.
- `.middleware(IdentifyOrganization::guests())` (laravel-organization 0.3) makes an organization
  current without a signed-in user, from the request's domain, subdomain, path or header, so
  guests can read the top; a request that names none is a `404`. It doesn't bind a server's key to
  an organization: the servers' route still needs middleware that takes it from the key.

## Errors

`Error`, inside the `laravel::Error` the calls return. `Error::from_laravel(&error)` gets it back;
`message()` is for the player, `code()` for a client, and `Display` for the developer.

| Variant | Status | Code and check | When |
| --- | --- | --- | --- |
| `UnknownBoard { board }` | 404 | `unknown_board`, `is_unknown_board` | no board has the name |
| `ScoreOutOfRange { score, min, max }` | 422 | `score_out_of_range`, `is_score_out_of_range` | a submission outside the bounds |
| `SubscoreOutOfRange { subscore, min, max }` | 422 | `subscore_out_of_range`, `is_subscore_out_of_range` | a subscore outside the subscore bounds |
| `AuthoritativeBoard { board }` | 403 | `authoritative_board`, `is_authoritative_board` | a player submits to an authoritative board |
| `NotRanked` | 404 | `not_ranked`, `is_not_ranked` | the `me` route without a record |
| `UnknownServerKey` | 401 | `unknown_server_key`, `is_unknown_server_key` | the servers' route without a valid key |
| `Invalid { reason, message }` | 422 | `invalid_leaderboard_input`, `is_invalid_leaderboard_input` | an argument the call can't take, such as a total past `i64` |
| `Config { setting, message }` | 500 | `leaderboard_misconfigured`, `is_leaderboard_misconfigured` | a setting or board that can't work |

A JSON request refused with a 4xx gets `{"message": .., "error": .., ..fields}`. A 5xx, a
`Config`, is Laravel's `Server Error` with no code: the developer's message goes to the log, and to
the error page with `APP_DEBUG`.

## Tables

`leaderboard_records`: one per owner, board and period.

| Column | Type | |
| --- | --- | --- |
| `id` | big integer | |
| `organization_id` | big integer | `0` outside an organization |
| `board` | string(64) | |
| `period` | string(32) | the period's key |
| `owner_type`, `owner_id` | string(64), big integer | the owning model's table and key |
| `score`, `subscore` | big integer | `subscore` 0 by default |
| `metadata` | JSON | `{}` without one |
| `reached_at` | timestamp(6) | when it reached its score |
| `created_at`, `updated_at` | timestamp | `updated_at`: the last write that changed it |

Unique `leaderboard_records_owner_unique` on `(organization_id, board, period, owner_type,
owner_id)`; `leaderboard_records_rank_index` on `(organization_id, board, period, score,
subscore, reached_at, id)`.

`leaderboard_periods`: one per board and period that has a record.

| Column | Type | |
| --- | --- | --- |
| `id`, `organization_id`, `board`, `period` | | as above |
| `starts_at`, `ends_at` | timestamp, nullable | `NULL` for a board that never resets |
| `announced_at` | timestamp, nullable | when `PeriodEnded` went out |
| `attempts`, `locked_until`, `last_error` | integer, timestamp, text | the end task's lease and retries |
| `created_at`, `updated_at` | timestamp | |

Unique `leaderboard_periods_unique` on `(organization_id, board, period)`;
`leaderboard_periods_due_index` on `(announced_at, ends_at)`.

`leaderboard_submission_keys`: one per owner, board and `.once(key)` key.

| Column | Type | |
| --- | --- | --- |
| `id`, `organization_id`, `board`, `owner_type`, `owner_id` | | as above |
| `submission_key` | string(128) | the key |
| `period` | string(32) | the period its submission went to |
| `created_at` | timestamp(6) | |

Unique `leaderboard_submission_keys_unique` on `(organization_id, board, owner_type, owner_id,
submission_key)`; `leaderboard_submission_keys_prune_index` on `(created_at)`. On MySQL, the
names, keys and periods of all three tables compare byte for byte (`utf8mb4_0900_bin`).
