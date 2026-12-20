//! `leaderboard:end-periods`, every minute with `on_one_runner()`: `PeriodEnded` for each period
//! that's over, claimed in the database so it goes out once whatever the scheduler's lock did.

use laravel::console::{Console, clap};
use laravel::container::Registrar;
use laravel::db::{Builder, Condition};
use laravel::time::{SignedDuration, Timestamp};

use crate::integrations::organization::{as_organization, central, own_databases, upserting};
use crate::models::ranking;
use crate::{
    Leaderboard, LeaderboardConfig, LeaderboardError, LeaderboardPeriod, PeriodEnded, Standing,
};

/// How long a server holds a period while it sends its `PeriodEnded`, and the first wait after a
/// listener's error, in seconds.
const LEASE: i64 = 60;

/// The longest wait after a listener's error: 32 minutes.
const MOST_BACKOFF: i64 = 32 * 60;

/// How many periods a run ends; the rest wait for the next minute.
const BATCH: u64 = 100;

/// How much of a listener's error a period keeps.
const MOST_ERROR: usize = 1_000;

/// Send `PeriodEnded` for each period that's over, with its winners. Safe on every server at
/// once: each period is claimed with a lease in the database.
#[derive(clap::Parser)]
#[command(name = "leaderboard:end-periods")]
pub(crate) struct EndPeriods {}

#[laravel::console::command]
impl EndPeriods {
    async fn handle(self, console: &mut Console) -> laravel::Result<()> {
        let grace = SignedDuration::try_from(*LeaderboardConfig::current().end_grace)?;
        let ended = end(grace).await?;
        console.info(format!("Periods ended: {ended}."));
        Ok(())
    }
}

/// The command and its schedule.
pub(crate) fn register(app: &mut Registrar) {
    app.commands().add::<EndPeriods>();
    app.schedule()
        .command("leaderboard:end-periods")
        .name("leaderboard:end-periods")
        .every_minute()
        .on_one_runner();
}

/// Send `PeriodEnded` for up to 100 periods whose end is `grace` past, oldest first, and mark them
/// announced: how many it ended. A period a listener fails keeps the error and waits out a backoff,
/// and the run fails once the others are sent, so the scheduler reports it.
pub(crate) async fn end(grace: SignedDuration) -> laravel::Result<usize> {
    // Boxed: each organization's run nests in its own, which debug builds hold on the stack.
    if own_databases() {
        return Box::pin(end_in_their_databases(grace)).await;
    }
    Box::pin(end_here(grace)).await
}

/// The periods whose end is `grace` past and that no server holds, oldest first, 100 at most.
fn due(now: Timestamp, grace: SignedDuration) -> Builder<LeaderboardPeriod> {
    LeaderboardPeriod::query()
        .filter(
            LeaderboardPeriod::announced_at.is_null()
                & LeaderboardPeriod::ends_at.le(now - grace)
                & free(now),
        )
        .order_by(LeaderboardPeriod::ends_at.asc())
        .order_by(LeaderboardPeriod::id.asc())
        .limit(BATCH)
}

/// With a database for each organization: the central database lists every organization's
/// periods, so the run reaches only the databases of organizations with a period due, and ends
/// them there, as [`end_here`]. Then each listed period takes its own row's lease and
/// announcement, so the list waits out a backoff as the period does, and leaves it once it's
/// announced, or once its organization or its row is gone. The list has no organization `0`.
async fn end_in_their_databases(grace: SignedDuration) -> laravel::Result<usize> {
    let now = laravel::now().timestamp();
    let listed = central(|| {
        upserting(
            due(now, grace)
                .filter(LeaderboardPeriod::organization_id.ne(0))
                .get(),
        )
    })
    .await?;
    let mut organizations: Vec<i64> = listed.iter().map(|period| period.organization_id).collect();
    organizations.sort_unstable();
    organizations.dedup();
    let (mut ended, mut failed) = (0, Vec::new());
    for organization in organizations {
        let listed: Vec<&LeaderboardPeriod> = listed
            .iter()
            .filter(|period| period.organization_id == organization)
            .collect();
        let keys: Vec<&str> = listed.iter().map(|period| period.period.as_str()).collect();
        let ran = as_organization(organization, async {
            let ran = Box::pin(end_here(grace)).await;
            let rows = upserting(
                LeaderboardPeriod::query()
                    .filter(LeaderboardPeriod::period.is_in(keys))
                    .get(),
            )
            .await?;
            Ok((ran, rows))
        })
        .await;
        let rows = match ran {
            Ok(Some((ran, rows))) => {
                match ran {
                    Ok(count) => ended += count,
                    Err(error) => failed.push(error.to_string()),
                }
                rows
            }
            Ok(None) => {
                tracing::warn!(
                    organization,
                    "leaderboard:end-periods took an organization's periods off the list without PeriodEnded: the organization is gone"
                );
                Vec::new()
            }
            Err(error) => {
                failed.push(format!("organization {organization}'s database: {error}"));
                continue;
            }
        };
        for period in listed {
            let row = rows
                .iter()
                .find(|row| row.board == period.board && row.period == period.period);
            central(|| {
                upserting(
                    LeaderboardPeriod::query()
                        .filter(LeaderboardPeriod::id.eq(period.id))
                        .update()
                        .announced_at(row.map_or(Some(now), |row| row.announced_at))
                        .locked_until(row.and_then(|row| row.locked_until)),
                )
            })
            .await?;
        }
    }
    if failed.is_empty() {
        Ok(ended)
    } else {
        Err(laravel::Error::msg(failed.join("; and ")))
    }
}

/// [`end`] on the default connection: every organization's periods with a database for all, or
/// the current one's in its own.
async fn end_here(grace: SignedDuration) -> laravel::Result<usize> {
    let now = laravel::now().timestamp();
    // Across organizations: the task has none current.
    let due = upserting(due(now, grace).get()).await?;
    let (mut ended, mut failed) = (0, Vec::new());
    for mut period in due {
        if !claim(&mut period, now).await? {
            continue;
        }
        match send(&period).await {
            Ok(()) => {
                upserting(
                    LeaderboardPeriod::query()
                        .filter(LeaderboardPeriod::id.eq(period.id))
                        .update()
                        .announced_at(Some(now))
                        .locked_until(None::<Timestamp>)
                        .last_error(None::<String>),
                )
                .await?;
                ended += 1;
            }
            Err(error) => {
                let error: String = error
                    .to_string()
                    .replace(char::is_control, " ")
                    .chars()
                    .take(MOST_ERROR)
                    .collect();
                upserting(
                    LeaderboardPeriod::query()
                        .filter(
                            LeaderboardPeriod::id.eq(period.id)
                                & LeaderboardPeriod::announced_at.is_null(),
                        )
                        .update()
                        .locked_until(Some(now + backoff(period.attempts)))
                        .last_error(Some(error.clone())),
                )
                .await?;
                failed.push(format!(
                    "{} {} (organization {}, try {}): {error}",
                    period.board, period.period, period.organization_id, period.attempts
                ));
            }
        }
    }
    if failed.is_empty() {
        Ok(ended)
    } else {
        Err(laravel::Error::msg(format!(
            "PeriodEnded's listeners failed for {} periods, which leaderboard:end-periods sends again after a backoff (last_error on leaderboard_periods keeps each error): {}",
            failed.len(),
            failed.join("; ")
        )))
    }
}

/// A period no server holds: never claimed, or its lease or backoff is over.
fn free(now: Timestamp) -> Condition {
    LeaderboardPeriod::locked_until.is_null() | LeaderboardPeriod::locked_until.le(now)
}

/// Claim `period` for this server, with one conditional update so only one server gets it, and
/// count the try: whether this server got it.
async fn claim(period: &mut LeaderboardPeriod, now: Timestamp) -> laravel::Result<bool> {
    let until = now + SignedDuration::from_secs(LEASE);
    // `attempts + 1` changes the row, so MySQL counts it as PostgreSQL and SQLite do.
    let claimed = upserting(
        LeaderboardPeriod::query()
            .filter(
                LeaderboardPeriod::id.eq(period.id)
                    & LeaderboardPeriod::announced_at.is_null()
                    & free(now),
            )
            .increment(LeaderboardPeriod::attempts, 1)
            .locked_until(Some(until)),
    )
    .await?
        == 1;
    if claimed {
        period.attempts += 1;
        period.locked_until = Some(until);
        period.updated_at = now;
    }
    Ok(claimed)
}

/// How long a period waits after its try number `attempts` failed: 60 s, doubling, up to 32
/// minutes.
fn backoff(attempts: i32) -> SignedDuration {
    let doublings = attempts.clamp(1, 6) - 1;
    SignedDuration::from_secs((LEASE << doublings).min(MOST_BACKOFF))
}

/// Dispatch `period`'s `PeriodEnded` as its organization, outside a transaction, so a listener's
/// error comes back here. A period of a board that's no longer defined, or of an organization
/// that's gone, has no one to send it to.
async fn send(period: &LeaderboardPeriod) -> laravel::Result<()> {
    let sent = as_organization(period.organization_id, Box::pin(async {
        let board = Leaderboard::of(&period.board).period(&period.period);
        let resolved = match board.resolve().await {
            Err(error) if error.is_unknown_board() => {
                tracing::warn!(
                    board = %period.board,
                    period = %period.period,
                    "leaderboard:end-periods marked a period announced without PeriodEnded: no board has its name now"
                );
                return Ok(());
            }
            resolved => resolved?,
        };
        let board = &resolved.defined.board;
        let winners = ranking::ordered(resolved.records(), board.sort)
            .limit(board.winners.into())
            .get()
            .await?;
        let winners = (1..).zip(winners).map(|(rank, record)| Standing::new(rank, record));
        laravel::event::dispatch(PeriodEnded {
            board: board.name.clone(),
            period: period.clone(),
            winners: winners.collect(),
            organization_id: period.organization_id,
        })
        .await
    }))
    .await?;
    if sent.is_none() {
        tracing::warn!(
            organization = period.organization_id,
            "leaderboard:end-periods marked a period announced without PeriodEnded: its organization is gone"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use laravel::db::{self, values};

    use super::*;
    use crate::common::cluster;

    #[tokio::test]
    async fn a_claim_takes_a_free_period_once() {
        let cluster = cluster(1).await;
        cluster.travel_to("2026-12-21T00:01:00Z");
        cluster
            .on(0, async || {
                let now = laravel::now().timestamp();
                let (starts_at, ends_at): (Timestamp, Timestamp) = (
                    "2026-12-14T00:00:00Z".parse().unwrap(),
                    "2026-12-21T00:00:00Z".parse().unwrap(),
                );
                db::table("leaderboard_periods")
                    .insert(values! {
                        organization_id: 0, board: "weekly", period: "2026-12-14T00:00Z",
                        starts_at: starts_at, ends_at: ends_at, attempts: 0,
                        created_at: now, updated_at: now,
                    })
                    .await
                    .unwrap();
                // As two servers read it, before either claims it.
                let read = LeaderboardPeriod::query().first().await.unwrap().unwrap();
                let mut first = read.clone();
                assert!(claim(&mut first, now).await.unwrap());
                assert_eq!(first.attempts, 1);
                assert_eq!(
                    first.locked_until,
                    Some(now + SignedDuration::from_secs(LEASE))
                );
                assert!(
                    !claim(&mut read.clone(), now).await.unwrap(),
                    "the lease holds it"
                );
                // Announced, its lease gone: the server that read it before still can't take it.
                LeaderboardPeriod::query()
                    .update()
                    .announced_at(Some(now))
                    .locked_until(None::<Timestamp>)
                    .await
                    .unwrap();
                assert!(
                    !claim(&mut read.clone(), now).await.unwrap(),
                    "it's announced"
                );
            })
            .await;
    }

    #[test]
    fn the_backoff_doubles_from_a_minute_to_32() {
        let minutes: Vec<i64> = (1..=8)
            .map(|attempts| backoff(attempts).as_secs() / 60)
            .collect();
        assert_eq!(minutes, [1, 2, 4, 8, 16, 32, 32, 32]);
    }
}
