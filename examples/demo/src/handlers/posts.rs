use laravel::prelude::*;
use laravel::view::View;
use serde_json::{Value, json};
use yrby_laravel::yrs::{Transact, XmlElementPrelim, XmlFragment, XmlTextPrelim};
use yrby_laravel::{Collaborative, ProseMirror};

use crate::models::{Document, Post, PostPolicy, User};

/// `GET /`: the posts the signed-in user's team can edit, and which of them
/// someone has written in.
#[laravel::auth::page(home)]
pub async fn index(user: Authenticated<User>) -> laravel::Result<View> {
    let posts = Post::query()
        .filter(Post::team_id.eq(user.team_id))
        .order_by(Post::id.asc())
        .get()
        .await?;
    let mut rows = Vec::new();
    for post in &posts {
        // The body lives in a yrby document bound to the post.
        let written = post.document("body").state().await?.is_some();
        rows.push(json!({ "id": post.id, "title": post.title, "written": written }));
    }
    Ok(view("posts", data! { posts => rows, name => &user.name }))
}

/// `GET /posts/{post}`: the editor page.
pub async fn show(user: Authenticated<User>, post: Post) -> laravel::Result<View> {
    user.authorize(PostPolicy::edit, &post).await?;
    // Who this person is, for everyone else's carets and "here now" lists.
    let colors = ["#2563eb", "#db2777", "#059669", "#d97706", "#7c3aed"];
    let color = colors[user.name.len() % colors.len()];
    Ok(view(
        "post",
        data! {
            post_id => post.id,
            title => &post.title,
            name => &user.name,
            // The post's body, for the page's `yrby_document(body)`.
            body => post.document("body"),
            user => json!({ "name": user.name, "color": color }),
        },
    ))
}

/// `GET /posts/{post}/react`: the same editor as a React component, the
/// way a page is written in an app made with `laravel new`.
pub async fn show_react(user: Authenticated<User>, post: Post) -> laravel::Result<View> {
    user.authorize(PostPolicy::edit, &post).await?;
    Ok(view(
        "post_react",
        data! {
            title => &post.title,
            name => &user.name,
            // To the page this is the document's URL, for `useDocument`.
            body => post.document("body"),
        },
    ))
}

/// `GET /posts/{post}/vue`: the same editor as a Vue component.
pub async fn show_vue(user: Authenticated<User>, post: Post) -> laravel::Result<View> {
    user.authorize(PostPolicy::edit, &post).await?;
    Ok(view(
        "post_vue",
        data! {
            title => &post.title,
            name => &user.name,
            // To the page this is the document's URL, for `useDocument`.
            body => post.document("body"),
        },
    ))
}

/// `GET /posts/{post}/read`: the post as a page to read, with no editor and
/// no JavaScript. The server turns the stored document into the HTML the
/// Tiptap editor would give for it, and into plain text for a preview.
pub async fn read(user: Authenticated<User>, post: Post) -> laravel::Result<View> {
    user.authorize(PostPolicy::edit, &post).await?;
    // Loaded once, for both renderings below.
    let doc = post.document("body").y_doc().await?;
    let tiptap = ProseMirror::tiptap();
    Ok(view(
        "post_read",
        data! {
            post_id => post.id,
            title => &post.title,
            name => &user.name,
            // Nobody has written in it yet: there is nothing to show.
            body => tiptap.to_html(&doc).unwrap_or_default(),
            text => tiptap.to_text(&doc).unwrap_or_default(),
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

/// `POST /posts/{post}/review`: the server writes into the post's body, and
/// every open editor shows it. A job or a console command would call
/// `edit` the same way.
pub async fn review(user: Authenticated<User>, post: Post) -> laravel::Result<Json<Value>> {
    user.authorize(PostPolicy::edit, &post).await?;
    let note = format!("Reviewed by {}.", user.name);
    let update = post
        .document("body")
        .edit(|doc| {
            // Tiptap keeps its content in the XML fragment "default", where
            // a paragraph is an element that holds text.
            let body = doc.get_or_insert_xml_fragment("default");
            let paragraph = XmlElementPrelim::new("paragraph", [XmlTextPrelim::new(note).into()]);
            body.push_back(&mut doc.transact_mut(), paragraph);
        })
        .await?;
    Ok(Json(json!({ "changed": update.is_some() })))
}
