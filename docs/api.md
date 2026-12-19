# laravel-leaderboard reference

The [README](../README.md) is the guide; this is the lookup. Every item here has a doc comment with
an example: `cargo doc --open --all-features --features laravel/database-sqlite`. Pass 1 is in
progress: _step N_ marks what a later step builds; the rest works.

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
`OwnerKey`, `PendingSubmit` and `PendingTop` are at the crate's root.

## Setup

```rust,ignore
LeaderboardServiceProvider::new()            // migrations, boards, commands, error rendering, the boot check
    .board(Board)                            // boot refuses two of one name
    .routes::<M: HasScores>()                // the HTTP routes, with M as the player

Leaderboard::define(name) -> Board
```

| `Board` method | Default | What it does |
| --- | --- | --- |
| `.descending()` / `.ascending()` | descending | Highest first, or lowest first (a time); the subscore sorts the same way |
| `.keep_best()` / `.keep_latest()` / `.increment()` / `.decrement()` | keep best | What a submission does to the record: [Writing](#writing) |
| `.resets(cron)` / `.never_resets()` | never | A new period each time the five-field cron fires, in UTC; a day of the month and a day of the week together fire on either |
| `.min(i64)` / `.max(i64)` | none | Inclusive bounds on each submission's score, the amount when it adds up |
| `.authoritative()` | off | Players can't submit to it over HTTP (`403`) |
| `.winners(u32)` | 10 | How many of the top `PeriodEnded` carries: 1 to 1,000 |
| `.keep_periods(u32)` | every period | How many periods `leaderboard:prune` keeps: 1 or more |

Boot refuses, naming the board and what to fix: a name that isn't 1 to 64 of `a-z`, `0-9`, `-`,
`_` and `.`; two boards of one name; `min` above `max`; a cron that doesn't parse or never fires;
`winners` out of range; `keep_periods(0)`; a setting out of range.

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
Standing::owners::<M>(&[Standing]) -> HashMap<i64, M>       // step 2: one query, by owner_id
```

A record's owner is the model's table (`owner_type`) and key (`owner_id`), so one board can rank
users and teams, each as its own.

## Writing

```rust,ignore
Leaderboard::of(name) -> Leaderboard                         // a name and a period; no I/O
leaderboard.submit(&M, score: i64) -> PendingSubmit
PendingSubmit .subscore(i64) .metadata(serde_json::Value)    // awaits to Submitted
Submitted { record: Record, changed: bool }
```

| `WriteMode` | The record after a submission | `changed` |
| --- | --- | --- |
| `KeepBest` | The submission's score, subscore, metadata and time if it's better: a better score, or the same score and a better subscore, in the board's sort; else unchanged | when it was better, or the first |
| `KeepLatest` | The submission | always |
| `Increment` | The score and the subscore plus the submission's; its metadata and time | always |
| `Decrement` | The score and the subscore less the submission's; its metadata and time | always |

- The submission goes to the board's current period, by its schedule and the app's clock.
- It is one upsert in a transaction that reads the record back while it holds the row's lock.
- Refused, writing nothing: a score outside the bounds (`ScoreOutOfRange`); metadata over 4,096
  bytes of JSON, a handle of a past period, or `i64::MIN` on a board that decrements (`Invalid`);
  an unknown board (`UnknownBoard`).
- `metadata` is `{}` without one; `subscore` is 0.

## Reading

_Step 2._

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
earliest first, then `id`. A rank is 1 + the count of the better records.

## Seasons

```rust,ignore
leaderboard.previous() -> Leaderboard            // the period before; a board that never resets has none
leaderboard.period(key) -> Leaderboard           // any period by its key
leaderboard.periods() -> db::Builder<LeaderboardPeriod>   // step 3: newest first
leaderboard.next_reset() -> Option<Timestamp>    // step 3: None for a board that never resets
```

A period's key is its start in UTC, `2026-12-14T00:00Z`, or `all` for a board that never resets.
The period's first submission on each server writes its `leaderboard_periods` row.

## Events

| Event | Fields | When |
| --- | --- | --- |
| `PeriodEnded` | `board`, `period: LeaderboardPeriod`, `winners: Vec<Standing>`, `organization_id` | _step 3_: once a period's end is `LEADERBOARD_END_GRACE_SECONDS` past, at least once |

`event.key(&winner)` is `leaderboard:{organization}:{board}:{period}:{owner_type}:{owner_id}`, the
key to pay a prize once with.

## Commands

_Step 3._ Registered and scheduled by the provider, each with `on_one_runner()`.

| Command | When | What it does |
| --- | --- | --- |
| `leaderboard:end-periods` | every minute | Claims each ended period with a lease, sends `PeriodEnded`, marks it announced; a listener's error retries with a backoff |
| `leaderboard:prune` | daily | Deletes the announced periods older than a board's `keep_periods(n)`, with their records |

## HTTP routes

_Steps 2 and 4._ With `.routes::<M>()`, under `LEADERBOARD_PATH`.

| Route | Who | Answers |
| --- | --- | --- |
| `GET {path}/{board}?page=&per_page=&period=` | anyone | a page of the top; `per_page` 1 to 100 |
| `GET {path}/{board}/me?period=` | the signed-in `M` | the player's standing; `404 not_ranked` without one |
| `GET {path}/{board}/around-me?n=&period=` | the signed-in `M` | the players around them; `n` 0 to 100 |
| `POST {path}/{board}/me` | the signed-in `M` | `{score, subscore?, metadata?}`; `403 authoritative_board` on an authoritative board |
| `POST {path}/{board}/scores` | a game server | `{player, score, subscore?, metadata?}` with `Authorization: Bearer <key>`; `401 unknown_server_key` |

`period` is `previous` or a key. A standing is `{rank, owner_id, name, score, subscore, metadata,
reached_at}`; a submission answers `{record, changed, rank}`. The submissions are limited to
`LEADERBOARD_PLAYER_SUBMITS_PER_MINUTE` per player and `LEADERBOARD_SERVER_SUBMITS_PER_MINUTE`
per key.

## Testing your app

_Step 4._ `laravel_leaderboard::testing`:

```rust,ignore
assert_score(&M, board, score)      // the current period's record has that score
assert_rank(&M, board, rank)
assert_not_ranked(&M, board)
end_periods()                       // runs leaderboard:end-periods now, past the grace
```

## Organizations

With `organization`, records and periods belong to the current laravel-organization
`Organization` (`0` outside one), each with its own records, ranks and seasons. Both models are
`#[belongs_to_organization]`, so the guard refuses an app's own unscoped read: use
`Record::scoped()` and `LeaderboardPeriod::scoped()`. The package's upserts name their
organization and pass the guard's opt-out, as their unique keys start with `organization_id`.

## Errors

`Error`, inside the `laravel::Error` the calls return. `Error::from_laravel(&error)` gets it back;
`message()` is for the player, `code()` for a client, and `Display` for the developer.

| Variant | Status | Code and check | When |
| --- | --- | --- | --- |
| `UnknownBoard { board }` | 404 | `unknown_board`, `is_unknown_board` | no board has the name |
| `ScoreOutOfRange { score, min, max }` | 422 | `score_out_of_range`, `is_score_out_of_range` | a submission outside the bounds |
| `AuthoritativeBoard { board }` | 403 | `authoritative_board`, `is_authoritative_board` | a player submits to an authoritative board |
| `NotRanked` | 404 | `not_ranked`, `is_not_ranked` | the `me` route without a record |
| `UnknownServerKey` | 401 | `unknown_server_key`, `is_unknown_server_key` | the servers' route without a valid key |
| `Invalid { reason, message }` | 422 | `invalid_leaderboard_input`, `is_invalid_leaderboard_input` | an argument the call can't take |
| `Config { setting, message }` | 500 | `leaderboard_misconfigured`, `is_leaderboard_misconfigured` | a setting or board that can't work |

A JSON request refused with a 4xx gets `{"message": .., "error": .., ..fields}`.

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
| `created_at`, `updated_at` | timestamp | |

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
