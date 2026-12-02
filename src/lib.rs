//! yrby's collaborative documents for [Laravel Rust](https://laravel.com/rust).
//!
//! Reverb speaks the Pusher protocol, where the server never sees what a client
//! sends over its socket. So a client sends its changes over HTTP, and the
//! server relays them to everyone else through Reverb:
//!
//! - `POST /api/yrby/open` with `{grant, name}` checks the grant and answers
//!   `{channel, handshake}`: the private channel to listen on, and the
//!   server's SyncStep1.
//! - `POST /api/yrby/message` with `{grant, name, data}` handles one yrby
//!   message (`data` is `{update, id}`). It stores a change, broadcasts it to
//!   the channel as an `update` event, leaving out the socket named in
//!   `X-Socket-ID`, and answers the messages for the sender: a sync reply or
//!   `{ack: id}`.
//!
//! Every request carries the grant, so the routes keep no session and any
//! process can serve any document.
//!
//! Register [`YrbyServiceProvider`] in `src/app.rs`. A document's changes go
//! out on a private channel named after its key (see [`Yrby::channel`]), so
//! authorize that channel in `src/routes/channels.rs` the way you authorize
//! any other: with the record and the user. For a post's body, which
//! [`Yrby::grant_for`] keys `post/{id}/body`:
//!
//! ```ignore
//! channel.private("yrby.post.{post}.body", async |post: Post, user: Authenticated<User>| {
//!     user.can(PostPolicy::edit, &post).await
//! });
//! ```

mod store;

use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use laravel::broadcast;
use laravel::config::{Config, Env, Section};
use laravel::container::{Inject, Registrar};
use laravel::foundation::ServiceProvider;
use laravel::model::Model;
use laravel::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};
use yrby_core::engine::{DocumentEngine, EngineError, Identity, Relay};
use yrby_core::grant::GrantSigner;
use yrby_core::store::DocumentStore;

pub use store::{DatabaseStore, Document};

/// The broadcast event a relayed change arrives as.
pub const UPDATE_EVENT: &str = "update";

#[derive(Debug, Clone, Section)]
pub struct YrbyConfig {
    /// Signs and checks document grants, and derives channel names.
    #[env("YRBY_SECRET", default = "")]
    pub secret: String,
    /// How many changes a document collects before they are folded into
    /// its snapshot.
    #[env("YRBY_COMPACT_EVERY", default = 64)]
    pub compact_every: i64,
    /// Encrypt documents at rest with Laravel's encrypter (`APP_KEY`).
    #[env("YRBY_ENCRYPT", default = false)]
    pub encrypt: bool,
}

/// Adds yrby's routes, its migration, and the services they use.
pub struct YrbyServiceProvider;

impl ServiceProvider for YrbyServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        app.singleton(async |app| {
            let config = app.config().section::<YrbyConfig>();
            if config.secret.is_empty() {
                return Err(laravel::Error::msg("yrby-laravel: set YRBY_SECRET"));
            }
            Ok(Yrby::new(&config.secret).store(
                DatabaseStore::default()
                    .compact_every(config.compact_every)
                    .encrypt(config.encrypt),
            ))
        });
        app.routing().api(|route| {
            route.post("/yrby/open", open);
            route.post("/yrby/message", message);
            // SPIKE: a document addressed by a temporary signed URL, in
            // place of a grant in the request body.
            route
                .post("/yrby/documents/{document}", signed_sync)
                .middleware(laravel::http::middleware::ValidateSignature);
        });
        app.migrations()
            .add(laravel::db::migrations!("database/migrations"));
    }

    // Console commands boot the app too (`key:generate` on a fresh checkout,
    // before there is a .env), so a missing secret is a warning here. The
    // routes fail when they first need it.
    async fn boot(&self, app: &laravel::container::Container) -> laravel::Result<()> {
        if app.config().section::<YrbyConfig>().secret.is_empty() {
            tracing::warn!("yrby-laravel: YRBY_SECRET isn't set; its routes will fail until it is");
        }
        Ok(())
    }
}

/// The grant signer, from `YRBY_SECRET`, and the document store.
#[derive(Clone)]
pub struct Yrby {
    signer: GrantSigner,
    store: Arc<DatabaseStore>,
}

/// Reverb's limit on a channel name, `private-` prefix included.
const MAX_CHANNEL_NAME: usize = 164;

impl Yrby {
    pub fn new(secret: &str) -> Self {
        Self {
            signer: GrantSigner::new(secret),
            store: Arc::new(DatabaseStore::default()),
        }
    }

    pub fn store(mut self, store: DatabaseStore) -> Self {
        self.store = Arc::new(store);
        self
    }

    /// A grant that opens document `key` as attribute `name` for
    /// `ttl_seconds`. Hand it to the page that edits the document.
    pub fn grant(&self, key: &str, name: &str, ttl_seconds: i64) -> String {
        self.signer.sign(key, name, ttl_seconds)
    }

    /// The key of the document that holds attribute `name` of `record`: the
    /// model's morph name, its id and the attribute, such as `post/42/body`.
    /// Its channel is then `yrby.post.42.body`.
    pub fn key_for<M: Model>(record: &M, name: &str) -> String {
        format!("{}/{}/{}", M::META.morph, M::META.key.get(record), name)
    }

    /// A grant for attribute `name` of `record`, like [`grant`](Self::grant)
    /// with [`key_for`](Self::key_for). It also records which record and
    /// attribute the document holds, so [`document_for`](Self::document_for)
    /// and [`state_for`](Self::state_for) can find it.
    pub async fn grant_for<M: Model<Key = i64>>(
        &self,
        record: &M,
        name: &str,
        ttl_seconds: i64,
    ) -> laravel::Result<String> {
        let key = Self::key_for(record, name);
        self.store
            .bind(&key, M::META.morph, *M::META.key.get(record), name)
            .await
            .map_err(|error| laravel::Error::msg(error.to_string()))?;
        Ok(self.grant(&key, name, ttl_seconds))
    }

    /// The document that holds attribute `name` of `record`, if anyone has
    /// been granted it yet.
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

    // SPIKE ------------------------------------------------------------------

    /// Handle one sync request for the document `key`, for a caller that has
    /// already decided this request may touch it. The body is
    /// `{"op": "open"}`, answered with `{channel, handshake}`, or
    /// `{"op": "message", "data": {...}}`, answered with the replies.
    pub async fn sync(&self, key: &str, request: &Request) -> laravel::Result<Json<Value>> {
        let socket = request
            .header("x-socket-id")
            .filter(|socket| !socket.is_empty())
            .map(str::to_string);
        let body: SyncRequest = parse_body(request)?;
        let engine = DocumentEngine::new(
            self.store.clone(),
            Arc::new(ReverbRelay { socket }),
            Arc::new(Trusted),
        );
        match body.op.as_str() {
            "open" => {
                let opened = engine
                    .open(&Identity::default(), key, "")
                    .await
                    .map_err(|error| laravel::Error::msg(error.to_string()))?
                    .or_abort(403)?;
                Ok(Json(json!({
                    "channel": Yrby::channel(&opened.key),
                    "handshake": opened.handshake,
                })))
            }
            "message" => {
                let replies = engine
                    .receive(key, &body.data)
                    .await
                    .map_err(|error| laravel::Error::msg(error.to_string()))?;
                Ok(Json(Value::Array(replies)))
            }
            _ => Err(laravel::abort(400)),
        }
    }

    /// [`sync`](Self::sync) for attribute `name` of `record`, binding the
    /// document to the record on the way.
    pub async fn sync_for<M: Model<Key = i64>>(
        &self,
        record: &M,
        name: &str,
        request: &Request,
    ) -> laravel::Result<Json<Value>> {
        let key = Self::key_for(record, name);
        self.store
            .bind(&key, M::META.morph, *M::META.key.get(record), name)
            .await
            .map_err(|error| laravel::Error::msg(error.to_string()))?;
        self.sync(&key, request).await
    }

    /// A URL that lets its holder sync attribute `name` of `record` for
    /// `ttl_seconds`: Laravel's temporary signed route, signed with `APP_KEY`.
    pub async fn signed_url_for<M: Model<Key = i64>>(
        &self,
        record: &M,
        name: &str,
        ttl_seconds: i64,
    ) -> laravel::Result<String> {
        let key = Self::key_for(record, name);
        self.store
            .bind(&key, M::META.morph, *M::META.key.get(record), name)
            .await
            .map_err(|error| laravel::Error::msg(error.to_string()))?;
        laravel::url::temporary_signed_route(
            signed_sync,
            ttl_seconds.seconds(),
            URL_SAFE_NO_PAD.encode(&key),
        )
    }

    // ------------------------------------------------------------------------

    fn engine(&self, socket: Option<String>) -> DocumentEngine {
        DocumentEngine::new(
            self.store.clone(),
            Arc::new(ReverbRelay { socket }),
            Arc::new(self.signer.clone()),
        )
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

// SPIKE: the engine's authorizer when the route has already authorized the
// request. It is handed the document's key where a grant would go.
struct Trusted;

#[async_trait]
impl yrby_core::engine::DocumentAuthorizer for Trusted {
    async fn authorize(&self, _identity: &Identity, key: &str, _name: &str) -> Option<String> {
        Some(key.to_string())
    }
}

#[derive(Deserialize)]
struct SyncRequest {
    op: String,
    #[serde(default)]
    data: Value,
}

/// SPIKE: `POST /api/yrby/documents/{document}?expires=…&signature=…`. The
/// signature middleware has already checked the URL, which names the document.
pub async fn signed_sync(
    Params(document): Params<String>,
    yrby: Inject<Yrby>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    let key = URL_SAFE_NO_PAD
        .decode(&document)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .or_abort(404)?;
    yrby.sync(&key, &request).await
}

#[derive(Deserialize)]
struct OpenRequest {
    grant: String,
    name: String,
}

#[derive(Deserialize)]
struct MessageRequest {
    grant: String,
    name: String,
    data: Value,
}

// `request.json()` reads only `#[laravel::input]` types, so parse the raw body.
fn parse_body<T: serde::de::DeserializeOwned>(request: &Request) -> laravel::Result<T> {
    let body = request.content().or_abort(400)?;
    serde_json::from_slice(body).ok().or_abort(400)
}

/// `POST /api/yrby/open`: `{channel, handshake}`, or `403` for a bad grant.
pub async fn open(yrby: Inject<Yrby>, request: Request) -> laravel::Result<Json<Value>> {
    let body: OpenRequest = parse_body(&request)?;
    let engine = yrby.engine(None);
    let opened = engine
        .open(&Identity::default(), &body.grant, &body.name)
        .await
        .map_err(|error| laravel::Error::msg(error.to_string()))?
        .or_abort(403)?;
    let channel = Yrby::channel(&opened.key);
    if "private-".len() + channel.chars().count() > MAX_CHANNEL_NAME {
        return Err(laravel::Error::msg(format!(
            "yrby-laravel: the document key {:?} is too long for a channel name",
            opened.key
        )));
    }
    Ok(Json(json!({
        "channel": channel,
        "handshake": opened.handshake,
    })))
}

/// `POST /api/yrby/message`: the replies for the sender, as a JSON array.
pub async fn message(yrby: Inject<Yrby>, request: Request) -> laravel::Result<Json<Value>> {
    let socket = request
        .header("x-socket-id")
        .filter(|socket| !socket.is_empty())
        .map(str::to_string);
    let body: MessageRequest = parse_body(&request)?;
    let key = yrby.signer.verify(&body.grant, &body.name).or_abort(403)?;
    let replies = yrby
        .engine(socket)
        .receive(&key, &body.data)
        .await
        .map_err(|error| laravel::Error::msg(error.to_string()))?;
    Ok(Json(Value::Array(replies)))
}
