use laravel::auth::RedirectIfAuthenticated;
use laravel::broadcast::Channels;
use laravel::prelude::*;
use yrby_laravel::{DocumentChannels, DocumentRoutes};

use crate::handlers::{auth, posts};
use crate::models::PostPolicy;

pub fn web(route: &mut Router) {
    route.middleware(RedirectIfAuthenticated).group(|route| {
        route.get("/login", auth::show_login);
        route.post("/login", auth::login);
    });
    route.post("/logout", auth::logout);

    route.get("/", posts::index);
    route.get("/posts/{post}", posts::show);
    route.get("/posts/{post}/react", posts::show_react);
    // The post's body, as a yrby document. Every change comes through here,
    // so every change is checked against the session and the policy.
    route.document("/posts/{post}/body", "body", PostPolicy::edit);
    route.get("/posts/{post}/documents", posts::documents);
    // The server edits the same document, with `yrby.edit`.
    route.post("/posts/{post}/review", posts::review);
}

pub fn channels(channel: &mut Channels) {
    // The channel of every document a `route.document` declared above:
    // here, `yrby.post.{post}.body`. Laravel checks the route's policy each
    // time someone subscribes.
    channel.documents();
}
