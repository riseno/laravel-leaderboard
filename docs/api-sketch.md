# API sketch

**This is the design from before the code, not the API as shipped.** The README and `docs/api.md`
describe what shipped, and they win wherever they differ: every answer of the routes is wrapped in
`data`, out-of-range numbers in a route's query string clamp, a keep-best submission that isn't
better leaves `updated_at`, and after the security review a subscore has bounds of its own
(`subscore_min`, `subscore_max`), a total that would add up past `i64` is refused, and with
`organization` both score routes refuse to write when no organization is current. After the dogfood
test, `.tokens::<G>()` adds the routes for bearer-token game clients in the `api` group,
`.middleware(..)` puts route middleware in front of the routes, the top is in no group,
`Standing::to_json` renders standings, a subscore out of bounds is `SubscoreOutOfRange`, and with
`organization` the servers' route takes and the reads name only members. Written as the owner's
rule 1 asks, it shows the public API on one
screen, the concepts it has and the ones it leaves out, and why. `✓` marks what the foundation
built; steps 2 to 4 built the rest, each named on its section.

## The whole package in one screen

```rust,ignore
use laravel_leaderboard::prelude::*;

// Setup: src/app.rs and src/models/user.rs
providers.add(
    LeaderboardServiceProvider::new()
        .board(Leaderboard::define("weekly-kills").resets("0 0 * * MON").winners(3))   // descending, keep best
        .board(Leaderboard::define("speedrun").ascending().min(1_000).authoritative())  // fastest first, servers only
        .board(Leaderboard::define("xp").increment())                                   // adds up, never resets
        .routes::<User>(),                                                               // optional HTTP routes
);
impl HasScores for User {}

// Write: the common case is one line, and every write is one upsert
Leaderboard::of("weekly-kills").submit(&user, 120).await?;
Leaderboard::of("speedrun").submit(&user, 93_512).subscore(3).metadata(json!({ "map": "dust" })).await?;

// Read
let board = Leaderboard::of("weekly-kills");
board.top(10).await?;                                   // Vec<Standing>: rank, record
board.top(10).page(2).await?;                           // ranks 11 to 20
board.rank_of(&user).await?;                            // Option<Standing>
board.around(&user, 5).await?;                          // up to 5 above and 5 below, and the player
board.only::<User>(friend_ids).top(50).await?;          // ranked among the ids the app gives

// Seasons: past periods stay in the table
board.previous().top(10).await?;                        // last week's
board.period("2026-12-07T00:00Z").rank_of(&user).await?;
board.periods().limit(10).get().await?;                 // Vec<LeaderboardPeriod>, newest first
board.next_reset().await?;                              // Some(2026-12-21T00:00:00Z)
// PeriodEnded { board, period, winners } once the period is over: pay prizes from it
// leaderboard:end-periods every minute on one server; leaderboard:prune daily

// Tests
laravel_leaderboard::testing::assert_score(&user, "weekly-kills", 120).await;
laravel_leaderboard::testing::assert_rank(&user, "weekly-kills", 1).await;
```

## Concepts, and only these

| Concept | What it is |
| --- | --- |
| `HasScores` | A trait for the models that hold scores (users, teams, clans), as laravel-rewards' `HasPoints` |
| `Leaderboard` | The facade and the handle: `define` a board, then `of(name)` reads and writes it |
| `Board` | A board's definition: its sort, write mode, reset schedule, bounds, winners and how long it keeps periods |
| `Sort` | `Descending` (highest first, the default) or `Ascending` (lowest first, as for times) |
| `WriteMode` | `KeepBest` (the default), `KeepLatest`, `Increment`, `Decrement` |
| `Record` | A model: one owner's score on one board in one period, with its subscore, metadata and when it was reached |
| `Standing` | A record and its rank |
| `Submitted` | What a write gives back: the record as the board keeps it, and whether this write changed it |
| `LeaderboardPeriod` | A model: one period of one board, with its start and end, and when `PeriodEnded` went out |
| `PeriodEnded` | The event once a period is over, with its top N, for prizes |
| `LeaderboardConfig` | The settings, from `LEADERBOARD_*` variables |

## Names, and why

- **`Leaderboard::define(name)` and `Leaderboard::of(name)`**: the owner's lines. `define` builds a
  `Board` for the provider, `of` is a cheap handle (a name, no I/O), so the common case is one
  line. An unknown name fails when the handle is awaited, with `UnknownBoard`.
- **`submit`**: Nakama's and Steam's word. One method whatever the write mode: the board decides
  whether a submission is kept as the best, the latest, or added up.
- **`top`, `rank_of`, `around`, `only`**: the scope's words. `only` narrows a board to the owners
  the app names, such as a friends list, and the ranks are then among them.
- **`previous`, `period`, `periods`, `next_reset`**: a board's past is its periods (the owner's
  word; a game may call them seasons). `next_reset` is Nakama's.
- **`winners(n)`**: how many of the top a `PeriodEnded` carries, 10 unless it's set.
- **`authoritative`**: Nakama's word for a board only the server writes.
- **`Standing`**, not `Entry`: Steam's and PlayFab's "entry" reads as the row, and the row is the
  `Record` (Nakama's word).

## Every public item

### Setup (foundation)

```rust,ignore
LeaderboardServiceProvider::new() -> Self                                      // ✓
    .board(Board) -> Self                                                      // ✓ boot refuses two of one name
    .routes::<M: HasScores>() -> Self                                          // ✓ registers steps 2 and 4's routes for M

Leaderboard::define(name: impl Into<String>) -> Board                          // ✓
Board .descending() .ascending()                                               // ✓ Sort; default Descending
      .keep_best() .keep_latest() .increment() .decrement()                    // ✓ WriteMode; default KeepBest
      .resets(cron: impl Into<String>) .never_resets()                         // ✓ default never; UTC
      .min(i64) .max(i64)                                                      // ✓ inclusive bounds on each submission
      .authoritative()                                                         // ✓ players can't write it over HTTP
      .winners(u32)                                                            // ✓ default 10, 1 to 1,000
      .keep_periods(u32)                                                       // ✓ default: keep every period

impl HasScores for User {}                                                     // ✓ Key: u64 or i64
```

Boot refuses, with an error that names the board and the setting to fix:

- a name that isn't 1 to 64 of `a-z`, `0-9`, `-`, `_` and `.` (it's in URLs and keys);
- two boards of one name;
- a `min` above its `max`;
- a cron that doesn't parse, or that never fires (`0 0 30 2 *`);
- `winners` of 0 or above 1,000, `keep_periods(0)`;
- a `LEADERBOARD_*` setting out of range.

`resets(cron)` takes five fields, minute to day of the week, in UTC, as Laravel's scheduler reads
them: `0 0 * * MON` weekly at Monday midnight, `0 0 * * *` daily, `0 0 1 * *` monthly. A day of the
month and a day of the week together fire on either, as cron does.

### Settings (`LeaderboardConfig`, ✓)

| Variable | Default | What it sets |
| --- | --- | --- |
| `LEADERBOARD_PATH` | `/leaderboards` | Where `.routes::<M>()` puts the routes |
| `LEADERBOARD_SERVER_KEYS` | none | The keys game servers send as a bearer token to `POST {path}/{board}/scores`, comma-separated so a key can be rotated, each 32 characters or more (owner's decision 1); the route answers `401` to every request while it's empty |
| `LEADERBOARD_SERVER_SUBMITS_PER_MINUTE` | `600` | Submissions a server key may make each minute |
| `LEADERBOARD_PLAYER_SUBMITS_PER_MINUTE` | `10` | Submissions a player may make each minute through `POST {path}/{board}/me` |
| `LEADERBOARD_END_GRACE_SECONDS` | `60` | How long after a period ends `PeriodEnded` waits for late writes: 0 to 3,600 |

`Debug` never shows the server keys.

### Owners (foundation, ✓)

```rust,ignore
pub trait HasScores: Model<Key: OwnerKey> {
    /// The name the routes show, such as the user's name; `None` shows none.
    fn leaderboard_name(&self) -> Option<String> { None }
}
pub trait OwnerKey: Copy + Send + Sync + 'static + Sealed { fn to_i64(self) -> i64; }   // i64, u64
record.owner::<M>() -> Option<M>                        // None for another model's record, or a deleted model
Standing::owners::<M>(&[Standing]) -> HashMap<i64, M>   // one query for a page of standings (step 2)
```

An owner is a model's table and key, as in laravel-rewards and laravel-organization: a `User`, a
`Team`, a `Clan`. One board can rank several kinds of owner, each its own.

### Writing (foundation, ✓)

```rust,ignore
Leaderboard::of(name) -> Leaderboard                                           // ✓ Clone, no I/O
leaderboard.submit(&M, score: i64) -> PendingSubmit                            // ✓
PendingSubmit .subscore(i64) .metadata(serde_json::Value)                      // ✓ awaits to Submitted
Submitted { record: Record, changed: bool }                                    // ✓
```

- A submission goes to the board's current period, from the schedule and the app's clock: the
  period whose start is the last time the cron fired. It is **one upsert** on
  `(organization_id, board, period, owner_type, owner_id)`, never a read then a write, so servers
  that write the same record at once never lose a write:
  - `KeepBest`: the record takes the submission's score, subscore and metadata, and the time,
    only if it's better: a higher score on a descending board (lower on an ascending one), or
    the same score and a better subscore. A tie keeps the record that reached it first.
  - `KeepLatest`: the record is the submission.
  - `Increment` and `Decrement`: the score and the subscore add the submission's (or take it
    off), and the metadata is the submission's.
- `changed` is whether this write changed the record: always for `KeepLatest`, `Increment` and
  `Decrement`, and for `KeepBest` when it was a new best (or the first). The record is read back
  in the upsert's transaction, which holds the row's lock, so it's this write's result.
- The bounds apply to each submission's score, the amount for `Increment` and `Decrement`:
  `ScoreOutOfRange` outside them, and nothing is written.
- `metadata` is any JSON up to 4 KB serialized (`Invalid` above), `{}` without one. It's the
  metadata of the submission that last changed the record.
- `subscore` is 0 without one. It sorts the same way as the score.
- A handle for a past period (`previous()`, `period(..)`) refuses a submission with `Invalid`,
  as scores go to the current period; `only(..)` doesn't change where a submission goes.

```rust,ignore
Record fields: id, organization_id, board, period, owner_type, owner_id, score, subscore,      // ✓
               metadata: serde_json::Value, reached_at: Timestamp, created_at, updated_at
Sort::{Descending, Ascending}                                                                  // ✓
WriteMode::{KeepBest, KeepLatest, Increment, Decrement}                                        // ✓
```

### Reading and ranks (step 2)

```rust,ignore
leaderboard.top(n: u32) -> PendingTop                    // n of 1 to 1,000, else Invalid
PendingTop .page(u32)                                    // from 1; awaits to Vec<Standing>, best first
leaderboard.rank_of(&M) -> Option<Standing>              // None without a record in the period
leaderboard.around(&M, n: u32) -> Vec<Standing>          // n of 0 to 100; empty without a record
leaderboard.only::<M: HasScores>(ids: impl IntoIterator<Item = M::Key>) -> Leaderboard   // up to 1,000 ids
leaderboard.count() -> u64                               // records in the period (and the only(..) set)
Standing { rank: u64, record: Record }                   // ✓ the type; Serialize flattens the record
Standing::owners::<M>(&[Standing]) -> HashMap<i64, M>    // keyed by owner_id
```

- **The order is total**: score, then subscore (both in the board's `Sort`), then `reached_at`
  (earliest first), then `id`. So no two records share a rank, and `top`, `rank_of` and `around`
  agree on every rank. `ranking::ordered(..)` and `ranking::better(..)` (foundation, ✓,
  crate-internal) are that order, for steps 2 and 3 alike.
- `rank_of` is 1 + the count of better records, an indexed count on
  `(organization_id, board, period, score, subscore, reached_at, id)`. Fine up to a few hundred
  thousand records a period.
- `around(&player, n)` is a window of up to `2n + 1` records holding the player: `n` above and
  `n` below where there are, filled from the other side near the top or the bottom, as Nakama's
  haystack is.
- `only::<User>(ids)` narrows every read of the handle to those owners, of `M`'s kind: `top`,
  `rank_of` and `around` rank among them. The app supplies the ids, such as a friends list.

### Seasons (step 3)

```rust,ignore
leaderboard.previous() -> Leaderboard                    // the period before the current one
leaderboard.period(key: impl Into<String>) -> Leaderboard   // any period by its key
leaderboard.periods() -> db::Builder<LeaderboardPeriod>  // newest first; needs no await to build
leaderboard.next_reset() -> Option<Timestamp>            // None for a board that never resets
LeaderboardPeriod fields: id, organization_id, board, period, starts_at, ends_at,           // ✓
                          announced_at, attempts, locked_until, last_error, created_at, updated_at
```

- **A period's key comes from the schedule**: its start in UTC as `2026-12-14T00:00Z`, which sorts
  as the periods do; `all` for a board that never resets. So every server writes into the same
  period with no coordination, and writes after the boundary land in the new period by
  themselves.
- **The period's row** is written by the first submission of the period on each server
  (`insert_or_ignore`, foundation ✓), so `periods()` lists every period that has a record, and
  the end task finds them.
- **`PeriodEnded`**: `leaderboard:end-periods`, every minute with `on_one_runner()`, takes each
  period whose `ends_at` is `LEADERBOARD_END_GRACE_SECONDS` past, claims it with a lease (one
  conditional `UPDATE` on `announced_at IS NULL` and `locked_until`, so only one server wins,
  whatever the scheduler's lock did), dispatches `PeriodEnded` with its top `winners`, and then
  sets `announced_at`. A listener's error leaves it unannounced, and it's retried after the lease
  (60 s, doubling to 32 minutes). So it's **at least once**: only a crash after the listeners ran
  and before `announced_at` was written sends it again, which is why it carries a key.
- **`leaderboard:prune`**, daily with `on_one_runner()`: for each board with `keep_periods(n)`,
  deletes the records and the row of each announced period older than the newest `n`, 1,000
  records a statement. A period not yet announced is never pruned.

### Events (step 3; the type is the foundation's, ✓)

| Event | Fields | When |
| --- | --- | --- |
| `PeriodEnded` | `board: String`, `period: LeaderboardPeriod`, `winners: Vec<Standing>`, `organization_id: i64` | once a period is over, at least once |

`event.key(&standing)` is `leaderboard:{organization}:{board}:{period}:{owner_type}:{owner_id}`,
for laravel-rewards' `.key(..)` or any once-only store: a prize paid twice is refused there.

```rust,ignore
#[listener]
async fn pay_prizes(event: Event<PeriodEnded>) -> laravel::Result<()> {
    for winner in &event.winners {
        if let Some(user) = winner.record.owner::<User>().await? {
            Rewards::award(&user, 1_000 / winner.rank as i64).for_("weekly-kills").key(event.key(winner)).await?;
        }
    }
    Ok(())
}
```

### HTTP routes (`.routes::<M>()`; reads step 2, writes step 4)

| Route | Who | What |
| --- | --- | --- |
| `GET {path}/{board}?page=1&per_page=25&period=` | anyone | the top, a page at a time (`per_page` 1 to 100) |
| `GET {path}/{board}/me?period=` | the signed-in player | the player's standing; `404 not_ranked` without one |
| `GET {path}/{board}/around-me?n=5&period=` | the signed-in player | the players around them |
| `POST {path}/{board}/me` | the signed-in player | `{score, subscore?, metadata?}`; `403 authoritative_board` on an authoritative board (owner's decision 2); `LEADERBOARD_PLAYER_SUBMITS_PER_MINUTE` per player |
| `POST {path}/{board}/scores` | a game server | `{player, score, subscore?, metadata?}`, `Authorization: Bearer <a LEADERBOARD_SERVER_KEYS key>`, compared in constant time; `401 unknown_server_key` otherwise; `LEADERBOARD_SERVER_SUBMITS_PER_MINUTE` per key |

- `period` is `previous` or a period's key; without it, the current period.
- A standing in JSON: `{"rank", "owner_id", "name", "score", "subscore", "metadata", "reached_at"}`,
  `name` from `HasScores::leaderboard_name`, the page's owners loaded in one query.
- The signed-in player is the app's authenticated `M`, through its own guard; a request without
  one gets `401`. A game client with a bearer token needs the app's guard for it (Laravel Rust
  Laravel Rust has no Sanctum; the README has a recipe).
- The submit routes answer `{"record": .., "changed": bool, "rank": u64}`.
- A refusal is the package's JSON error body, as every error is.
- The owner chose both submit routes on 2026-12-19: server keys from `LEADERBOARD_SERVER_KEYS` as
  a bearer token, compared in constant time and rate-limited per key (decision 1), and a route for
  the signed-in player on boards that aren't authoritative, bounded and rate-limited (decision 2).

### Testing (step 4)

```rust,ignore
laravel_leaderboard::testing::assert_score(&M, board, score).await;    // the current period's record has that score
laravel_leaderboard::testing::assert_rank(&M, board, rank).await;
laravel_leaderboard::testing::assert_not_ranked(&M, board).await;
laravel_leaderboard::testing::end_periods().await;                     // runs leaderboard:end-periods now, past the grace
```

They read the test's database, so they work with `laravel::event::fake()`.

### Organizations (feature `organization`, foundation ✓)

Records and periods belong to the current laravel-organization `Organization`, `0` outside one, so
each organization has boards of its own: its own records, ranks and seasons, with the app's board
definitions. `PeriodEnded` fires once per organization and period, and its listeners run in that
organization. With the feature, laravel-organization's guard refuses an app's own unscoped read of
the tables.

### Errors (foundation, ✓)

`Error`, with `LeaderboardError` on `laravel::Error` (`error.is_unknown_board()` and one `is_*`
for each), `Error::from_laravel(&error)`, `error.message()` for the player, and `error.code()` for
a client. A JSON request gets `{"message", "error", ..fields}`.

| Variant | Status | Code |
| --- | --- | --- |
| `UnknownBoard { board }` | 404 | `unknown_board` |
| `ScoreOutOfRange { score, min, max }` | 422 | `score_out_of_range` |
| `AuthoritativeBoard { board }` | 403 | `authoritative_board` |
| `NotRanked` | 404 | `not_ranked` |
| `UnknownServerKey` | 401 | `unknown_server_key` |
| `Invalid { reason, message }` | 422 | `invalid_leaderboard_input` |
| `Config { setting, message }` | 500 | `leaderboard_misconfigured` |

## Race-free on any number of servers

- **A write is one statement.** `KeepBest` is a `CASE` in the upsert's `UPDATE`: the record's
  columns take the submission's only when it's better, read from the row the database has
  locked. MySQL applies `ON DUPLICATE KEY UPDATE`'s assignments left to right, each seeing the
  ones before it, so the score is set last and its `CASE` reads the score alone. `Increment` is
  `score = score + excluded.score`.
- **Two servers can't make two records**: the unique index on
  `(organization_id, board, period, owner_type, owner_id)` makes the second insert the update.
- **A period's key comes from the schedule**, so writes after the boundary go to the new period
  on every server, and `PeriodEnded` waits out `LEADERBOARD_END_GRACE_SECONDS` for a write that
  computed its period just before the boundary.
- **`PeriodEnded` is claimed in the database**: `on_one_runner()` keeps the other servers from
  running the task in the same minute, and the lease is one conditional `UPDATE`, so a second
  server or a cache store that isn't shared can't send it twice. It doesn't use a cache lock,
  which deadlocks on MySQL in Laravel Rust 0.3.0 and 0.4.0.
- The tests race many servers on one record and one rollover on SQLite, PostgreSQL 16 and
  MySQL 8.4.

## Not in the API, on purpose

- **A Redis sorted-set copy** for boards of millions: database only in 0.1 (the owner's choice).
- **Tournaments, tiers and buckets, multi-column sort, built-in friends**: later passes. Friends
  are the app's: `only::<User>(ids)`.
- **laravel-game-server's `MatchCompleted` listener**: a `game-server` feature in a 0.1.x, once
  that crate is out. Nothing in 0.1 depends on it.
- **A timezone for the reset**: crons are UTC, as Laravel's scheduler reads them.
- **Writing into a past period**: scores go to the current one.
- **Deleting one player's record**: `Record::query()` is the app's, as any model's.
