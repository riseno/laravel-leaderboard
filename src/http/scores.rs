//! Step 4: `POST {path}/{board}/me` for the signed-in player and `POST {path}/{board}/scores`
//! for game servers.

use laravel::auth::Authenticatable;
use laravel::container::Registrar;

use crate::HasScores;

/// The score routes for `M`.
#[expect(clippy::extra_unused_type_parameters, reason = "step 4 uses it")]
pub(crate) fn register<M: HasScores + Authenticatable>(app: &mut Registrar) {
    let _ = app;
    // step 4 (owner's decisions 1 and 2): `POST {path}/{board}/me` `{score, subscore?, metadata?}`
    // for the signed-in `M` on a board that isn't authoritative (`403 authoritative_board`), at
    // LEADERBOARD_PLAYER_SUBMITS_PER_MINUTE per player; `POST {path}/{board}/scores`
    // `{player, score, subscore?, metadata?}` with `Authorization: Bearer <key>`, a key of
    // LEADERBOARD_SERVER_KEYS compared in constant time (`401 unknown_server_key`), at
    // LEADERBOARD_SERVER_SUBMITS_PER_MINUTE per key. Both answer `{record, changed, rank}`.
}
