use laravel::auth::RedirectIfAuthenticated;
use laravel::broadcast::Channels;
use laravel::prelude::*;

use crate::handlers::{auth, posts};
use crate::models::User;

pub fn web(route: &mut Router) {
    route.middleware(RedirectIfAuthenticated).group(|route| {
        route.get("/login", auth::show_login);
        route.post("/login", auth::login);
    });
    route.post("/logout", auth::logout);

    route.get("/", posts::index);
    route.get("/posts/{post}", posts::show);
    route.get("/posts/{post}/grant", posts::grant);
}

pub fn channels(channel: &mut Channels) {
    channel.private("yrby.{token}", signed_in);
}

/// A document's channel name can't be guessed, and only a grant reveals it.
/// On top of that, only someone signed in may subscribe.
async fn signed_in(_user: Authenticated<User>) -> bool {
    true
}
