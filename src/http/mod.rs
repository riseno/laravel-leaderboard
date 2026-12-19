//! The optional routes, which `LeaderboardServiceProvider::routes::<M>()` registers for the
//! owner model `M`: reads for anyone and for the signed-in player (step 2), and scores from
//! players and from game servers (step 4).

mod reads;
mod scores;

use laravel::auth::Authenticatable;
use laravel::container::Registrar;

use crate::HasScores;

/// Register the routes for `M`, under `LEADERBOARD_PATH`.
pub(crate) fn register<M: HasScores + Authenticatable>(app: &mut Registrar) {
    reads::register::<M>(app);
    scores::register::<M>(app);
}
