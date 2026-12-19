//! The scheduled commands: `leaderboard:end-periods` every minute and `leaderboard:prune` daily,
//! each on one server.

pub(crate) mod end_periods;
mod prune;

use laravel::container::Registrar;

/// Register the commands and their schedules.
pub(crate) fn register(app: &mut Registrar) {
    end_periods::register(app);
    prune::register(app);
}
