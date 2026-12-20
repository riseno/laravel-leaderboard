//! `GET {path}/{board}`, `GET {path}/{board}/me` and `GET {path}/{board}/around-me`.

use laravel::auth::Authenticated;
use laravel::http::{Json, Query};
use laravel::routing::Params;
use serde_json::{Value, json};

use super::Player;
use crate::{Error, Leaderboard, Standing};

/// What a read takes from the query string. A number out of range is taken as its nearest bound,
/// and one that isn't a number as the default.
#[laravel::query]
pub(super) struct Reading {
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

/// `GET {path}/{board}?page=&per_page=&period=`: a page of the top, `per_page` 1 to 100 (25), for
/// anyone.
pub(super) async fn top<M: Player>(
    Params(board): Params<String>,
    Query(reading): Query<Reading>,
) -> laravel::Result<Json<Value>> {
    let page = within(reading.page, 1, 1, u32::MAX);
    let per_page = within(reading.per_page, 25, 1, 100);
    let top = reading.board(board).top(per_page).page(page).await?;
    Ok(Json(json!({
        "data": Standing::to_json::<M>(&top).await?,
        "page": page,
        "per_page": per_page,
    })))
}

/// `GET {path}/{board}/me?period=`: the signed-in player's standing, `404 not_ranked` without one.
pub(super) async fn me<M: Player>(
    Params(board): Params<String>,
    Query(reading): Query<Reading>,
    Authenticated(player): Authenticated<M>,
) -> laravel::Result<Json<Value>> {
    let standing = reading
        .board(board)
        .rank_of(&player)
        .await?
        .ok_or(Error::NotRanked)?;
    let shown = Standing::to_json::<M>(&[standing]).await?;
    Ok(Json(json!({ "data": shown[0] })))
}

/// `GET {path}/{board}/around-me?n=&period=`: the signed-in player and up to `n` (5, at most 100)
/// above and below them.
pub(super) async fn around_me<M: Player>(
    Params(board): Params<String>,
    Query(reading): Query<Reading>,
    Authenticated(player): Authenticated<M>,
) -> laravel::Result<Json<Value>> {
    let n = within(reading.n, 5, 0, 100);
    let around = reading.board(board).around(&player, n).await?;
    Ok(Json(
        json!({ "data": Standing::to_json::<M>(&around).await? }),
    ))
}
