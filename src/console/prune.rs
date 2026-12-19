//! `leaderboard:prune`, daily with `on_one_runner()`: the periods a board no longer keeps.

use laravel::console::{Console, clap};
use laravel::container::Registrar;

use crate::integrations::organization::upserting;
use crate::models::board::Boards;
use crate::{LeaderboardPeriod, Record};

/// How many records a statement deletes.
const CHUNK: u64 = 1_000;

/// Delete the periods older than each board's `keep_periods(n)`, with their records, once their
/// `PeriodEnded` has gone out. Safe on every server at once.
#[derive(clap::Parser)]
#[command(name = "leaderboard:prune")]
pub(crate) struct Prune {}

#[laravel::console::command]
impl Prune {
    async fn handle(self, console: &mut Console) -> laravel::Result<()> {
        let (periods, records) = prune().await?;
        console.info(format!(
            "Periods pruned: {periods}, with {records} records."
        ));
        Ok(())
    }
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

/// For each board with `keep_periods(n)`, in each organization, delete the announced periods
/// older than its newest `n`: their records, 1,000 a statement, then their row, so a run that
/// stops halfway is finished by the next. How many periods and records it deleted.
async fn prune() -> laravel::Result<(u64, u64)> {
    let boards = laravel::resolve::<Boards>().await?;
    let (mut periods, mut records) = (0, 0);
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
                    records += deleted;
                    if deleted < CHUNK {
                        break;
                    }
                }
                periods += upserting(
                    LeaderboardPeriod::query()
                        .filter(LeaderboardPeriod::id.eq(period.id))
                        .delete(),
                )
                .await?;
            }
        }
    }
    Ok((periods, records))
}
