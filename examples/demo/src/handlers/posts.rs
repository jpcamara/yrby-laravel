use laravel::config::Section;
use laravel::container::Inject;
use laravel::prelude::*;
use laravel::view::View;
use serde_json::{Value, json};
use yrby_laravel::Yrby;
use yrby_laravel::yrs::{Transact, XmlElementPrelim, XmlFragment, XmlTextPrelim};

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

/// `POST /posts/{post}/review`: the server writes into the post's body, and
/// every open editor shows it. A job or a console command would call
/// `yrby.edit` the same way.
pub async fn review(
    user: Authenticated<User>,
    post: Post,
    yrby: Inject<Yrby>,
) -> laravel::Result<Json<Value>> {
    user.authorize(PostPolicy::edit, &post).await?;
    let note = format!("Reviewed by {}.", user.name);
    let update = yrby
        .edit(&post, "body", |doc| {
            // Tiptap keeps its content in the XML fragment "default", where
            // a paragraph is an element that holds text.
            let body = doc.get_or_insert_xml_fragment("default");
            let paragraph = XmlElementPrelim::new("paragraph", [XmlTextPrelim::new(note).into()]);
            body.push_back(&mut doc.transact_mut(), paragraph);
        })
        .await?;
    Ok(Json(json!({ "changed": update.is_some() })))
}

/// SPIKE. `GET /posts/{post}/socket`: a WebSocket the app itself serves,
/// with no Reverb in between. The session and the policy are checked on the
/// upgrade request, like any route. Then each text frame is answered from
/// inside the socket's task, using the database and yrby, to see whether
/// app code still works there.
pub async fn socket(
    user: Authenticated<User>,
    post: Post,
    yrby: Inject<Yrby>,
    upgrade: axum::extract::ws::WebSocketUpgrade,
) -> laravel::Result<axum::response::Response> {
    use axum::extract::ws::Message;
    user.authorize(PostPolicy::edit, &post).await?;
    let name = user.name.clone();
    // axum runs the socket on a plain tokio task, which doesn't have
    // Laravel's application context, so the database isn't reachable from
    // it. `laravel::task::spawn` carries the context, so the socket is
    // handed to a task started here, in the handler.
    let (hand_over, handed) = tokio::sync::oneshot::channel::<axum::extract::ws::WebSocket>();
    laravel::task::spawn(async move {
        let Ok(mut socket) = handed.await else { return };
        let _ = socket
            .send(Message::Text(format!("hello {name}").into()))
            .await;
        while let Some(Ok(Message::Text(text))) = socket.recv().await {
            let reply = match text.as_str() {
                "title" => match Post::query().filter(Post::id.eq(post.id)).first().await {
                    Ok(Some(found)) => format!("title: {}", found.title),
                    other => format!("title failed: {:?}", other.map(|_| ()).err()),
                },
                "state" => match yrby.state_for(&post, "body").await {
                    Ok(state) => format!("state: {} bytes", state.map_or(0, |s| s.len())),
                    Err(error) => format!("state failed: {error}"),
                },
                "edit" => match yrby
                    .edit(&post, "body", |doc| {
                        let body = doc.get_or_insert_xml_fragment("default");
                        let text = XmlTextPrelim::new("From the socket.");
                        body.push_back(
                            &mut doc.transact_mut(),
                            XmlElementPrelim::new("paragraph", [text.into()]),
                        );
                    })
                    .await
                {
                    Ok(update) => format!("edit: {} bytes", update.map_or(0, |u| u.len())),
                    Err(error) => format!("edit failed: {error}"),
                },
                other => format!("echo: {other}"),
            };
            if socket.send(Message::Text(reply.into())).await.is_err() {
                break;
            }
        }
    });
    Ok(upgrade.on_upgrade(move |socket| async move {
        let _ = hand_over.send(socket);
    }))
}
