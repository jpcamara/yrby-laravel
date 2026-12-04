use laravel::db::AnyTransaction;

// Keeps y_document_updates as an insert-only log on Postgres, when
// E2E_INSERT_ONLY_LOG is set: the end-to-end suite and the soak run with the
// log that way (see js/e2e/app.mjs). The variable is only for them. An app
// that wants the log has a migration that calls `install` and nothing else.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if std::env::var("E2E_INSERT_ONLY_LOG").is_ok_and(|on| !on.is_empty() && on != "0") {
        yrby_laravel::insert_only_log::install(tx).await?;
    }
    Ok(())
}
