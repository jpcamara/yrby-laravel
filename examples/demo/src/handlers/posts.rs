use laravel::config::Section;
use laravel::container::Inject;
use laravel::prelude::*;
use laravel::view::View;
use serde_json::{Value, json};
use yrby_laravel::Yrby;

use crate::config::ReverbClient;
use crate::models::{Document, Post, PostPolicy, User};

/// `GET /`: the posts the signed-in user's team can edit, and which of them
/// someone has written in.
#[laravel::auth::page(home)]
pub async fn index(user: Authenticated<User>, yrby: Inject<Yrby>) -> laravel::Result<View> {
    let posts = Post::query()
        .filter(Post::team_id.eq(user.team_id))
        .order_by(Post::id.asc())
        .get()
        .await?;
    let mut rows = Vec::new();
    for post in &posts {
        // The body lives in a yrby document bound to the post.
        let written = yrby.state_for(post, "body").await?.is_some();
        rows.push(json!({ "id": post.id, "title": post.title, "written": written }));
    }
    Ok(view("posts", data! { posts => rows, name => &user.name }))
}

/// `GET /posts/{post}`: the editor page.
pub async fn show(
    user: Authenticated<User>,
    post: Post,
    reverb: Section<ReverbClient>,
) -> laravel::Result<View> {
    user.authorize(PostPolicy::edit, &post).await?;
    Ok(view(
        "post",
        data! {
            post_id => post.id,
            title => &post.title,
            name => &user.name,
            reverb_key => &reverb.key,
            reverb_host => &reverb.host,
            reverb_port => reverb.port,
        },
    ))
}

/// `GET /posts/{post}/documents`: the yrby documents bound to this post,
/// through the app's own polymorphic relationship (see `models::Document`).
pub async fn documents(user: Authenticated<User>, post: Post) -> laravel::Result<Json<Value>> {
    user.authorize(PostPolicy::edit, &post).await?;
    let documents = post.documents().order_by(Document::id.asc()).get().await?;
    Ok(Json(json!(
        documents
            .iter()
            .map(|document| json!({ "name": document.name, "key": document.key }))
            .collect::<Vec<_>>()
    )))
}

/// `POST /posts/{post}/body`: the post's body, as a yrby document. The
/// editor page sends every change here, so every change is checked against
/// the session and the policy: a guest gets a `401`, and someone who may not
/// edit the post, or no longer may, a `403`.
pub async fn body(
    user: Authenticated<User>,
    post: Post,
    yrby: Inject<Yrby>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    user.authorize(PostPolicy::edit, &post).await?;
    yrby.sync_for(&post, "body", &request).await
}
