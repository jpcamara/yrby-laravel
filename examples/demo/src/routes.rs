use laravel::auth::RedirectIfAuthenticated;
use laravel::prelude::*;
use yrby_laravel::DocumentRoutes;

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
    route.get("/posts/{post}/vue", posts::show_vue);
    // A post's documents, at /yrby/post/{post}/{name}. This line is all the
    // wiring they need. Every change comes through here, and so does every
    // request to listen, so each is checked against the session and the
    // policy.
    route.documents(PostPolicy::edit);
    // The post as a page to read: the server renders the document itself.
    route.get("/posts/{post}/read", posts::read);
    route.get("/posts/{post}/documents", posts::documents);
    // The server edits the same document, with `post.document("body").edit`.
    route.post("/posts/{post}/review", posts::review);
}
