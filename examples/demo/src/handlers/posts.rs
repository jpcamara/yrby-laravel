use laravel::config::Section;
use laravel::container::Inject;
use laravel::prelude::*;
use laravel::view::View;
use serde_json::{Value, json};
use yrby_laravel::Yrby;

use crate::config::ReverbClient;
use crate::models::{Post, PostPolicy, User};

/// `GET /`: the posts the signed-in user's team can edit.
#[laravel::auth::page(home)]
pub async fn index(user: Authenticated<User>) -> laravel::Result<View> {
    let posts = Post::query()
        .filter(Post::team_id.eq(user.team_id))
        .order_by(Post::id.asc())
        .get()
        .await?;
    Ok(view("posts", data! { posts, name => &user.name }))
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

/// `GET /posts/{post}/grant`: a grant that opens this post's body for an
/// hour, for someone who may edit it. Anyone else gets a `403`, and a guest
/// a `401`.
pub async fn grant(
    user: Authenticated<User>,
    post: Post,
    yrby: Inject<Yrby>,
) -> laravel::Result<Json<Value>> {
    user.authorize(PostPolicy::edit, &post).await?;
    Ok(Json(
        json!({ "grant": yrby.grant(&post.body_key(), "body", 3600) }),
    ))
}
