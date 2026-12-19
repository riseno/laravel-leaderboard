# Changelog

## Unreleased

0.1.0, the first version: leaderboards for Laravel Rust 0.3, on SQLite, PostgreSQL and MySQL,
safe on any number of servers. The [README](README.md) shows each part and
[docs/api.md](docs/api.md) lists every item.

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
  `Standing::owners` loads a page's owners in one query.
- Seasons: periods keyed by their start, `previous()`, `period(key)`, `periods()` and
  `next_reset()`; `leaderboard:end-periods` sends `PeriodEnded` with the top `winners` once a
  period's end is a grace past, at least once, claimed in the database and retried after a
  listener's error, with `event.key(..)` for prizes paid once; `leaderboard:prune` deletes the
  announced periods past a board's `keep_periods(n)`.
- Optional routes with `.routes::<User>()`: the top for anyone, the signed-in player's standing,
  the players around them and their own score, and a game servers' score route that takes a key
  of `LEADERBOARD_SERVER_KEYS` in constant time; both submissions rate-limited. The README's
  "Game clients with tokens" signs bearer-token game clients in while browsers keep CSRF.
- Feature `organization`: boards per laravel-organization organization, behind its guard; both
  score routes refuse to write when no organization is current.
- `laravel_leaderboard::testing` assertions and `end_periods()`, and errors with a status, a
  player's message and a JSON body.
