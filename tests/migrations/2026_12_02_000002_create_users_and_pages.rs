use laravel::db::AnyTransaction;

// People who sign in, and a model only its author may edit, for the route
// and channel helpers.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("users", |table| {
            table.id();
            table.string("name");
            table.string("email").unique();
            table.string("password");
            table.remember_token();
        })
        .await?;
    tx.schema()
        .create("pages", |table| {
            table.id();
            table.big_integer("user_id");
            table.string("title");
        })
        .await
}
