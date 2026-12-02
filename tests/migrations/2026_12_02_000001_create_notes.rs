use laravel::db::AnyTransaction;

// A second table, for a model whose document is declared encrypted.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("notes", |table| {
            table.id();
            table.string("title");
        })
        .await
}
