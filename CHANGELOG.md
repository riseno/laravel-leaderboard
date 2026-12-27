# Changelog

## 0.3.0

Released on 2026-12-27, for `laravel-rust` 0.7.0 and, with the `organization` feature,
laravel-organization 0.6. 0.2 is for Laravel Rust 0.5.

- Builds on `laravel-rust =0.7.0`. Forced changes: none. No code changed and the public API and
  tables are the same as 0.2.0.

Upgrading: move your app to Laravel Rust 0.7, following its
[upgrade guide](https://github.com/laravel/rust/blob/v0.7.0/docs/upgrade.md) for 0.6 and 0.7, and to
laravel-organization 0.6 if you use it.

## 0.2.0

Released on 2026-12-23, for `laravel-rust` 0.5.0 and, with the `organization` feature,
laravel-organization 0.5. 0.1 is for Laravel Rust 0.4.

- Builds on `laravel-rust =0.5.0`. Forced changes: none. No code changed and the public API is the
  same as 0.1.1.
- Laravel Rust 0.5 runs a write outside a transaction again if the connection drops. The writes
  here outside a transaction are `leaderboard:end-periods`' and `leaderboard:prune`'s:
  - the claim of a period (`attempts + 1` and a lease) repeated after its first run committed finds
    the lease held, counts no claim, and the period is tried again once the lease (60 s) ends, with
    its `attempts` one higher than the tries made;
  - the `announced_at`, backoff and `last_error` updates, the deletes of `prune` and the period
    row's `insert_or_ignore` give the same row when they repeat.

  Submissions run in a transaction, and the records upsert and the `once` keys' unique index make
  a repeat harmless.
- The package doesn't key anything on `request.ip()`, so IPv6 `/64` rate limits change nothing.

## 0.1.1

Released on 2026-12-20, for `laravel-rust` 0.4.0.

Upgrading: run `laravel migrate` after updating. One new table, `leaderboard_submission_keys`.

- laravel-organization's `DatabasePerOrganization` works: `laravel_leaderboard::migrations()`
  gives each organization's database the package's tables, and the owners (the routes' names,
  `Standing::owners`, `Standing::to_json`, `record.owner::<M>()`, the servers' `player`) are read
  from the central database. In 0.1.0 the first submission failed with `relation
  "leaderboard_periods" does not exist`, and with the tables added by hand the top route with
  `relation "users" does not exist`. The central database lists every organization's periods, so
  `leaderboard:end-periods` and `leaderboard:prune` reach each organization's database, opening
  only those with a period due.
- `.once(key)` on a submission, for events that come at least once: a second submission with the
  key, for the same owner and board, writes nothing and answers the first one's record with
  `changed: false`. `leaderboard:prune` forgets a key after 30 days, or with its period, and
  prints `Submission keys pruned: N.` after its periods line.
- `submit_for::<M>(key, score)` submits for the `M` with that key without reading it.
- `.in_organization(&organization)` on the `testing` assertions checks one as that organization,
  in one line from a test with none current. The assertions return `testing::PendingAssertion`,
  which awaits as before.
- Docs: the README's middleware that makes a server's studio current runs the rest of the request
  in `organization.execute(..)`, which a database for each organization needs; prizes with
  laravel-rewards need its 0.2, on Laravel Rust 0.4.

## 0.1.0

Released on 2026-12-20, for `laravel-rust` 0.4.0.

The first version: leaderboards for Laravel Rust 0.4, on SQLite, PostgreSQL and MySQL, safe on any
number of servers. The [README](README.md) shows each part and [docs/api.md](docs/api.md) lists
every item.

- Boards defined in code on `LeaderboardServiceProvider`: descending or ascending, keeping the
  best or the latest or adding up, bounded by `min` and `max` and `subscore_min` and
  `subscore_max`, `authoritative`, and reset on a cron schedule in UTC or never. Boot refuses a
  board or a `LEADERBOARD_*` setting that can't work, naming what to fix.
- `Leaderboard::of(board).submit(&owner, score)` with `.subscore(..)` and `.metadata(..)`, one
  upsert per write, giving back the record and whether it changed; a total that would add up
  past `i64` is refused, naming the limit. Any model with `HasScores` holds scores, such as a
  user or a team.
- Reads: `top(n).page(p)`, `rank_of`, `around`, `count` and `only::<M>(ids)` for friends, in one
  total order (score, subscore, who reached it first), so no two records share a rank;
  `Standing::owners` loads a page's owners in one query, and `Standing::to_json` shows standings
  as the routes do, for an app's own routes such as a friends-only board.
- Seasons: periods keyed by their start, `previous()`, `period(key)`, `periods()` and
  `next_reset()`; `leaderboard:end-periods` sends `PeriodEnded` with the top `winners` once a
  period's end is a grace past, at least once, claimed in the database and retried after a
  listener's error, with `event.key(..)` for prizes paid once; `leaderboard:prune` deletes the
  announced periods past a board's `keep_periods(n)`.
- Optional routes with `.routes::<User>()`: the top for anyone, in no group so polling it starts
  no session, the signed-in player's standing, the players around them and their own score, and a
  game servers' score route that takes a key of `LEADERBOARD_SERVER_KEYS` in constant time; both
  submissions rate-limited. `.tokens::<GameTokens>()` registers the top and the player's routes
  again in the `api` group for game clients with a bearer token, with no session and no CSRF
  token, and `.middleware(..)` puts route middleware in front of the top and the player's routes.
  The README's "Game clients with tokens" also signs bearer-token clients in on the `web` routes,
  those that keep cookies too, while browsers keep CSRF.
- Feature `organization`: boards per laravel-organization organization, behind its guard; both
  score routes refuse to write when no organization is current; the servers' route takes only a
  member of the current organization as its player, and the reads name only members.
- `laravel_leaderboard::testing` assertions, naming the test's line, and `end_periods()`; errors
  with a status, a player's message and a JSON body, `SubscoreOutOfRange` with the subscore and its
  bounds.
- On MySQL, `board`, `period` and `owner_type` are `utf8mb4_0900_bin` columns, so a period key
  compares exactly (`ALL`, `All` and `all ` aren't the period `all`), where MySQL's default
  collation, `utf8mb4_0900_ai_ci`, merges them; PostgreSQL and SQLite already compare bytes.
- Documented: laravel-organization 0.3's `IdentifyOrganization::guests()` in front of the top, and
  what it doesn't do for the servers' route.

### Forced by Laravel Rust 0.4

Nothing in the package's API changed. An app's `RequestGuard` for `.tokens::<G>()` takes
`request: &mut Request` in 0.4, which the README's recipe shows. The package takes `cronexpr` 2,
the version Laravel Rust 0.4's scheduler uses.
