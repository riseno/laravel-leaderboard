//! `leaderboard:prune`, daily with `on_one_runner()`: the periods a board no longer keeps, and
//! the keys of submissions written once that are 30 days old.

use laravel::console::{Console, clap};
use laravel::container::Registrar;
use laravel::db::{self, col};
use laravel::time::SignedDuration;

use crate::integrations::organization::{as_organization, central, own_databases, upserting};
use crate::models::board::Boards;
use crate::models::submit::KEYS;
use crate::{LeaderboardPeriod, Record};

/// How many rows a statement deletes.
const CHUNK: u64 = 1_000;

/// How long the key of a submission written once is kept, in days.
const KEEP_KEYS_DAYS: i64 = 30;

/// Delete the periods older than each board's `keep_periods(n)`, with their records, once their
/// `PeriodEnded` has gone out, and the keys of submissions written once 30 days ago. Safe on
/// every server at once.
#[derive(clap::Parser)]
#[command(name = "leaderboard:prune")]
pub(crate) struct Prune {}

#[laravel::console::command]
impl Prune {
    async fn handle(self, console: &mut Console) -> laravel::Result<()> {
        let Pruned {
            periods,
            records,
            keys,
        } = prune().await?;
        console.info(format!(
            "Periods pruned: {periods}, with {records} records."
        ));
        console.info(format!("Submission keys pruned: {keys}."));
        Ok(())
    }
}

/// What a run deleted.
#[derive(Default)]
struct Pruned {
    periods: u64,
    records: u64,
    keys: u64,
}

/// The command and its schedule.
pub(crate) fn register(app: &mut Registrar) {
    app.commands().add::<Prune>();
    app.schedule()
        .command("leaderboard:prune")
        .name("leaderboard:prune")
        .daily()
        .on_one_runner();
}

/// [`prune_here`] on the default connection, or with a database for each organization, in the
/// database of each organization the central database lists periods of; a gone organization
/// leaves the list.
async fn prune() -> laravel::Result<Pruned> {
    if !own_databases() {
        return Box::pin(prune_here()).await;
    }
    let organizations: Vec<i64> = central(|| {
        upserting(
            LeaderboardPeriod::query()
                .filter(LeaderboardPeriod::organization_id.ne(0))
                .distinct()
                .pluck(LeaderboardPeriod::organization_id),
        )
    })
    .await?;
    let mut pruned = Pruned::default();
    for organization in organizations {
        match as_organization(organization, Box::pin(prune_here())).await? {
            Some(here) => {
                pruned.periods += here.periods;
                pruned.records += here.records;
                pruned.keys += here.keys;
            }
            None => {
                central(|| {
                    upserting(
                        LeaderboardPeriod::query()
                            .filter(LeaderboardPeriod::organization_id.eq(organization))
                            .delete(),
                    )
                })
                .await?;
            }
        }
    }
    Ok(pruned)
}

/// For each board with `keep_periods(n)`, in each organization, delete the announced periods
/// older than its newest `n`: their records, 1,000 a statement, and their keys, then their row
/// (and with a database for each organization, the central database's), so a run that stops
/// halfway is finished by the next. Then the keys 30 days old.
async fn prune_here() -> laravel::Result<Pruned> {
    let boards = laravel::resolve::<Boards>().await?;
    let mut pruned = Pruned::default();
    // Across organizations: the task has none current.
    for defined in boards.all() {
        let Some(keep) = defined.board.keep_periods else {
            continue;
        };
        let board = defined.board.name.as_str();
        let of_board = || LeaderboardPeriod::query().filter(LeaderboardPeriod::board.eq(board));
        let organizations: Vec<i64> = upserting(
            of_board()
                .distinct()
                .pluck(LeaderboardPeriod::organization_id),
        )
        .await?;
        for organization in organizations {
            let newest = || {
                of_board()
                    .filter(LeaderboardPeriod::organization_id.eq(organization))
                    .order_by(LeaderboardPeriod::starts_at.desc())
                    .order_by(LeaderboardPeriod::id.desc())
            };
            // The oldest period kept: those that started before it go.
            let oldest_kept = upserting(newest().offset(u64::from(keep) - 1).first()).await?;
            let Some(starts_at) = oldest_kept.and_then(|period| period.starts_at) else {
                continue;
            };
            let old = upserting(
                newest()
                    .filter(
                        LeaderboardPeriod::announced_at.is_not_null()
                            & LeaderboardPeriod::starts_at.lt(starts_at),
                    )
                    .get(),
            )
            .await?;
            for period in old {
                loop {
                    let deleted = upserting(
                        Record::query()
                            .filter(
                                Record::organization_id.eq(organization)
                                    & Record::board.eq(board)
                                    & Record::period.eq(period.period.as_str()),
                            )
                            .limit(CHUNK)
                            .delete(),
                    )
                    .await?;
                    pruned.records += deleted;
                    if deleted < CHUNK {
                        break;
                    }
                }
                pruned.keys += delete_keys(|| {
                    db::table(KEYS).filter(
                        col("organization_id").eq(organization)
                            & col("board").eq(board)
                            & col("period").eq(period.period.as_str()),
                    )
                })
                .await?;
                let listed = || {
                    LeaderboardPeriod::query().filter(
                        LeaderboardPeriod::organization_id.eq(organization)
                            & LeaderboardPeriod::board.eq(board)
                            & LeaderboardPeriod::period.eq(period.period.as_str()),
                    )
                };
                if own_databases() {
                    central(|| upserting(listed().delete())).await?;
                }
                pruned.periods += upserting(listed().delete()).await?;
            }
        }
    }
    let before = laravel::now().timestamp() - SignedDuration::from_hours(24 * KEEP_KEYS_DAYS);
    pruned.keys += delete_keys(|| db::table(KEYS).filter(col("created_at").lt(before))).await?;
    Ok(pruned)
}

/// Delete the keys `keys` selects, 1,000 a statement, by their `id`, so servers pruning at once
/// each delete a key once: how many this one deleted.
async fn delete_keys(keys: impl Fn() -> db::Builder) -> laravel::Result<u64> {
    let mut deleted = 0;
    loop {
        let ids: Vec<i64> = keys().limit(CHUNK).pluck("id").await?;
        let last = (ids.len() as u64) < CHUNK;
        if !ids.is_empty() {
            deleted += db::table(KEYS)
                .filter(col("id").is_in(ids))
                .delete()
                .await?;
        }
        if last {
            return Ok(deleted);
        }
    }
}
