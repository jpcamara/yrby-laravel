//! yrby's collaborative documents for [Laravel Rust](https://laravel.com/rust).
//!
//! Reverb speaks the Pusher protocol, where the server never sees what a client
//! sends over its socket. So a client sends its changes over HTTP, to a route
//! in your app, and the app relays them to everyone else through Reverb.
//!
//! Your app owns that route, one per document, and guards it the way it
//! guards any other: with the session and a policy. The model says it has
//! documents, and a route names the policy method that decides who may
//! edit. That is all the server code a document needs:
//!
//! ```ignore
//! // src/models.rs
//! impl Collaborative for Post {}
//!
//! // src/routes/web.rs
//! route.document("/posts/{post}/body", "body", PostPolicy::edit);
//! ```
//!
//! [`DocumentRoutes::document`] registers the `POST` route. On every request
//! it requires a signed-in user, finds the record with route model binding,
//! checks the policy, and hands the request to the record's document. So someone
//! who loses access is refused on their next change. There are no tokens to
//! issue, sign or expire.
//!
//! A route that needs more than one policy check is an ordinary handler:
//!
//! ```ignore
//! // POST /posts/{post}/body
//! pub async fn body(
//!     user: Authenticated<User>,
//!     post: Post,
//!     request: Request,
//! ) -> laravel::Result<Json<Value>> {
//!     user.authorize(PostPolicy::edit, &post).await?;
//!     post.document("body").sync(&request).await
//! }
//! ```
//!
//! The browser sends the route three kinds of request:
//!
//! - `{"op": "open"}` is answered with `{channel, handshake, reverb}`: the
//!   private channel to listen on, the server's SyncStep1, and where the
//!   app's Reverb server is, so the page needs no Echo setup of its own.
//! - `{"op": "subscribe", "socket_id": ...}` signs the page's subscription
//!   to that channel. It is this route that lets someone listen, with the
//!   same check that lets them write, so the app registers no channel.
//! - `{"op": "message", "data": {update, id}}` handles one yrby message. It
//!   stores a change, broadcasts it to the channel as an `update` event,
//!   leaving out the socket named in `X-Socket-ID`, and answers the messages
//!   for the sender: a sync reply or `{ack: id}`.
//!
//! [`Collaborative`] is also where a model declares a document encrypted,
//! per attribute, as `has_collaborative_document :body, encrypted: true`
//! does in yrby's Rails gem.
//!
//! A record hands out its documents, the way a searchable model hands out
//! `Post::search`: [`post.document("body")`](Collaborative::document) is a
//! [`CollaborativeDocument`]. It is named after the record and bound to it
//! in `y_documents`, in the columns Laravel's polymorphic relationships use
//! (`record_type`, `record_id`, plus `name` for the attribute). Server code
//! works with it from anywhere, with nothing to inject:
//! [`edit`](CollaborativeDocument::edit) changes it and tells the open
//! editors, [`y_doc`](CollaborativeDocument::y_doc) and
//! [`state`](CollaborativeDocument::state) read it,
//! [`to_html`](CollaborativeDocument::to_html) renders it with
//! [`ProseMirror`] or [`Lexical`], and
//! [`forget`](CollaborativeDocument::forget) deletes it. An app can declare
//! its own `#[morph_to]` model over the table to relate the two.
//!
//! [`document`] is a document that belongs to no record, under a key of
//! your choosing.
//!
//! Register [`YrbyServiceProvider`] in `src/app.rs`.

mod document;
mod routes;
mod store;

use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, KeyInit, Mac};
use laravel::broadcast;
use laravel::config::{Config, Env, Section};
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
use laravel::model::Model;
use laravel::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::Sha256;
use yrby_core::engine::{DocumentAuthorizer, DocumentEngine, EngineError, Identity, Relay};
use yrby_core::store::DocumentStore;
use yrby_core::yrs::sync::{Message, SyncMessage};
use yrby_core::yrs::updates::decoder::Decode;
use yrby_core::yrs::updates::encoder::Encode;
use yrby_core::yrs::{Doc, Transact, Update};

pub use document::{CollaborativeDocument, document};
pub use routes::DocumentRoutes;
pub use store::{DatabaseStore, Document};
/// The `yrs` this package reads and writes documents with. Use it for the
/// document [`CollaborativeDocument::edit`] and
/// [`CollaborativeDocument::y_doc`] hand you, so your app and this package
/// agree on the version.
pub use yrby_core::yrs;

/// Turning a document into HTML or plain text on the server, with no Node
/// and no headless browser.
///
/// [`ProseMirror::tiptap`] renders what a Tiptap editor wrote, with the same
/// HTML the editor's own `getHTML()` gives. [`Lexical::new`] renders core
/// Lexical, and an editor's own nodes come in as rules. Both also read a
/// document as plain text, one line per block, for a search index or a
/// preview.
///
/// ```ignore
/// use yrby_laravel::ProseMirror;
///
/// let tiptap = ProseMirror::tiptap();
/// let html = post.document("body").to_html(&tiptap).await?.unwrap_or_default();
/// let text = post.document("body").to_text(&tiptap).await?.unwrap_or_default();
/// ```
///
/// `to_html` gives `None` for a document nobody has written in yet, and for
/// one the other kind of editor wrote. An app's own node types render
/// through rules: see [`ProseMirror::node`] and [`Lexical::node`].
pub mod render {
    pub use lexical_yjs_html::Lexical;
    pub use prosemirror_yjs_html::{
        Content, MarkRule, Node, NodeRule, ProseMirror, Rules, escape_attr, escape_text,
    };
    use yrby_core::yrs::Doc;

    /// A renderer [`CollaborativeDocument::to_html`](crate::CollaborativeDocument::to_html)
    /// can use: [`ProseMirror`] or [`Lexical`]. Each reads its editor's
    /// default root.
    pub trait Render {
        fn html(&self, doc: &Doc) -> Option<String>;
        fn text(&self, doc: &Doc) -> Option<String>;
    }

    impl Render for ProseMirror {
        fn html(&self, doc: &Doc) -> Option<String> {
            self.to_html(doc)
        }
        fn text(&self, doc: &Doc) -> Option<String> {
            self.to_text(doc)
        }
    }

    impl Render for Lexical {
        fn html(&self, doc: &Doc) -> Option<String> {
            self.to_html(doc)
        }
        fn text(&self, doc: &Doc) -> Option<String> {
            self.to_text(doc)
        }
    }
}
pub use render::{Lexical, ProseMirror};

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
/// document's route is your app's (see [`DocumentRoutes::document`]).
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

    /// The document that holds attribute `name` of this record, as
    /// `post.collaborative_document(:body)` is in yrby's Rails gem. Getting
    /// it reads nothing: see [`CollaborativeDocument`] for what it does.
    ///
    /// ```ignore
    /// post.document("body").sync(&request).await        // in its route
    /// post.document("body").edit(|doc| { /* ... */ }).await?;
    /// post.document("body").to_html(&ProseMirror::tiptap()).await?;
    /// ```
    ///
    /// If the model lists its documents in [`DOCUMENTS`](Self::DOCUMENTS),
    /// only those names work, and any other is an error when the document
    /// is used. A model with an empty `impl` takes any name.
    fn document(&self, name: &str) -> CollaborativeDocument
    where
        Self: Sized,
    {
        CollaborativeDocument::of(self, name)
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

/// The service behind [`CollaborativeDocument`]: the store and the sync
/// rules. Apps reach documents through [`Collaborative::document`] and
/// [`document`], which use the one [`YrbyServiceProvider`] registered. Its
/// own methods take the record and the name, and do the same things.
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
        self.sync_at(&record.document(name), request).await
    }

    /// [`sync_for`](Self::sync_for) for a document that belongs to no
    /// record, under any `key`. The same warning applies: authorize first.
    pub async fn sync(&self, key: &str, request: &Request) -> laravel::Result<Json<Value>> {
        self.sync_at(&document(key), request).await
    }

    pub(crate) async fn sync_at(
        &self,
        document: &CollaborativeDocument,
        request: &Request,
    ) -> laravel::Result<Json<Value>> {
        document.declared()?;
        let body: SyncRequest = parse_body(request)?;
        if matches!(body, SyncRequest::Open) {
            self.bind(document, &self.store).await?;
        }
        self.handle(&document.key, body, socket_of(request), document.encrypt)
            .await
    }

    /// Record which attribute of which record a document holds, if it
    /// belongs to one.
    async fn bind(
        &self,
        document: &CollaborativeDocument,
        store: &DatabaseStore,
    ) -> laravel::Result<()> {
        let Some(binding) = &document.binding else {
            return Ok(());
        };
        store
            .bind(
                &document.key,
                &binding.record_type,
                binding.record_id,
                &binding.name,
            )
            .await
            .map_err(plain)
    }

    async fn handle(
        &self,
        key: &str,
        body: SyncRequest,
        socket: Option<String>,
        encrypt: bool,
    ) -> laravel::Result<Json<Value>> {
        let engine = DocumentEngine::new(
            self.writing(encrypt),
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
                    .map_err(plain)?
                    .ok_or_else(|| laravel::Error::msg("yrby-laravel: the document didn't open"))?;
                Ok(Json(json!({
                    "channel": channel,
                    "handshake": opened.handshake,
                    "reverb": reverb().as_ref().map(browser_connection),
                })))
            }
            // The browser's socket asks to join the document's channel.
            // The route has already checked the session and the policy, so
            // sign the subscription, as Laravel's /broadcasting/auth does
            // for a channel in the app's own list.
            SyncRequest::Subscribe { socket_id } => {
                // Pusher's socket ids are two numbers and a dot. Nothing
                // else may go into what gets signed.
                let valid = socket_id.len() <= 200
                    && socket_id.split_once('.').is_some_and(|(left, right)| {
                        !left.is_empty()
                            && !right.is_empty()
                            && (left.bytes().chain(right.bytes())).all(|byte| byte.is_ascii_digit())
                    });
                if !valid {
                    return Err(laravel::abort(400));
                }
                let settings = reverb().ok_or_else(|| {
                    laravel::abort_with(
                        409,
                        "yrby-laravel: BROADCAST_CONNECTION isn't `reverb`, so there is no channel to join.",
                    )
                })?;
                // The Pusher protocol's proof that the app let this socket
                // into this channel: the app key, and the socket and channel
                // signed with the app secret.
                let channel = format!("private-{}", Yrby::channel(key));
                let mut mac = Hmac::<Sha256>::new_from_slice(settings.secret.as_bytes())
                    .expect("HMAC accepts keys of any length");
                mac.update(format!("{socket_id}:{channel}").as_bytes());
                let signature = hex::encode(mac.finalize().into_bytes());
                Ok(Json(
                    json!({ "auth": format!("{}:{signature}", settings.key) }),
                ))
            }
            SyncRequest::Message { data } => {
                let replies = engine.receive(key, &data).await.map_err(plain)?;
                Ok(Json(Value::Array(replies)))
            }
        }
    }

    /// The store to write a document through. A document its model declares
    /// encrypted is written encrypted, whatever YRBY_ENCRYPT says. Reading
    /// never needs to know: an encrypted value says so itself.
    fn writing(&self, encrypt: bool) -> Arc<DatabaseStore> {
        if encrypt {
            Arc::new(self.store.as_ref().clone().encrypt(true))
        } else {
            self.store.clone()
        }
    }

    /// Change attribute `name` of `record` from server code, the way a
    /// browser does: `change` gets the current document, what it changed is
    /// stored, and every open editor is sent the change. Returns the change
    /// as a Yjs update, or `None` when `change` wrote nothing.
    ///
    /// ```ignore
    /// use yrby_laravel::yrs::{Text, Transact};
    ///
    /// yrby.edit(&post, "body", |doc| {
    ///     let text = doc.get_or_insert_text("body");
    ///     let mut txn = doc.transact_mut();
    ///     let end = text.len(&txn);
    ///     text.insert(&mut txn, end, "Reviewed by ops.");
    /// })
    /// .await?;
    /// ```
    ///
    /// Like [`sync_for`](Self::sync_for), this checks nothing about who is
    /// asking. It is for code that already may: a job, a command, a handler
    /// that has authorized its request.
    pub async fn edit<M: Collaborative>(
        &self,
        record: &M,
        name: &str,
        change: impl FnOnce(&Doc),
    ) -> laravel::Result<Option<Vec<u8>>> {
        self.edit_at(&record.document(name), change).await
    }

    pub(crate) async fn edit_at(
        &self,
        document: &CollaborativeDocument,
        change: impl FnOnce(&Doc),
    ) -> laravel::Result<Option<Vec<u8>>> {
        document.declared()?;
        let doc = self.y_doc_at(&document.key).await?;
        let changes = Arc::new(std::sync::Mutex::new(Vec::<Vec<u8>>::new()));
        let seen = changes.clone();
        doc.observe_update_v1("yrby-laravel", move |_, event| {
            seen.lock().unwrap().push(event.update.clone());
        })
        .map_err(plain)?;
        change(&doc);
        doc.unobserve_update_v1("yrby-laravel").map_err(plain)?;
        let changes = std::mem::take(&mut *changes.lock().unwrap());
        let update = match changes.len() {
            0 => return Ok(None),
            1 => changes.into_iter().next().expect("one change"),
            _ => yrs::merge_updates_v1(&changes).map_err(plain)?,
        };

        self.append_at(document, &update).await?;
        let frame = Message::Sync(SyncMessage::Update(update.clone())).encode_v1();
        let message = json!({ "update": STANDARD.encode(frame) }).to_string();
        ReverbRelay { socket: None }
            .relay(&document.key, message)
            .await
            .map_err(plain)?;
        Ok(Some(update))
    }

    /// Store one change to attribute `name` of `record`, a Yjs update, and
    /// return once it is saved. Nobody is told: open editors pick it up when
    /// they next sync. [`edit`](Self::edit) stores a change and tells them.
    pub async fn append<M: Collaborative>(
        &self,
        record: &M,
        name: &str,
        update: &[u8],
    ) -> laravel::Result<()> {
        self.append_at(&record.document(name), update).await
    }

    pub(crate) async fn append_at(
        &self,
        document: &CollaborativeDocument,
        update: &[u8],
    ) -> laravel::Result<()> {
        document.declared()?;
        let store = self.writing(document.encrypt);
        self.bind(document, &store).await?;
        store.append(&document.key, update).await.map_err(plain)
    }

    /// Attribute `name` of `record` as a `yrs::Doc`, built from storage on
    /// every call. It is empty if nothing has been written. Changing it
    /// changes only this copy: use [`edit`](Self::edit) to change the
    /// document.
    pub async fn y_doc_for<M: Model<Key = i64>>(
        &self,
        record: &M,
        name: &str,
    ) -> laravel::Result<Doc> {
        self.y_doc_at(&Self::key_for(record, name)).await
    }

    pub(crate) async fn y_doc_at(&self, key: &str) -> laravel::Result<Doc> {
        let doc = Doc::new();
        if let Some(state) = self.state_at(key).await? {
            let update = Update::decode_v1(&state).map_err(plain)?;
            doc.transact_mut().apply_update(update).map_err(plain)?;
        }
        Ok(doc)
    }

    pub(crate) async fn state_at(&self, key: &str) -> laravel::Result<Option<Vec<u8>>> {
        self.store.load(key).await.map_err(plain)
    }

    pub(crate) async fn forget_at(&self, key: &str) -> laravel::Result<()> {
        self.store.delete(key).await.map_err(plain)
    }

    pub(crate) async fn row_at(
        &self,
        document: &CollaborativeDocument,
    ) -> laravel::Result<Option<Document>> {
        match &document.binding {
            Some(binding) => self
                .store
                .bound(&binding.record_type, binding.record_id, &binding.name)
                .await
                .map_err(plain),
            None => self.store.find(&document.key).await.map_err(plain),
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
            .map_err(plain)
    }

    /// The contents of attribute `name` of `record`, as one Yjs update, or
    /// `None` if nothing has been written. Apply it to a `yrs::Doc` to read it.
    pub async fn state_for<M: Model<Key = i64>>(
        &self,
        record: &M,
        name: &str,
    ) -> laravel::Result<Option<Vec<u8>>> {
        self.state_at(&Self::key_for(record, name)).await
    }

    /// Delete the document that holds attribute `name` of `record`, with
    /// every change stored for it. Call it when the record is deleted.
    pub async fn forget<M: Model<Key = i64>>(&self, record: &M, name: &str) -> laravel::Result<()> {
        self.forget_at(&Self::key_for(record, name)).await
    }

    /// The private channel a document's changes go out on, without Pusher's
    /// `private-` prefix: `yrby.` and the key, with each `/` as a `.`. The
    /// document `post/42/body` broadcasts on `yrby.post.42.body`.
    ///
    /// The name is no secret. What protects a document's changes is the
    /// document's route: a browser may join the channel only with a
    /// signature that route gives it.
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
    Subscribe { socket_id: String },
}

/// The app's Reverb connection, if broadcasting goes to Reverb.
fn reverb() -> Option<laravel::config::broadcasting::Reverb> {
    let config = laravel::config();
    let broadcasting = &config.broadcasting;
    match broadcasting.connections.get(&broadcasting.default) {
        Some(laravel::config::broadcasting::ConnectionConfig::Reverb(settings)) => {
            Some(settings.clone())
        }
        _ => None,
    }
}

/// What a browser needs to connect to Reverb: the public key and where the
/// server is. Never the secret. The page needs no Echo setup of its own.
fn browser_connection(settings: &laravel::config::broadcasting::Reverb) -> Value {
    let (scheme, rest) = settings
        .endpoint
        .split_once("://")
        .unwrap_or(("http", settings.endpoint.as_str()));
    let authority = rest.split('/').next().unwrap_or(rest);
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|byte| byte.is_ascii_digit()) => {
            (host, port.parse::<u16>().ok())
        }
        _ => (authority, None),
    };
    json!({
        "key": settings.key,
        "host": host,
        "port": port.unwrap_or(if scheme == "https" { 443 } else { 80 }),
        "scheme": scheme,
    })
}

fn plain(error: impl std::fmt::Display) -> laravel::Error {
    laravel::Error::msg(error.to_string())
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
