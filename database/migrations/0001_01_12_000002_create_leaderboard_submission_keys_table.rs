use laravel::db::Transaction;
use laravel::db::schema::ColumnDefinition;
use laravel::db::Driver;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    // The names and keys compare exactly, as the records' do.
    let collation = match tx.driver() {
        Driver::MySql | Driver::MariaDb => Some("utf8mb4_0900_bin"),
        _ => None,
    };
    // The keys of the submissions written `.once(key)`, one per owner and board, so a second
    // delivery finds the first, in the transaction that writes its record. `period` is where that
    // record is. `leaderboard:prune` forgets them after 30 days, by `created_at`. The unique
    // index stays under MySQL's 3,072 bytes in utf8mb4.
    tx.schema()
        .create("leaderboard_submission_keys", |table| {
            table.id();
            table.big_integer("organization_id").default(0);
            exact(table.string("board").length(64), collation);
            exact(table.string("owner_type").length(64), collation);
            table.big_integer("owner_id");
            exact(table.string("submission_key").length(128), collation);
            exact(table.string("period").length(32), collation);
            table.timestamp("created_at").precision(6);
            table
                .unique([
                    "organization_id",
                    "board",
                    "owner_type",
                    "owner_id",
                    "submission_key",
                ])
                .name("leaderboard_submission_keys_unique");
            table
                .index(["created_at"])
                .name("leaderboard_submission_keys_prune_index");
        })
        .await
}

/// Compare a text column's values byte for byte, where the driver needs a collation to.
fn exact(column: &mut ColumnDefinition, collation: Option<&str>) {
    if let Some(collation) = collation {
        column.collation(collation);
    }
}
