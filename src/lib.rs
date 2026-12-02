//! yrby's collaborative documents for [Laravel Rust](https://laravel.com/rust).
//!
//! Reverb speaks the Pusher protocol, where the server never sees what a client
//! sends over its socket. So a client sends its changes over HTTP, to a route
//! in your app, and the app relays them to everyone else through Reverb.
//!
//! Your app owns that route, one per document, and guards it the way it
//! guards any other: with the session and a policy. Then it hands the
//! request to [`Yrby::sync_for`]:
//!
//! ```ignore
//! // POST /posts/{post}/body
//! pub async fn body(
//!     user: Authenticated<User>,
//!     post: Post,
//!     yrby: Inject<Yrby>,
//!     request: Request,
//! ) -> laravel::Result<Json<Value>> {
//!     user.authorize(PostPolicy::edit, &post).await?;
//!     yrby.sync_for(&post, "body", &request).await
//! }
//! ```
//!
//! Every request goes through that check, so someone who loses access is
//! refused on their next change. There are no tokens to issue, sign or
//! expire, and nothing here decides who may edit: your route does.
//!
//! The browser sends the route two kinds of request:
//!
//! - `{"op": "open"}` is answered with `{channel, handshake}`: the private
//!   channel to listen on, and the server's SyncStep1.
//! - `{"op": "message", "data": {update, id}}` handles one yrby message. It
//!   stores a change, broadcasts it to the channel as an `update` event,
//!   leaving out the socket named in `X-Socket-ID`, and answers the messages
//!   for the sender: a sync reply or `{ack: id}`.
//!
//! [`Yrby::sync_for`] names a document after a record and binds it to that
//! record in `y_documents`, in the columns Laravel's polymorphic
//! relationships use (`record_type`, `record_id`, plus `name` for the
//! attribute). [`Yrby::state_for`], [`Yrby::document_for`] and
//! [`Yrby::forget`] find it again from the record, and an app can declare its
//! own `#[morph_to]` model over the table to relate the two.
//!
//! Register [`YrbyServiceProvider`] in `src/app.rs`. A document's changes go
//! out on a private channel named after its key (see [`Yrby::channel`]), so
//! authorize that channel in `src/routes/channels.rs` the way you authorize
//! any other: with the record and the user. For a post's body, which
//! [`Yrby::sync_for`] keys `post/{id}/body`:
//!
//! ```ignore
//! channel.private("yrby.post.{post}.body", async |post: Post, user: Authenticated<User>| {
//!     user.can(PostPolicy::edit, &post).await
//! });
//! ```

mod routes;
mod store;

use std::sync::Arc;

use async_trait::async_trait;
use laravel::broadcast;
use laravel::config::{Config, Env, Section};
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
use laravel::model::Model;
use laravel::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};
use yrby_core::engine::{DocumentAuthorizer, DocumentEngine, EngineError, Identity, Relay};
use yrby_core::store::DocumentStore;

pub use routes::{DocumentChannels, DocumentRoutes};
pub use store::{DatabaseStore, Document};

/// The broadcast event a relayed change arrives as.
pub const UPDATE_EVENT: &str = "update";

#[derive(Debug, Clone, Section)]
pub struct YrbyConfig {
    /// How many changes a document collects before they are folded into
    /// its snapshot.
    #[env("YRBY_COMPACT_EVERY", default = 64)]
    pub compact_every: i64,
    /// Encrypt documents at rest with Laravel's encrypter (`APP_KEY`).
    #[env("YRBY_ENCRYPT", default = false)]
    pub encrypt: bool,
}

/// Adds yrby's migration and the [`Yrby`] service. It adds no routes: a
/// document's route is your app's (see [`Yrby::sync_for`]).
pub struct YrbyServiceProvider;

impl ServiceProvider for YrbyServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        app.singleton(async |app| {
            let config = app.config().section::<YrbyConfig>();
            Ok(Yrby::new().store(
                DatabaseStore::default()
                    .compact_every(config.compact_every)
                    .encrypt(config.encrypt),
            ))
        });
        app.migrations()
            .add(laravel::db::migrations!("database/migrations"));
    }
}

/// Declares a model's collaborative documents, as `has_collaborative_document`
/// does in yrby's Rails gem. Implement it for every model that has documents;
/// an empty `impl Collaborative for Post {}` means none of them need options.
///
/// ```ignore
/// impl Collaborative for Post {
///     const DOCUMENTS: &'static [DocumentOptions] = &[DocumentOptions::new("body").encrypted()];
/// }
/// ```
pub trait Collaborative: Model<Key = i64> {
    /// The attributes that need options. Any other attribute is stored plain.
    const DOCUMENTS: &'static [DocumentOptions] = &[];

    /// Whether attribute `name`'s document is stored encrypted.
    fn encrypts(name: &str) -> bool {
        Self::DOCUMENTS
            .iter()
            .any(|document| document.name == name && document.encrypted)
    }
}

/// How one attribute's document is stored.
#[derive(Debug, Clone, Copy)]
pub struct DocumentOptions {
    name: &'static str,
    encrypted: bool,
}

impl DocumentOptions {
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            encrypted: false,
        }
    }

    /// Encrypt this document at rest with Laravel's encrypter (`APP_KEY`).
    pub const fn encrypted(mut self) -> Self {
        self.encrypted = true;
        self
    }
}

/// Syncs documents for routes that have already decided who may edit them,
/// and finds a record's documents again.
#[derive(Clone, Default)]
pub struct Yrby {
    store: Arc<DatabaseStore>,
}

/// Reverb's limit on a channel name, `private-` prefix included.
const MAX_CHANNEL_NAME: usize = 164;

impl Yrby {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn store(mut self, store: DatabaseStore) -> Self {
        self.store = Arc::new(store);
        self
    }

    /// The key of the document that holds attribute `name` of `record`: the
    /// model's morph name, its id and the attribute, such as `post/42/body`.
    /// Its channel is then `yrby.post.42.body`.
    pub fn key_for<M: Model>(record: &M, name: &str) -> String {
        format!("{}/{}/{}", M::META.morph, M::META.key.get(record), name)
    }

    /// Handle one sync request for attribute `name` of `record`, and answer
    /// it. Call it from a route of your own, after authorizing the request:
    ///
    /// ```ignore
    /// user.authorize(PostPolicy::edit, &post).await?;
    /// yrby.sync_for(&post, "body", &request).await
    /// ```
    ///
    /// **This checks nothing about who is asking.** Whoever reaches it may
    /// read and change the document, so the route decides, on every request.
    ///
    /// The document is keyed by [`key_for`](Self::key_for). When a page opens
    /// it, this also records which record and attribute the document holds,
    /// so [`document_for`](Self::document_for) and
    /// [`state_for`](Self::state_for) can find it.
    pub async fn sync_for<M: Collaborative>(
        &self,
        record: &M,
        name: &str,
        request: &Request,
    ) -> laravel::Result<Json<Value>> {
        let key = Self::key_for(record, name);
        let body: SyncRequest = parse_body(request)?;
        if matches!(body, SyncRequest::Open) {
            self.store
                .bind(&key, M::META.morph, *M::META.key.get(record), name)
                .await
                .map_err(|error| laravel::Error::msg(error.to_string()))?;
        }
        self.handle(&key, body, socket_of(request), M::encrypts(name))
            .await
    }

    /// [`sync_for`](Self::sync_for) for a document that belongs to no
    /// record, under any `key`. The same warning applies: authorize first.
    pub async fn sync(&self, key: &str, request: &Request) -> laravel::Result<Json<Value>> {
        self.handle(key, parse_body(request)?, socket_of(request), false)
            .await
    }

    async fn handle(
        &self,
        key: &str,
        body: SyncRequest,
        socket: Option<String>,
        encrypt: bool,
    ) -> laravel::Result<Json<Value>> {
        // A document its model declares encrypted is written encrypted,
        // whatever YRBY_ENCRYPT says. Reading never needs to know: an
        // encrypted value says so itself.
        let store = if encrypt {
            Arc::new(self.store.as_ref().clone().encrypt(true))
        } else {
            self.store.clone()
        };
        let engine = DocumentEngine::new(
            store,
            Arc::new(ReverbRelay { socket }),
            Arc::new(Authorized),
        );
        match body {
            SyncRequest::Open => {
                let channel = Yrby::channel(key);
                if "private-".len() + channel.chars().count() > MAX_CHANNEL_NAME {
                    return Err(laravel::Error::msg(format!(
                        "yrby-laravel: the document key {key:?} is too long for a channel name"
                    )));
                }
                let opened = engine
                    .open(&Identity::default(), key, "")
                    .await
                    .map_err(|error| laravel::Error::msg(error.to_string()))?
                    .ok_or_else(|| laravel::Error::msg("yrby-laravel: the document didn't open"))?;
                Ok(Json(json!({
                    "channel": channel,
                    "handshake": opened.handshake,
                })))
            }
            SyncRequest::Message { data } => {
                let replies = engine
                    .receive(key, &data)
                    .await
                    .map_err(|error| laravel::Error::msg(error.to_string()))?;
                Ok(Json(Value::Array(replies)))
            }
        }
    }

    /// The document that holds attribute `name` of `record`, if anyone has
    /// opened it yet.
    pub async fn document_for<M: Model<Key = i64>>(
        &self,
        record: &M,
        name: &str,
    ) -> laravel::Result<Option<Document>> {
        self.store
            .bound(M::META.morph, *M::META.key.get(record), name)
            .await
            .map_err(|error| laravel::Error::msg(error.to_string()))
    }

    /// The contents of attribute `name` of `record`, as one Yjs update, or
    /// `None` if nothing has been written. Apply it to a `yrs::Doc` to read it.
    pub async fn state_for<M: Model<Key = i64>>(
        &self,
        record: &M,
        name: &str,
    ) -> laravel::Result<Option<Vec<u8>>> {
        self.store
            .load(&Self::key_for(record, name))
            .await
            .map_err(|error| laravel::Error::msg(error.to_string()))
    }

    /// Delete the document that holds attribute `name` of `record`, with
    /// every change stored for it. Call it when the record is deleted.
    pub async fn forget<M: Model<Key = i64>>(&self, record: &M, name: &str) -> laravel::Result<()> {
        self.store
            .delete(&Self::key_for(record, name))
            .await
            .map_err(|error| laravel::Error::msg(error.to_string()))
    }

    /// The private channel a document's changes go out on, without Pusher's
    /// `private-` prefix: `yrby.` and the key, with each `/` as a `.`. The
    /// document `post/42/body` broadcasts on `yrby.post.42.body`, so the app
    /// can register `yrby.post.{post}.body` and authorize it with the post.
    ///
    /// The name is no secret. What protects a document's changes is the
    /// app's callback for the channel, which Laravel runs each time someone
    /// subscribes.
    ///
    /// Any other character that isn't a letter, a digit, `_` or `-` is written
    /// as `=` and its byte in hex, so two keys never share a channel.
    pub fn channel(key: &str) -> String {
        let mut name = String::from("yrby.");
        for byte in key.bytes() {
            match byte {
                b'/' => name.push('.'),
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' => name.push(byte as char),
                _ => name.push_str(&format!("={byte:02X}")),
            }
        }
        name
    }
}

/// Sends a change to every subscriber except the socket that made it.
struct ReverbRelay {
    socket: Option<String>,
}

impl ReverbRelay {
    async fn send(&self, channel: &str, event: &str, payload: Value) -> Result<(), EngineError> {
        let send = broadcast::private(channel.to_string()).send_now(event.to_string(), payload);
        let send = match &self.socket {
            Some(socket) => send.except_socket(socket.clone()),
            None => send,
        };
        send.await.map_err(|error| error.to_string())?;
        Ok(())
    }
}

#[async_trait]
impl Relay for ReverbRelay {
    async fn relay(&self, key: &str, message: String) -> Result<(), EngineError> {
        let channel = Yrby::channel(key);
        let payload: Value = serde_json::from_str(&message)?;
        let Some(encoded) = payload
            .get("update")
            .and_then(Value::as_str)
            .filter(|encoded| encoded.len() > MAX_PART_CHARS)
        else {
            return self.send(&channel, UPDATE_EVENT, payload).await;
        };
        // Reverb refuses a publish over REVERB_MAX_REQUEST_SIZE (10 KB by
        // default), so a large change goes out in parts, in order, and the
        // client puts them back together. Base64 splits anywhere.
        let parts: Vec<&str> = encoded
            .as_bytes()
            .chunks(MAX_PART_CHARS)
            .map(|chunk| std::str::from_utf8(chunk).expect("base64 is ASCII"))
            .collect();
        let id = PART_IDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let id = format!("{}-{id}", std::process::id());
        for (index, data) in parts.iter().enumerate() {
            let part = json!({ "id": id, "index": index, "count": parts.len(), "data": data });
            self.send(&channel, UPDATE_PART_EVENT, part).await?;
        }
        Ok(())
    }
}

/// The broadcast event each part of a large change arrives as.
pub const UPDATE_PART_EVENT: &str = "update-part";

/// The most base64 characters one broadcast carries, leaving room under
/// Reverb's default 10 KB publish limit for the envelope.
pub const MAX_PART_CHARS: usize = 6_000;

static PART_IDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The engine asks an authorizer which document a subscription may open.
/// Here the app's route has already decided, so the answer is the key the
/// route named.
struct Authorized;

#[async_trait]
impl DocumentAuthorizer for Authorized {
    async fn authorize(&self, _identity: &Identity, key: &str, _name: &str) -> Option<String> {
        Some(key.to_string())
    }
}

/// What the browser posts to a document's route.
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum SyncRequest {
    Open,
    Message { data: Value },
}

// `request.json()` reads only `#[laravel::input]` types, so parse the raw body.
fn parse_body<T: serde::de::DeserializeOwned>(request: &Request) -> laravel::Result<T> {
    let body = request.content().or_abort(400)?;
    serde_json::from_slice(body).ok().or_abort(400)
}

/// The socket that sent a change, which Echo names in `X-Socket-ID`, so the
/// change isn't broadcast back to it.
fn socket_of(request: &Request) -> Option<String> {
    request
        .header("x-socket-id")
        .filter(|socket| !socket.is_empty())
        .map(str::to_string)
}
