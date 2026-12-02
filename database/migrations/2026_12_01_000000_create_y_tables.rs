use laravel::db::{self, AnyTransaction, Driver};

// yrby-rails' two tables. A document is found by its key, and may also record
// which attribute (name) of which record (record_type, record_id) it holds.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("y_documents", |table| {
            table.id();
            table.string("key").unique();
            table.nullable_morphs("record");
            table.string("name").nullable();
            table.binary("state").nullable();
            table.binary("state_vector").nullable();
            table.timestamps();
            // One document per attribute of a record. Rows with no record
            // hold nulls here, which a unique index doesn't compare.
            table.unique(["record_type", "record_id", "name"]);
        })
        .await?;
    tx.schema()
        .create("y_document_updates", |table| {
            table.id();
            table.foreign_id("document_id").references("y_documents").cascade_on_delete();
            table.binary("payload");
            table.timestamp("created_at");
            table.index(["document_id"]);
        })
        .await?;

    // The schema builder's binary column is a 64 KB `blob` on MySQL and
    // MariaDB, too small for a document. Widen them there: up to 4 GB for a
    // snapshot or an update (an encrypted update is over twice its size), and
    // 16 MB for a state vector. PostgreSQL's bytea and SQLite's blob have no
    // such cap.
    if matches!(tx.driver(), Driver::MySql | Driver::MariaDb) {
        db::query!(tx, "ALTER TABLE y_documents MODIFY state LONGBLOB NULL")
            .statement()
            .await?;
        db::query!(tx, "ALTER TABLE y_documents MODIFY state_vector MEDIUMBLOB NULL")
            .statement()
            .await?;
        db::query!(tx, "ALTER TABLE y_document_updates MODIFY payload LONGBLOB NOT NULL")
            .statement()
            .await?;
    }
    Ok(())
}
