//! The one order every read ranks by: the score, then the subscore, both in the board's sort,
//! then the record that reached it first, then the oldest record. It's total, so no two records
//! share a rank, and a rank is 1 + the count of the records better than it.

use laravel::db::{self, Condition};

use crate::models::leaderboard::Resolved;
use crate::{Record, Sort};

/// `records`, best first.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "steps 2 and 3 read the top with it")
)]
pub(crate) fn ordered(records: db::Builder<Record>, sort: Sort) -> db::Builder<Record> {
    let records = match sort {
        Sort::Descending => records
            .order_by(Record::score.desc())
            .order_by(Record::subscore.desc()),
        Sort::Ascending => records
            .order_by(Record::score.asc())
            .order_by(Record::subscore.asc()),
    };
    records
        .order_by(Record::reached_at.asc())
        .order_by(Record::id.asc())
}

/// `record`'s rank among `resolved`'s records: 1 + how many others are better, an indexed count.
/// Its own row is left out, as another server may have raised it since `record` was read.
pub(crate) async fn rank(resolved: &Resolved, record: &Record) -> laravel::Result<u64> {
    let above = resolved
        .records()
        .filter(Record::id.ne(record.id) & better(record, resolved.defined.board.sort))
        .count()
        .await?;
    Ok(above + 1)
}

/// The records ranked above `record`, in `sort`.
fn better(record: &Record, sort: Sort) -> Condition {
    let (score, subscore) = match sort {
        Sort::Descending => (
            Record::score.gt(record.score),
            Record::subscore.gt(record.subscore),
        ),
        Sort::Ascending => (
            Record::score.lt(record.score),
            Record::subscore.lt(record.subscore),
        ),
    };
    score
        | (Record::score.eq(record.score)
            & (subscore
                | (Record::subscore.eq(record.subscore)
                    & (Record::reached_at.lt(record.reached_at)
                        | (Record::reached_at.eq(record.reached_at) & Record::id.lt(record.id))))))
}

#[cfg(test)]
mod tests {
    use laravel::db::values;

    use super::*;
    use crate::Leaderboard;
    use crate::common::cluster;

    #[tokio::test]
    async fn the_order_is_total_and_a_rank_counts_the_better_records() {
        let cluster = cluster(1).await;
        cluster
            .on(0, async || {
                // Owner, score, subscore, reached at: ties of score, of subscore, and of both
                // with the time, which the oldest record breaks...
                let rows = [
                    (1, 10, 0, "2026-12-19T10:00:00Z"),
                    (2, 20, 0, "2026-12-19T10:05:00Z"),
                    (3, 20, 5, "2026-12-19T10:09:00Z"),
                    (4, 20, 0, "2026-12-19T10:01:00Z"),
                    (5, 20, 0, "2026-12-19T10:01:00Z"),
                    (6, 30, -1, "2026-12-19T10:00:00Z"),
                ];
                for (owner, score, subscore, reached_at) in rows {
                    let reached_at: laravel::time::Timestamp = reached_at.parse().unwrap();
                    for board in ["kills", "speedrun"] {
                        db::table("leaderboard_records")
                            .insert(values! {
                                organization_id: 0, board: board, period: "all", owner_type: "users",
                                owner_id: owner, score: score, subscore: subscore, metadata: "{}",
                                reached_at: reached_at, created_at: reached_at, updated_at: reached_at,
                            })
                            .await
                            .unwrap();
                    }
                }
                for (board, sort, expected) in [
                    ("kills", Sort::Descending, [6, 3, 4, 5, 2, 1]),
                    ("speedrun", Sort::Ascending, [1, 4, 5, 2, 3, 6]),
                ] {
                    let resolved = Leaderboard::of(board).resolve().await.unwrap();
                    let order = ordered(resolved.records(), sort).get().await.unwrap();
                    let owners: Vec<i64> = order.iter().map(|record| record.owner_id).collect();
                    assert_eq!(owners, expected, "{board}");
                    for (i, record) in order.iter().enumerate() {
                        let rank = rank(&resolved, record).await.unwrap();
                        assert_eq!(rank, i as u64 + 1, "{board}: owner {}", record.owner_id);
                    }
                }
            })
            .await;
    }
}
