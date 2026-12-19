//! Step 3: `leaderboard:end-periods`, every minute with `on_one_runner()`.

use laravel::container::Registrar;

/// The command and its schedule.
pub(crate) fn register(app: &mut Registrar) {
    let _ = app;
    // step 3: each period whose `ends_at` is LEADERBOARD_END_GRACE_SECONDS past and not yet
    // announced, in each organization, claimed with a lease by one conditional UPDATE
    // (`announced_at IS NULL` and `locked_until` past, `attempts + 1`, `locked_until` now + 60 s),
    // then `PeriodEnded` with its top `winners` through `ranking::ordered`, dispatched outside a
    // transaction and acting as the period's organization, then `announced_at`. A listener's error
    // keeps `last_error` and backs off (60 s, doubling to 32 minutes). Every board through
    // `Boards::all()`.
}
