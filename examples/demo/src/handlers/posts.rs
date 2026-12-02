use laravel::config::Section;
use laravel::container::Inject;
use laravel::prelude::*;
use laravel::view::View;
use serde_json::{Value, json};
use yrby_laravel::Yrby;

use crate::config::{Grants, ReverbClient};
use crate::models::{Post, PostPolicy, User};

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

/// `GET /posts/{post}/grant`: a grant that opens this post's body, for
/// someone who may edit it. The page asks again when the grant expires. Anyone else gets a `403`, and a guest
/// a `401`.
pub async fn grant(
    user: Authenticated<User>,
    post: Post,
    yrby: Inject<Yrby>,
    grants: Section<Grants>,
) -> laravel::Result<Json<Value>> {
    user.authorize(PostPolicy::edit, &post).await?;
    let grant = yrby.grant_for(&post, "body", grants.ttl).await?;
    Ok(Json(json!({ "grant": grant })))
}

/// SPIKE. `GET /posts/{post}/signed`: a temporary signed URL for this post's
/// body, in place of a grant.
pub async fn signed(
    user: Authenticated<User>,
    post: Post,
    yrby: Inject<Yrby>,
    grants: Section<Grants>,
) -> laravel::Result<Json<Value>> {
    user.authorize(PostPolicy::edit, &post).await?;
    let url = yrby.signed_url_for(&post, "body", grants.ttl).await?;
    Ok(Json(json!({ "grant": url, "name": "body" })))
}

/// SPIKE. `POST /posts/{post}/sync`: no grant at all. Every request is checked
/// against the session and the policy.
pub async fn sync(
    user: Authenticated<User>,
    post: Post,
    yrby: Inject<Yrby>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    user.authorize(PostPolicy::edit, &post).await?;
    yrby.sync_for(&post, "body", &request).await
}
