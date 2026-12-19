//! `GET {path}/{board}`, `GET {path}/{board}/me` and `GET {path}/{board}/around-me`.

use laravel::auth::{Authenticatable, Authenticated};
use laravel::container::Registrar;
use laravel::http::{Json, Query};
use laravel::routing::Params;
use laravel::time::Timestamp;
use serde::Serialize;
use serde_json::{Value, json};

use crate::{Error, HasScores, Leaderboard, LeaderboardConfig, Standing};

/// The read routes for `M`, in the `web` group, where the app's session guard signs the player
/// in.
pub(crate) fn register<M: HasScores + Authenticatable>(app: &mut Registrar) {
    let path = app.config().section::<LeaderboardConfig>().path.clone();
    app.routing().web(move |route| {
        route.prefix(&path).group(|route| {
            route.get("/{board}", top::<M>);
            route.get("/{board}/me", me::<M>);
            route.get("/{board}/around-me", around_me::<M>);
        });
    });
}

/// What a read takes from the query string. A number out of range is taken as its nearest bound,
/// and one that isn't a number as the default.
#[laravel::query]
struct Reading {
    /// `previous`, or a period's key; the current period without it.
    period: Option<String>,
    page: Option<i64>,
    per_page: Option<i64>,
    n: Option<i64>,
}

impl Reading {
    /// The board named `name`, in the period the request asks for.
    fn board(&self, name: String) -> Leaderboard {
        let board = Leaderboard::of(name);
        match self.period.as_deref() {
            None => board,
            Some("previous") => board.previous(),
            Some(key) => board.period(key),
        }
    }
}

/// `value` within `least..=most`, or `default` without one.
fn within(value: Option<i64>, default: u32, least: u32, most: u32) -> u32 {
    value.map_or(default, |value| {
        u32::try_from(value.clamp(least.into(), most.into())).unwrap_or(default)
    })
}

/// A standing as the routes show it, with its owner's name.
#[derive(Serialize)]
struct Shown {
    rank: u64,
    owner_id: i64,
    name: Option<String>,
    score: i64,
    subscore: i64,
    metadata: Value,
    reached_at: Timestamp,
}

/// `standings` as the routes show them, their `M`s read in one query for their names.
async fn shown<M: HasScores>(standings: Vec<Standing>) -> laravel::Result<Vec<Shown>> {
    let owners = Standing::owners::<M>(&standings).await?;
    Ok(standings
        .into_iter()
        .map(|Standing { rank, record }| Shown {
            rank,
            owner_id: record.owner_id,
            name: (record.owner_type == M::META.table)
                .then(|| owners.get(&record.owner_id))
                .flatten()
                .and_then(HasScores::leaderboard_name),
            score: record.score,
            subscore: record.subscore,
            metadata: record.metadata,
            reached_at: record.reached_at,
        })
        .collect())
}

/// `GET {path}/{board}?page=&per_page=&period=`: a page of the top, `per_page` 1 to 100 (25), for
/// anyone.
async fn top<M: HasScores>(
    Params(board): Params<String>,
    Query(reading): Query<Reading>,
) -> laravel::Result<Json<Value>> {
    let page = within(reading.page, 1, 1, u32::MAX);
    let per_page = within(reading.per_page, 25, 1, 100);
    let top = reading.board(board).top(per_page).page(page).await?;
    Ok(Json(json!({
        "data": shown::<M>(top).await?,
        "page": page,
        "per_page": per_page,
    })))
}

/// `GET {path}/{board}/me?period=`: the signed-in player's standing, `404 not_ranked` without one.
async fn me<M: HasScores + Authenticatable>(
    Params(board): Params<String>,
    Query(reading): Query<Reading>,
    Authenticated(player): Authenticated<M>,
) -> laravel::Result<Json<Value>> {
    let standing = reading
        .board(board)
        .rank_of(&player)
        .await?
        .ok_or(Error::NotRanked)?;
    let mut shown = shown::<M>(vec![standing]).await?;
    Ok(Json(json!({ "data": shown.pop() })))
}

/// `GET {path}/{board}/around-me?n=&period=`: the signed-in player and up to `n` (5, at most 100)
/// above and below them.
async fn around_me<M: HasScores + Authenticatable>(
    Params(board): Params<String>,
    Query(reading): Query<Reading>,
    Authenticated(player): Authenticated<M>,
) -> laravel::Result<Json<Value>> {
    let n = within(reading.n, 5, 0, 100);
    let around = reading.board(board).around(&player, n).await?;
    Ok(Json(json!({ "data": shown::<M>(around).await? })))
}
