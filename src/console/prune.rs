//! Step 3: `leaderboard:prune`, daily with `on_one_runner()`.

use laravel::container::Registrar;

/// The command and its schedule.
pub(crate) fn register(app: &mut Registrar) {
    let _ = app;
    // step 3: for each board with `keep_periods(n)`, in each organization, the announced periods
    // older than the newest n: their records, 1,000 a statement, then their row. A period not yet
    // announced is never pruned.
}
