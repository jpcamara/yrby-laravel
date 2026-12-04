use laravel::db::AnyTransaction;

// What an app adds to keep `y_document_updates` as an insert-only log on
// Postgres. It is dated after yrby-laravel's own migration, which creates
// the table.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    yrby_laravel::insert_only_log::install(tx).await
}
