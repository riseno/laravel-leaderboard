//! The optional routes, which `LeaderboardServiceProvider::routes::<M>()` registers for the
//! owner model `M`, and `tokens::<G>()` for game clients that the app's guard `G` signs in: reads
//! for anyone and for the signed-in player, and scores from players and from game servers.

mod reads;
mod scores;

use laravel::auth::{Authenticatable, Authenticate, RequestGuard};
use laravel::container::Registrar;
use laravel::http::MiddlewareGroup;
use laravel::routing::Router;

use crate::integrations::organization::Member;
use crate::{HasScores, LeaderboardConfig};

/// The routes' player: the app's signed-in model that holds scores, and with `organization` a
/// laravel-organization user, whose membership the routes check.
pub(crate) trait Player: HasScores + Authenticatable + Member {}

impl<M: HasScores + Authenticatable + Member> Player for M {}

/// The routes for `M` under `LEADERBOARD_PATH`, each but the servers' behind `middleware`: the
/// player's in the `web` group, where the app's session guard signs the player in and a browser's
/// `POST` needs its CSRF token; the top in no group, as it needs no session, unless organizations
/// need the `web` group's session for `IdentifyOrganization`; and the servers' in no group, with
/// no session or CSRF token, as a webhook is.
pub(crate) fn register<M: Player>(app: &mut Registrar, middleware: &MiddlewareGroup) {
    let path = app.config().section::<LeaderboardConfig>().path.clone();
    let (at, players_middleware) = (path.clone(), middleware.clone());
    app.routing().web(move |route| {
        route
            .prefix(&at)
            .middleware(players_middleware)
            .group(players::<M>);
    });
    let (at, top_middleware) = (path.clone(), middleware.clone());
    let top = move |route: &mut Router| {
        route.prefix(&at).middleware(top_middleware).group(|route| {
            route.get("/{board}", reads::top::<M>);
        });
    };
    if cfg!(feature = "organization") {
        app.routing().web(top);
    } else {
        app.routing().routes(top);
    }
    app.routing().routes(move |route| {
        route.post(
            &format!("{path}/{{board}}/scores"),
            scores::submit_from_server::<M>,
        );
    });
}

/// The top and the player's routes for `G`'s users in the `api` group, with no session and no
/// CSRF token, each behind `Authenticate::via::<G>()` and then `middleware`.
pub(crate) fn register_tokens<G: RequestGuard<User: Player>>(
    app: &mut Registrar,
    middleware: &MiddlewareGroup,
) {
    let path = app.config().section::<LeaderboardConfig>().path.clone();
    let middleware = middleware.clone();
    app.routing().api(move |route| {
        route
            .prefix(&path)
            .middleware(Authenticate::via::<G>())
            .middleware(middleware)
            .group(|route| {
                route.get("/{board}", reads::top::<G::User>);
                players::<G::User>(route);
            });
    });
}

/// The signed-in player's routes: their standing, the players around them, and their score.
fn players<M: Player>(route: &mut Router) {
    route.get("/{board}/me", reads::me::<M>);
    route.get("/{board}/around-me", reads::around_me::<M>);
    route.post("/{board}/me", scores::submit_mine::<M>);
}
