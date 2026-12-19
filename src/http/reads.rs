//! Step 2: `GET {path}/{board}`, `GET {path}/{board}/me` and `GET {path}/{board}/around-me`.

use laravel::auth::Authenticatable;
use laravel::container::Registrar;

use crate::HasScores;

/// The read routes for `M`.
#[expect(clippy::extra_unused_type_parameters, reason = "step 2 uses it")]
pub(crate) fn register<M: HasScores + Authenticatable>(app: &mut Registrar) {
    let _ = app;
    // step 2: the top a page at a time (`page`, `per_page` 1 to 100) for anyone; the signed-in
    // `M`'s standing (`404 not_ranked` without one) and the players around them (`n`, 0 to 100);
    // `period=previous` or a key on each. A standing as `{rank, owner_id, name, score, subscore,
    // metadata, reached_at}`, `name` from `HasScores::leaderboard_name`, owners in one query.
}
