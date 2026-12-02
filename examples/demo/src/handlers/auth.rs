use laravel::auth::Auth;
use laravel::hash::Password;
use laravel::prelude::*;
use laravel::view::View;

use crate::handlers::posts;
use crate::models::User;

#[laravel::auth::page(login)]
pub async fn show_login() -> View {
    view("login", ())
}

#[laravel::input]
#[validate(anyone)]
pub struct Login {
    #[transform(lowercase)]
    #[validate(required, email)]
    email: String,
    #[validate(required)]
    password: Password,
}

pub async fn login(auth: Auth<User>, form: Valid<Login>) -> laravel::Result<Redirect> {
    auth.attempt(&form.email, &form.password).await?;
    Ok(Redirect::intended(posts::index, ()))
}

pub async fn logout(auth: Auth<User>) -> laravel::Result<Redirect> {
    auth.logout().await?;
    Ok(Redirect::to("/login"))
}
