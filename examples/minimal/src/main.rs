//! The smallest Laravel Rust app with collaborative editing: one model, one
//! page, and a post's body as a document everyone who opens the page edits
//! together. Nobody signs in, so anyone who can open the page can edit.
//! `examples/demo` is the version with sign-in and a policy.

use std::process::ExitCode;

use laravel::Application;
use laravel::model::{create, model};
use laravel::prelude::*;
use laravel::view::View;
use yrby_laravel::{Collaborative, YrbyServiceProvider};

#[model]
pub struct Post {
    pub id: i64,
    pub title: String,
}

// A post has collaborative documents.
impl Collaborative for Post {}

fn main() -> ExitCode {
    Application::configure()
        .with_migrations(laravel::db::migrations!("database/migrations"))
        // Adds yrby's two tables to `migrate`.
        .with_providers(|providers| {
            providers.add(YrbyServiceProvider);
        })
        .with_routing(|routing, _| {
            routing.web(|route: &mut Router| {
                route.get("/", show);
                // The post's body, as a document. The editor posts each
                // change here. yrby saves it, then sends it to everyone
                // else through Reverb.
                route.post(
                    "/posts/{post}/body",
                    |post: Post, request: Request| async move {
                        post.document("body").sync(&request).await
                    },
                );
            });
        })
        .run()
}

/// The page with the editor, for the one post this app has. The first visit
/// creates it.
async fn show() -> laravel::Result<View> {
    let post = Post::first_or_create(
        Post::title.eq("Shared notes"),
        create!(Post {
            title: "Shared notes"
        }),
    )
    .await?;
    Ok(view(
        "post",
        // `body` is the URL of the route above, for the page's tag.
        data! { title => &post.title, body => format!("/posts/{}/body", post.id) },
    ))
}
