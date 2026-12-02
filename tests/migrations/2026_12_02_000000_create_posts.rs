use laravel::db::AnyTransaction;

// A table of the test app's own, so the tests have a record to bind
// documents to.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("posts", |table| {
            table.id();
            table.string("title");
        })
        .await
}
