//! `POST {path}/{board}/me` for the signed-in player and `POST {path}/{board}/scores` for game
//! servers.

use laravel::auth::{Authenticatable, Authenticated};
use laravel::container::Registrar;
use laravel::http::{Json, Request};
use laravel::rate_limit::{self, Limit};
use laravel::routing::Params;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::{Choice, ConstantTimeEq};

use crate::integrations::organization::current_organization;
use crate::models::owner::{self, Owner};
use crate::models::ranking;
use crate::{Error, HasScores, Leaderboard, LeaderboardConfig, Submitted};

/// The score routes for `M`: the player's in the `web` group, where the app's session guard signs
/// the player in and a browser's request needs its CSRF token, and the servers' outside it, with
/// no session or CSRF token, as a webhook is.
pub(crate) fn register<M: HasScores + Authenticatable>(app: &mut Registrar) {
    let path = app.config().section::<LeaderboardConfig>().path.clone();
    let mine = format!("{path}/{{board}}/me");
    app.routing().web(move |route| {
        route.post(&mine, submit_mine::<M>);
    });
    let scores = format!("{path}/{{board}}/scores");
    app.routing().routes(move |route| {
        route.post(&scores, submit_from_server::<M>);
    });
}

/// A score as a submission's body has it.
#[laravel::input]
struct Score {
    score: i64,
    subscore: Option<i64>,
    metadata: Option<Value>,
}

/// A game server's submission: whose score, by `M`'s key, and the score.
#[laravel::input]
struct ServerScore {
    player: i64,
    score: i64,
    subscore: Option<i64>,
    metadata: Option<Value>,
}

/// `POST {path}/{board}/me` `{score, subscore?, metadata?}`: the signed-in player's score, on a
/// board that isn't authoritative, at `LEADERBOARD_PLAYER_SUBMITS_PER_MINUTE` per player and board.
async fn submit_mine<M: HasScores + Authenticatable>(
    Params(board): Params<String>,
    Authenticated(player): Authenticated<M>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    let board = Leaderboard::of(board);
    if board.resolve().await?.defined.board.authoritative {
        return Err(Error::AuthoritativeBoard { board: board.name }.into());
    }
    let config = LeaderboardConfig::current();
    organization_current(
        format!("POST {}/{{board}}/me", config.path),
        "put laravel-organization's IdentifyOrganization in the web group, so a player's score goes to their organization's boards",
    )?;
    let owner = Owner::of(&player);
    let limit = Limit::per_minute(config.player_submits_per_minute);
    let key = format!(
        "leaderboard:player:{}:{}:{}",
        board.name, owner.kind, owner.id
    );
    rate_limit::attempt(&key, limit).await??;
    submitted(&board, &player, request.parse()?).await
}

/// `POST {path}/{board}/scores` `{player, score, subscore?, metadata?}`: a game server's score for
/// the `M` whose key is `player`, on any board, with a key of `LEADERBOARD_SERVER_KEYS` as its
/// bearer token, at `LEADERBOARD_SERVER_SUBMITS_PER_MINUTE` per key.
async fn submit_from_server<M: HasScores + Authenticatable>(
    Params(board): Params<String>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    let config = LeaderboardConfig::current();
    let server =
        server_key(&config.server_keys, request.bearer_token()).ok_or(Error::UnknownServerKey)?;
    organization_current(
        format!("POST {}/{{board}}/scores", config.path),
        "put a global middleware in front of it that makes the server's organization current from something the server can't choose, such as the organization your app keeps for its key, never one the request names: any key of LEADERBOARD_SERVER_KEYS writes to whichever organization is current",
    )?;
    let limit = Limit::per_minute(config.server_submits_per_minute);
    rate_limit::attempt(&format!("leaderboard:server:{server}"), limit).await??;
    let ServerScore {
        player,
        score,
        subscore,
        metadata,
    } = request.parse()?;
    let Some(owner) = owner::find::<M>(player).await? else {
        return Err(Error::invalid(
            "We can't find that player.",
            format!(
                "POST {}/{board}/scores got the player {player}, which no row of {} has: send the key of one",
                config.path,
                M::META.table
            ),
        )
        .into());
    };
    let score = Score {
        score,
        subscore,
        metadata,
    };
    submitted(&Leaderboard::of(board), &owner, score).await
}

/// With organizations, a score with none current would land in no organization's boards, so
/// `route` refuses it, saying how to `fix` that.
fn organization_current(route: String, fix: &str) -> Result<(), Error> {
    if cfg!(feature = "organization") && current_organization() == 0 {
        return Err(Error::config(
            route,
            format!("has no organization current: {fix}"),
        ));
    }
    Ok(())
}

/// The SHA-256 of `token`, in hex, when it's one of `keys`: compared with every key, each in
/// constant time, so the time taken says nothing about which keys there are.
fn server_key(keys: &[String], token: Option<&str>) -> Option<String> {
    let token = Sha256::digest(token?.as_bytes());
    let known = keys.iter().fold(Choice::from(0), |known, key| {
        known
            | Sha256::digest(key.as_bytes())
                .as_slice()
                .ct_eq(token.as_slice())
    });
    bool::from(known).then(|| token.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Submit `score` for `owner`, and answer `{data: {record, changed, rank}}`, the rank in the
/// record's period.
async fn submitted<M: HasScores>(
    board: &Leaderboard,
    owner: &M,
    Score {
        score,
        subscore,
        metadata,
    }: Score,
) -> laravel::Result<Json<Value>> {
    let Submitted { record, changed } = board
        .submit(owner, score)
        .subscore(subscore.unwrap_or_default())
        .metadata(metadata.unwrap_or_else(|| json!({})))
        .await?;
    let resolved = board.period(record.period.clone()).resolve().await?;
    let rank = ranking::rank(&resolved, &record).await?;
    Ok(Json(
        json!({ "data": { "record": record, "changed": changed, "rank": rank } }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::{cluster, user};

    #[tokio::test]
    async fn a_rank_leaves_out_the_records_own_row_that_another_server_raised() {
        let cluster = cluster(1).await;
        cluster
            .on(0, async || {
                let (ada, bo) = (user("Ada").await, user("Bo").await);
                let kills = Leaderboard::of("kills");
                kills.submit(&ada, 30).await.unwrap();
                let read = kills.submit(&bo, 10).await.unwrap().record;
                // Another server's write, between this one's and its rank.
                kills.submit(&bo, 20).await.unwrap();
                let resolved = kills.resolve().await.unwrap();
                assert_eq!(ranking::rank(&resolved, &read).await.unwrap(), 2);
            })
            .await;
    }

    #[test]
    fn a_server_key_is_one_of_the_keys_whole() {
        let (old, new) = ("o".repeat(32), "n".repeat(40));
        let keys = [old.clone(), new.clone()];
        let hash = |key: &str| server_key(&[key.to_owned()], Some(key)).unwrap();

        assert_eq!(server_key(&keys, Some(&old)), Some(hash(&old)));
        assert_eq!(server_key(&keys, Some(&new)), Some(hash(&new)));
        assert_ne!(hash(&old), hash(&new), "a bucket per key");
        assert_eq!(hash(&old).len(), 64);
        assert!(!hash(&old).contains(&old), "the hash, not the key");

        for wrong in [&old[..31], &format!("{new}n"), "", &"x".repeat(32)] {
            assert_eq!(server_key(&keys, Some(wrong)), None, "{wrong:?}");
        }
        assert_eq!(server_key(&keys, None), None, "no token");
        assert_eq!(server_key(&[], Some(&old)), None, "no keys");
    }
}
