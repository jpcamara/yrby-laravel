# How yrby-laravel works inside

This is for people changing the crate or curious about the design. To use
it in an app, see the [README](../README.md).

There are two layers. `yrby-core` holds the rules for syncing and storing a
Yjs document, with no framework in it. This crate connects those rules to
Laravel Rust's routes, database and broadcasting. The code below is from
`src/lib.rs`, `src/routes.rs` and `src/store.rs`, trimmed where marked.
Sections 1 to 7 follow one keystroke from the request to the acknowledgment.
Section 8 covers how a document is tied to a record, section 9 what a model
declares, section 10 how server code edits a document, section 11 how it
reads one as HTML, and section 12 how a record hands out its documents.

## 1. The provider adds a service and a migration, and no routes

```rust
// src/lib.rs
impl ServiceProvider for YrbyServiceProvider {
    fn register(&self, app: &mut Registrar) {
        app.singleton(async |app| {
            let config = app.config().section::<YrbyConfig>();
            Ok(Yrby::new().store(DatabaseStore::default().compact_every(config.compact_every)))
        });
        app.migrations()
            .add(laravel::db::migrations!("database/migrations"));
    }
    // config() reads YRBY_COMPACT_EVERY.
}
```

A document's route belongs to the app, so that the app's own middleware,
session and policy stand in front of every request. The crate has no say in
who may edit, and holds no secret.

## 2. The app's route authorizes, and the key names the channel

The app registers the route, so it is in the app's `web` group, behind the
app's middleware:

```rust
// examples/demo/src/routes.rs
route.document("/posts/{post}/body", "body", PostPolicy::edit);
```

`route.document` is an extension trait on Laravel's `Router`. It registers
an ordinary `POST` handler, the one an app would otherwise write by hand,
and returns the `Route`:

```rust
// src/routes.rs
impl DocumentRoutes for Router {
    fn document<M, U, A, K>(&mut self, uri: &str, name: &'static str, ability: A) -> &mut Route
    where
        M: Collaborative + RouteModel,
        U: Authenticatable,
        A: for<'a> Ability<U, &'a M, K> + 'static,
        K: 'static,
    {
        self.post(
            uri,
            move |user: Authenticated<U>, Bound(record): Bound<M>, request: Request| async move {
                user.authorize(ability, &record).await?;
                record.document(name).sync(&request).await
            },
        )
    }
}
```

- **`Authenticated<U>`** is Laravel's extractor for the signed-in user. A
  guest never reaches the closure.
- **`Bound<M>`** is route model binding for a type the handler doesn't name:
  it finds the record from the route's `{post}`, or answers `404`.
- **`Ability<U, &M, K>`** is what a `#[policy]` method is, so
  `PostPolicy::edit` fixes both `U` and `M` and the call names neither.
- **`user.authorize`** answers `403` when the policy says no.

A document's changes go out on a private Reverb channel named after its
key. The app registers no channel for it. Laravel keeps one channel list per
app, served at `/broadcasting/auth`, and a package can't add to it. More to
the point, a second list would be a second place to decide who may read a
document. So the route that decides who may write also signs who may listen
(section 3), and the browser package asks it instead of asking
`/broadcasting/auth`.

```rust
// src/lib.rs
impl Yrby {
    /// `post/42/body` broadcasts on `yrby.post.42.body`.
    pub fn channel(key: &str) -> String {
        let mut name = String::from("yrby.");
        for byte in key.bytes() {
            match byte {
                b'/' => name.push('.'),
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' => name.push(byte as char),
                // Escaped, so two keys never share a channel.
                _ => name.push_str(&format!("={byte:02X}")),
            }
        }
        name
    }
}
```

## 3. `sync` reads the request and hands it to the engine

The browser posts one of three bodies to the route. Nothing about the
request is kept between them, so any process can serve any document. The
engine is built per request, from the store, a relay that knows which socket
to leave out, and an authorizer.

```rust
// src/lib.rs, trimmed
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum SyncRequest {
    Open,                           // {"op": "open"}
    Message { data: Value },        // {"op": "message", "data": {update, id}}
    Subscribe { socket_id: String } // {"op": "subscribe", "socket_id": "123.456"}
}

async fn handle(
    &self,
    key: &str,
    body: SyncRequest,
    socket: Option<String>,   // from X-Socket-ID
    encrypt: bool,            // what the model declared (section 9)
) -> laravel::Result<Json<Value>> {
    let engine = DocumentEngine::new(
        self.writing(encrypt),
        Arc::new(ReverbRelay { socket }),
        Arc::new(Authorized),
    );
    match body {
        SyncRequest::Open => {
            // (refuses a key too long for a Reverb channel name)
            let opened = engine.open(&Identity::default(), key, "").await?;
            Ok(Json(json!({
                "channel": Yrby::channel(key),
                "handshake": opened.handshake,
                // The app's Reverb address and public key, or null if
                // BROADCAST_CONNECTION isn't reverb.
                "reverb": reverb().as_ref().map(browser_connection),
            })))
        }
        SyncRequest::Message { data } => {
            let replies = engine.receive(key, &data).await?;
            Ok(Json(Value::Array(replies)))
        }
        SyncRequest::Subscribe { socket_id } => {
            // (400 unless socket_id is digits, a dot, digits)
            let settings = reverb().ok_or_else(|| laravel::abort_with(409, "..."))?;
            let channel = format!("private-{}", Yrby::channel(key));
            let mut mac = Hmac::<Sha256>::new_from_slice(settings.secret.as_bytes())?;
            mac.update(format!("{socket_id}:{channel}").as_bytes());
            let signature = hex::encode(mac.finalize().into_bytes());
            Ok(Json(json!({ "auth": format!("{}:{signature}", settings.key) })))
        }
    }
}
```

- **`open` tells the browser where Reverb is,** from the app's own
  broadcasting configuration: the public key and the host, port and scheme
  of `REVERB_HOST` and friends. So the page configures nothing, and the
  secret never leaves the server.
- **`subscribe` is the Pusher protocol's channel authorization.** Reverb
  lets a socket into a private channel only if the subscription carries the
  app key and an HMAC-SHA256 of `socket_id:channel` under the app secret.
  That is exactly what Laravel's `/broadcasting/auth` answers for a channel
  in the app's list. Here the document's route answers it, after the same
  session and policy check as a change. A test compares the answer with a
  signature computed independently, and the end-to-end tests subscribe to a
  real Reverb with it.
- **Only a real socket id is signed.** Anything else, such as an id with a
  `:` that would let a caller choose the channel inside the signed text,
  is a `400`.
- **Laravel's own signing function isn't public,** so this uses the `hmac`
  and `sha2` crates, the ones Laravel itself uses for it.

`yrby-core`'s engine asks an authorizer which document a subscription may
open. yrby's other servers answer by checking a signed grant. Here the app's
route has already decided, so the authorizer returns the key it was given:

```rust
// src/lib.rs
struct Authorized;

#[async_trait]
impl DocumentAuthorizer for Authorized {
    async fn authorize(&self, _identity: &Identity, key: &str, _name: &str) -> Option<String> {
        Some(key.to_string())
    }
}
```

## 4. The engine stores, then relays, then acknowledges

This part is `yrby-core`, shared with yrby's other servers. A document change
is appended to the store first. Only then is it relayed, and only then does
the sender get its ack. If either step fails, the `?` returns early: there is
no ack, and the client sends the change again.

```rust
// yrby-core: engine.rs
// A document change: record, then relay, then (in the caller) ack.
2 => match protocol::merged_doc_update(bytes) {
    Ok(Some(update)) => {
        self.store.append(key, &update).await?;
        self.distribute(key, encoded).await?;
        Ok(Outcome::Recorded)
    }
    // ...
},

// Acked only once recorded and relayed. The ack goes to the sender alone.
if let (Some(id), Outcome::Recorded) = (id, outcome) {
    replies.push(json!({ "ack": id }));
}
```

The engine only knows two traits, which this crate implements:

```rust
// yrby-core: store.rs and engine.rs
pub trait DocumentStore: Send + Sync + 'static {
    async fn load(&self, key: &str) -> Result<Option<Vec<u8>>, StoreError>;
    async fn append(&self, key: &str, update: &[u8]) -> Result<(), StoreError>;
    // Optional: answer the sync handshake from stored rows.
    async fn sync_state(&self, key: &str) -> Result<Option<Vec<u8>>, StoreError>;
    async fn sync_diff(&self, key: &str, state_vector: &[u8])
        -> Result<Option<Vec<Vec<u8>>>, StoreError>;
}

pub trait Relay: Send + Sync + 'static {
    async fn relay(&self, key: &str, message: String) -> Result<(), EngineError>;
}
```

## 5. The store appends a row, and compacts at the threshold

Every query goes through Laravel's query builder, so the same code runs on
PostgreSQL, MySQL, MariaDB and SQLite.

```rust
// src/store.rs
async fn append(&self, key: &str, update: &[u8]) -> Result<(), StoreError> {
    let id = Self::document_id_or_create(key).await?;
    let payload = update.to_vec();
    let now = laravel::now();
    db::table(UPDATES)
        .insert(values! { document_id: id, payload: payload, created_at: now })
        .await
        .map_err(error)?;

    let rows = db::table(UPDATES)
        .filter(col("document_id").eq(id))
        .count()
        .await
        .map_err(error)?;
    if rows >= self.compact_every.unsigned_abs() {
        // The update is already durable, so the append has succeeded.
        if let Err(error) = self.compact(id).await {
            tracing::warn!(key, %error, "[yrby] compaction failed; will retry on a later append");
        }
    }
    Ok(())
}
```

Compaction runs in one transaction, under a lock on the document's row. It
merges the snapshot with every row it read and deletes exactly those rows, so
a row that arrives mid-compaction stays for next time. The merge works on
bytes and never asks which updates "applied": an update that arrived before
the one it depends on is kept, and heals when the missing one arrives.

```rust
// src/store.rs, inside db::transaction(async |_| { ... })
// Lock the document's row. SQLite has no row locks; its single writer
// serializes the transactions instead.
let Some((key, state)) = db::table(DOCUMENTS)
    .filter(col("id").eq(document_id))
    .lock_for_update()
    .select(["key", "state"])
    .first::<(String, Option<Vec<u8>>)>()
    .await?
else {
    return Ok(());
};
let rows: Vec<(i64, Vec<u8>)> = db::table(UPDATES)
    .filter(col("document_id").eq(document_id))
    .order_by("id")
    .select(["id", "payload"])
    .get()
    .await?;

// Decrypting, merging and encrypting are CPU work, so they run on the
// blocking pool (trimmed: the decrypt and encrypt steps are shown below).
let Compaction { state, state_vector, delete } =
    task::spawn_blocking(move || compaction::compact(state.as_deref(), &rows))
        .await
        .map_err(plain)??;

db::table(DOCUMENTS)
    .filter(col("id").eq(document_id))
    .update(values! { state: state, state_vector: state_vector, updated_at: now })
    .await?;
db::table(UPDATES)
    .filter(col("id").is_in(&delete))
    .delete()
    .await?;
```

On Postgres an app can keep `y_document_updates` as an insert-only log (see
[the README](../README.md#an-insert-only-log-on-postgres) and
`src/insert_only_log.rs`). The store then differs at two points above. It
reads only the rows no snapshot has folded, along with the Postgres snapshot
it read them under. And where the code above deletes the rows, it writes
that snapshot to `y_documents.folded`, so later reads skip them.

On MySQL and MariaDB the migration widens the binary columns, because the
schema builder's `binary` is a 64 KB `blob` there.

When a document is encrypted (its model declares it, or a keyed document's
handle says `.encrypted()`; see section 9), the store encrypts each update and
snapshot before writing it and decrypts on the way back, inside the same blocking tasks as
the merges. It uses `laravel::crypt`, which only handles strings, so the
bytes go in as base64 after the document's key, and the result is stored
behind a five-byte marker:

```rust
// src/store.rs
/// What an encrypted value starts with. A Yjs update that begins `00 00` is
/// the empty update and ends there, so no stored update can start this way.
const ENCRYPTED: &[u8] = b"\0\0YL1";

fn seal(key: &str, bytes: &[u8]) -> laravel::Result<Vec<u8>> {
    let sealed = crypt::encrypt_string(&format!("{key}\n{}", STANDARD.encode(bytes)))?;
    Ok([ENCRYPTED, sealed.as_bytes()].concat())
}

fn open(key: &str, stored: Vec<u8>) -> laravel::Result<Vec<u8>> {
    let Some(sealed) = stored.strip_prefix(ENCRYPTED) else {
        return Ok(stored); // written before encryption was on
    };
    let text = crypt::decrypt_string(std::str::from_utf8(sealed).map_err(plain)?)?;
    match text.split_once('\n') {
        Some((owner, bytes)) if owner == key => STANDARD.decode(bytes).map_err(plain),
        _ => Err(/* encrypted for another document */),
    }
}
```

The blocking tasks are `laravel::task::spawn_blocking`, not Tokio's, because
Laravel's carries the application with it and the encrypter needs that.

## 6. The relay broadcasts through Reverb, to everyone but the sender

```rust
// src/lib.rs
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
```

Reverb refuses a publish over 10 KB by default, so a larger change goes out
as several `update-part` events, in order. The browser consumer puts them
back together before handing the change to Yjs.

```rust
// src/lib.rs, in ReverbRelay::relay
let parts: Vec<&str> = encoded
    .as_bytes()
    .chunks(MAX_PART_CHARS) // 6,000 base64 characters
    .map(|chunk| std::str::from_utf8(chunk).expect("base64 is ASCII"))
    .collect();
for (index, data) in parts.iter().enumerate() {
    let part = json!({ "id": id, "index": index, "count": parts.len(), "data": data });
    self.send(&channel, UPDATE_PART_EVENT, part).await?;
}
```

- **The browser's address can differ from the app's.** The app publishes to
  Reverb at `REVERB_HOST`, which must be a bare origin. Behind a proxy the
  browser reaches Reverb somewhere else, perhaps under a path, so
  `YRBY_REVERB_URL` names that address for `open` to report, and the
  browser package passes its path to Pusher as `wsPath`. `examples/live`
  runs this way.

## 7. A joining client is served from stored rows

When a client opens a document, the store answers the sync handshake from
the tail rows and the snapshot, without building the document in memory. The
tail is read before the snapshot: if a compaction commits between the two
reads, the client gets a row twice, which is harmless, and never misses one.

```rust
// src/store.rs
async fn sync_diff(&self, key: &str, state_vector: &[u8])
    -> Result<Option<Vec<Vec<u8>>>, StoreError>
{
    let (tail, state) = match Self::document_id(key).await? {
        Some(id) => (Self::tail(id).await?, Self::snapshot(id).await?),
        None => (Vec::new(), None),
    };
    let (key, state_vector) = (key.to_string(), state_vector.to_vec());
    task::spawn_blocking(move || {
        let state = state.map(|state| open(&key, state)).transpose()?;
        let tail = open_all(&key, tail)?;
        compaction::sync_diff(state.as_deref(), &tail, &state_vector).map_err(plain)
    })
    .await
    .map_err(plain)
    .and_then(|parts| parts)
    .map(Some)
    .map_err(error)
}
```

The engine sends the last of those parts as the SyncStep2 and the others as
updates before it, so a client that counts itself synced at SyncStep2 already
holds the whole document.

## 8. A document is bound to a record with Laravel's polymorphic columns

`post.document("body")` names the document after the record, and when a page
opens it, `sync` records which record and attribute the document holds. Both
come from Laravel's own description of the model, so the package needs no
configuration and never sees your types:

```rust
// src/lib.rs
pub(crate) fn key_for<M: Model>(record: &M, name: &str) -> String {
    // M::META.morph is the name Laravel stores for this model in a
    // polymorphic type column: "post" for Post, or #[model(morph = "..")].
    format!("{}/{}/{}", M::META.morph, M::META.key.get(record), name)
}

// src/document.rs: what `post.document("body")` holds
CollaborativeDocument {
    key: Yrby::key_for(record, name),
    binding: Some(Binding {
        record_type: M::META.morph.to_string(),
        record_id: *M::META.key.get(record),
        name: name.to_string(),
    }),
    encrypt: M::encrypts(name),      // section 9
    undeclared,                       // section 12
}

// src/lib.rs
pub(crate) async fn sync_at(
    &self,
    document: &CollaborativeDocument,
    request: &Request,
) -> laravel::Result<Json<Value>> {
    document.declared()?;
    let body: SyncRequest = parse_body(request)?;
    // Once per page load, not on every keystroke.
    if matches!(body, SyncRequest::Open) {
        self.bind(document, &self.store).await?;
    }
    self.handle(&document.key, body, socket_of(request), document.encrypt).await
}
```

The migration creates the columns with the schema builder's own helper, so
they are exactly what a `#[morph_to]` field reads:

```rust
// database/migrations/2026_12_01_000000_create_y_tables.rs
table.string("key").unique();
table.nullable_morphs("record");   // record_type, record_id, and an index
table.string("name").nullable();
// One document per attribute of a record. Rows with no record hold nulls
// here, which a unique index doesn't compare.
table.unique(["record_type", "record_id", "name"]);
```

`bind` makes sure the row exists and carries the binding. A document whose
changes arrived before anything bound it has a row with only a key; `bind`
adopts that row, so there is never a second one:

```rust
// src/store.rs, trimmed
match existing {
    Some(Document { record_type: Some(_), .. }) => {}          // already bound
    Some(_) => { /* a key-only row: fill in record_type, record_id, name */ }
    None => { /* insert the row with the key and the binding */ }
}
```

The package stops there. A typed relationship needs a `#[morph]` enum that
lists every parent model, and only the app can write that, so the app
declares its own small model over `y_documents`. Because `record_type` holds
the model's morph name, that model's `MorphType` reads the rows as they are.
The README shows the demo's, and the end-to-end test checks
`post.documents()` against it.

## 9. A model declares its documents, and which are encrypted

yrby's Rails gem declares a document on the model
(`has_collaborative_document :body, encrypted: true`). Here that is a trait
with one associated constant, so the declaration is data the compiler
checks and costs nothing at run time:

```rust
// src/lib.rs
pub trait Collaborative: Model<Key = i64> {
    /// The attributes that need options. Any other attribute is stored plain.
    const DOCUMENTS: &'static [DocumentOptions] = &[];

    fn encrypts(name: &str) -> bool {
        Self::DOCUMENTS
            .iter()
            .any(|document| document.name == name && document.encrypted)
    }
}

// An app's model:
impl Collaborative for Post {
    const DOCUMENTS: &'static [DocumentOptions] = &[DocumentOptions::new("body").encrypted()];
}
```

Everything that writes a record's document asks for `M: Collaborative`, and
picks its store from the declaration:

```rust
// src/lib.rs
fn writing(&self, encrypt: bool) -> Arc<DatabaseStore> {
    if encrypt {
        Arc::new(self.store.as_ref().clone().encrypt(true))
    } else {
        self.store.clone()
    }
}
```

- **Only writing needs the declaration.** An encrypted value starts with a
  marker (section 5), so reading works the same for every document, and
  reading never asks whether a document was declared encrypted.
- **There is no setting that encrypts everything.** `YRBY_ENCRYPT` once
  did; it was removed once encryption could be declared per document, which
  is what the Rails gem does. A document with a key of its own has no model,
  so its handle takes `.encrypted()`, as Rails has `Y::EncryptedDocument`.
  An app that does want every document encrypted registers a `Yrby` whose
  store has `.encrypt(true)`.
- **The clone is two fields,** the compaction threshold and the flag. The
  store holds no connection; it uses Laravel's.

## 10. Server code edits a document the way a browser does

`edit` loads the document, lets a closure change it, and collects what
changed by listening to the document rather than comparing before and after.
A comparison of state vectors would miss a deletion, which adds nothing new.

```rust
// src/lib.rs, trimmed
pub(crate) async fn edit_at(
    &self,
    document: &CollaborativeDocument,
    change: impl FnOnce(&Doc),
) -> laravel::Result<Option<Vec<u8>>> {
    let doc = self.y_doc_at(&document.key).await?;
    let changes = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
    let seen = changes.clone();
    doc.observe_update_v1("yrby-laravel", move |_, event| {
        seen.lock().unwrap().push(event.update.clone());
    })?;
    change(&doc);
    // One update per transaction the closure ran; merged into one change.
    let update = match changes.len() {
        0 => return Ok(None),
        1 => /* the one */,
        _ => yrs::merge_updates_v1(&changes)?,
    };

    self.append_at(document, &update).await?;       // bind, then store
    let frame = Message::Sync(SyncMessage::Update(update.clone())).encode_v1();
    ReverbRelay { socket: None }                    // nobody is left out
        .relay(&document.key, json!({ "update": STANDARD.encode(frame) }).to_string())
        .await?;
    Ok(Some(update))
}
```

The order is the engine's: stored first, then relayed. The broadcast is the
same `update` event a browser's change goes out as, through the same relay,
so a large server edit is split into parts the same way (section 6). No
socket is excluded, because no browser made the change.

Two server edits at once are safe for the same reason two browsers are:
each loads its own `Doc` with its own client id, and Yjs merges the results.


## 11. Reading a document as HTML is a walk over the stored structure

Nothing in the read path is Laravel's. `y_doc` builds a `yrs::Doc` from the
stored rows, and a renderer walks it. `to_html` on the document does both:

```rust
let html = post.document("body").to_html(&ProseMirror::tiptap()).await?;

// The same, in two steps:
let doc = post.document("body").y_doc().await?;
let html = ProseMirror::tiptap().to_html(&doc);
```

The renderers are two crates from yrby, re-exported: `prosemirror-yjs-html`
and `lexical-yjs-html`. They are the same code the Ruby gem's `Y::Tiptap`
runs, so a Tiptap document's HTML is the same in both.

- **An editor stores structure, not HTML.** Tiptap keeps each block as a
  `Y.XmlElement` named for its node type, with formatting as attributes on
  the text. The renderer maps that to the tags the editor itself would
  write, and the tests hold it to HTML captured from a real editor.
- **A preset is a set of rules.** `ProseMirror::new()` knows core
  ProseMirror. `ProseMirror::tiptap()` adds rules for Tiptap's own nodes
  (task lists, mentions, details). An app's `.node(...)` adds more the same
  way, and its rules are checked first.
- **A rule's function runs after the read.** The walk collects each such
  node with its attributes and its already-rendered children, the
  transaction closes, and only then do the functions run. A function can
  query the database or read the same document without holding it.
- **The wrong renderer gives `None`.** Lexical stamps a `__type` on every
  node and ProseMirror doesn't, so each renderer can tell the other's
  document and refuses it.
- **Each call reads from the database.** Nothing is cached. An app that
  shows the same document often can store the HTML when the document
  changes.

## 12. A record hands out its documents, with nothing to inject

Laravel's own search package puts its calls on the model: `Post::search(..)`
needs no service passed in. yrby-laravel follows it. `Collaborative` has one
provided method, and what it returns is a description of the document, not a
connection to anything:

```rust
// src/lib.rs
pub trait Collaborative: Model<Key = i64> {
    const DOCUMENTS: &'static [DocumentOptions] = &[];

    fn document(&self, name: &str) -> CollaborativeDocument
    where
        Self: Sized,
    {
        CollaborativeDocument::of(self, name)
    }
}

// src/document.rs
pub async fn edit(&self, change: impl FnOnce(&Doc)) -> laravel::Result<Option<Vec<u8>>> {
    yrby().await?.edit_at(self, change).await
}

async fn yrby() -> laravel::Result<Inject<Yrby>> {
    laravel::resolve::<Yrby>().await
}
```

- **Each call asks Laravel's container for the service** the provider
  registered, with `laravel::resolve`. That works in a request, a job, a
  command and a test, so the handle works in all of them, and it uses the
  app's setting (`YRBY_COMPACT_EVERY`).
- **`yrby_laravel::document(key)` is the same type** with no record behind
  it. Everything else is shared, so a keyed document can be edited, read
  and rendered like a record's.
- **A listed name is checked, lazily.** `of` compares the name with
  `DOCUMENTS` when the model declares any, and keeps the complaint. Every
  call that touches the database returns it as an error first, so a typo
  fails where it's used and never creates a second document. Search does
  the same with its marks: a filter on an unmarked field is refused before
  the engine is asked.
- **The handle is the only way in.** `Yrby` once had methods that took the
  record and the name (`yrby.edit(&post, "body", ..)`). They ran the same
  code, so they were removed before a first release, and so were
  `Yrby::key_for` and `Yrby::channel`, which the handle's `key()` and
  `channel()` answer. What `Yrby` keeps in public is `new` and `store`:
  enough to register one with a store of your own after the provider, which
  every handle then uses.

## 13. One route for a model, and one element for the page

In yrby's Rails gem a new model needs no server code: a view tag carries a
signed grant that names the record and the attribute, and one channel serves
them all. Here every change is checked against a policy instead, so a model
has to name its policy once. `route.documents` is that one line:

```rust
// src/routes.rs
let uri = format!("{PREFIX}/{morph}/{{{}}}/{{document_name}}", M::PARAMETER);
self.post(&uri, move |user: Authenticated<U>, Bound(record): Bound<M>,
                      Params(named): Params<Named>, request: Request| async move {
    user.authorize(ability, &record).await?;
    let name = named.document_name.as_str();
    let listed = M::DOCUMENTS.iter().any(|document| document.name == name);
    let served = if M::DOCUMENTS.is_empty() { is_segment(name) } else { listed };
    let own_route = OWN_ROUTE.read().is_ok_and(|own| own.contains(&(TypeId::of::<M>(), name)));
    if !served || own_route {
        return Err(laravel::abort(404));
    }
    record.document(name).sync(&request).await
})
```

- **The URL is `/yrby/` and the document's key.** The morph name is fixed
  in the URI, the record comes from route model binding, and only the
  attribute's name is free. `CollaborativeDocument::path` builds the same
  string, so a handler can hand it to the page.
- **The policy runs before the name is looked at,** so someone who may not
  edit the record learns nothing about which documents it has.
- **The name comes from the browser,** which is why it is limited: to the
  model's list when it has one, and otherwise to 64 letters, digits, `_`
  and `-`, which are safe in a key and a channel name.
- **A document with its own `route.document` is left to it.**
  `route.document` records the model and the name in a set, and the shared
  route answers `404` for them. Otherwise a document given a stricter
  policy on its own route could still be reached through the model's. A
  handler written by hand isn't in that set, so the README says to list the
  model's documents in that case.
- **The morph name has to fit in a URL.** `route.documents` panics at
  startup for one that doesn't, such as a class path with `::`.

Nobody types that URL. A record's document serializes as its path, so a
handler passes the document itself to the page:

```rust
// src/document.rs
impl Serialize for CollaborativeDocument {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // ... refuses a name the model doesn't list, and a keyed document ...
        serializer.serialize_str(&self.path())
    }
}
```

- **`data!` and `props!` both serialize what they are given,** so the same
  `post.document("body")` reaches a MiniJinja view and an Inertia page as
  the string `/yrby/post/42/body`.
- **`yrby_document(body)` is a template function** the provider registers
  (`src/tag.rs`), as Laravel's own `csrf_field()` is. It writes the tag,
  escapes every attribute, and puts a map such as `user` in as JSON. It is
  behind the crate's `minijinja` feature, on by default, because a package
  that enables MiniJinja forces it on apps that turned it off.
- **A keyed document fails to serialize,** with a message saying to pass
  its route's URL. It has no route this package knows, and a wrong URL
  would only show up as a 404 in the browser.

The browser's counterpart is `<yrby-document src>` (`js/src/element.ts`),
which is `openDocument` held open for as long as the element is in the
page:

- **It opens in a microtask** after it is connected or its attributes
  change, so a script that sets `user` right after importing the module is
  in time, and moving the element within the page keeps its document.
- **`yrby:synced` carries an `AbortSignal`.** It aborts before the document
  closes, so the editor stops writing first.
- **It has the Rails element's events and fields** (`doc`, `provider`,
  `signal`), so the listener an app writes is the same in both. It has no
  Turbo handling, because a Laravel Rust page isn't cached and restored the
  way a Turbo page is.
