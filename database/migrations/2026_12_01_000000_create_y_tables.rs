use laravel::db::AnyTransaction;

// yrby-rails' two tables, without the columns that tie a document to a
// record (record_type, record_id, name), which this crate doesn't use yet.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("y_documents", |table| {
            table.id();
            table.string("key").unique();
            table.binary("state").nullable();
            table.binary("state_vector").nullable();
            table.timestamps();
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
        .await
}
