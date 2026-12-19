use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    // One record per owner, board and period. `organization_id` is 0 outside an organization, so
    // the unique index covers it: a NULL would let two records in. The lengths keep the index
    // under MySQL's 3,072 bytes in utf8mb4, and the names under 64 characters.
    tx.schema()
        .create("leaderboard_records", |table| {
            table.id();
            table.big_integer("organization_id").default(0);
            table.string("board").length(64);
            table.string("period").length(32);
            table.string("owner_type").length(64);
            table.big_integer("owner_id");
            table.big_integer("score");
            table.big_integer("subscore").default(0);
            table.json("metadata");
            // Ties go to who reached the score first, to the microsecond.
            table.timestamp("reached_at").precision(6);
            table.timestamps();
            table
                .unique([
                    "organization_id",
                    "board",
                    "period",
                    "owner_type",
                    "owner_id",
                ])
                .name("leaderboard_records_owner_unique");
            // A rank is a count of the better records: a range of this index.
            table
                .index([
                    "organization_id",
                    "board",
                    "period",
                    "score",
                    "subscore",
                    "reached_at",
                    "id",
                ])
                .name("leaderboard_records_rank_index");
        })
        .await?;
    // One row per board and period that has a record, written by the period's first submission,
    // and claimed with a lease when the period ends, so `PeriodEnded` goes out once.
    tx.schema()
        .create("leaderboard_periods", |table| {
            table.id();
            table.big_integer("organization_id").default(0);
            table.string("board").length(64);
            table.string("period").length(32);
            // Both NULL for a board that never resets.
            table.timestamp("starts_at").nullable();
            table.timestamp("ends_at").nullable();
            table.timestamp("announced_at").nullable();
            table.integer("attempts").default(0);
            table.timestamp("locked_until").nullable();
            table.text("last_error").nullable();
            table.timestamps();
            table
                .unique(["organization_id", "board", "period"])
                .name("leaderboard_periods_unique");
            table
                .index(["announced_at", "ends_at"])
                .name("leaderboard_periods_due_index");
        })
        .await
}
