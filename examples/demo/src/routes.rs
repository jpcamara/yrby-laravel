use laravel::auth::RedirectIfAuthenticated;
use laravel::broadcast::Channels;
use laravel::prelude::*;

use crate::handlers::{auth, posts};
use crate::models::{Post, PostPolicy, User};

pub fn web(route: &mut Router) {
    route.middleware(RedirectIfAuthenticated).group(|route| {
        route.get("/login", auth::show_login);
        route.post("/login", auth::login);
    });
    route.post("/logout", auth::logout);

    route.get("/", posts::index);
    route.get("/posts/{post}", posts::show);
    route.post("/posts/{post}/body", posts::body);
    route.get("/posts/{post}/documents", posts::documents);
}

pub fn channels(channel: &mut Channels) {
    channel.private("yrby.post.{post}.body", may_edit);
}

/// A post's body is the document `post/{id}/body`, and its changes go out
/// on this channel. Laravel runs this each time someone subscribes, so a
/// person who leaves the team can't listen in again. It is the same policy
/// the body's route checks.
async fn may_edit(post: Post, user: Authenticated<User>) -> laravel::Result<bool> {
    user.can(PostPolicy::edit, &post).await
}
