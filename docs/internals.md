# How yrby-laravel works inside

This is for people changing the crate or curious about the design. To use
it in an app, see the [README](../README.md).

There are two layers. `yrby-core` holds the rules for syncing and storing a
Yjs document, with no framework in it. This crate connects those rules to
Laravel Rust's routes, database and broadcasting. The code below is from
`src/lib.rs`, `src/routes.rs` and `src/store.rs`, trimmed where marked.
Sections 1 to 7 follow one keystroke from the request to the acknowledgment.
Section 8 covers how a document is tied to a record, section 9 what a model
declares, and section 10 how server code edits a document.

## 1. The provider adds a service and a migration, and no routes

```rust
// src/lib.rs
impl ServiceProvider for YrbyServiceProvider {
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
    // config() reads YRBY_COMPACT_EVERY and YRBY_ENCRYPT.
}
```

A document's route belongs to the app, so that the app's own middleware,
session and policy stand in front of every request. The crate has no say in
who may edit, and holds no secret.

## 2. The app's route authorizes, and the key names the channel

The app registers the route, so it is in the app's `web` group, behind the
app's middleware. One more line, once, registers every document's channel:

```rust
// examples/demo/src/routes.rs
route.document("/posts/{post}/body", "body", PostPolicy::edit);
channel.documents();
```

`route.document` is an extension trait on Laravel's `Router`. It registers
an ordinary `POST` handler, the one an app would otherwise write by hand,
and returns the `Route`:

```rust
// src/routes.rs, trimmed
impl DocumentRoutes for Router {
    fn document<M, U, A, K>(&mut self, uri: &str, name: &'static str, ability: A) -> &mut Route
    where
        M: Collaborative + RouteModel,
        U: Authenticatable,
        A: for<'a> Ability<U, &'a M, K> + 'static,
        K: 'static,
    {
        let registered = declare(&pattern::<M>(name), move |channels| {
            channels.document::<M, U, A, K>(name, ability);
        });
        self.post(
            uri,
            move |user: Authenticated<U>, Bound(record): Bound<M>, yrby: Inject<Yrby>, request: Request| async move {
                // (refuses to run if the document's channel was never registered)
                user.authorize(ability, &record).await?;
                yrby.sync_for(&record, name, &request).await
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

A package can't register a channel on its own: `routing.channels(...)`
defines the one `/broadcasting/auth` route, and it belongs to the app. The
router and the channel list are also built by separate callbacks that share
nothing. So `route.document` writes down each document it declares, with a
closure that knows how to register its channel, and `channel.documents()`,
called from the app's own channel list, runs them:

```rust
// src/routes.rs, trimmed
struct Declared {
    pattern: String,                                  // yrby.post.{post}.body
    add: Arc<dyn Fn(&mut Channels) + Send + Sync>,
    registered: Arc<AtomicBool>,
}

static DECLARED: Mutex<Vec<Declared>> = Mutex::new(Vec::new());

impl DocumentChannels for Channels {
    fn documents(&mut self) -> &mut Self {
        for add in /* every declared document's */ {
            add(self);
        }
        self
    }

    fn document<M, U, A, K>(&mut self, name: &str, ability: A) -> &mut Self {
        let pattern = pattern::<M>(name);
        declare(&pattern, /* how to add it */).store(true, Ordering::Relaxed);
        self.private(&pattern, move |Bound(record): Bound<M>, user: Authenticated<U>| async move {
            user.can(ability, &record).await
        })
    }
}
```

- **The list is for the process, not the app.** Laravel hands the two
  callbacks nothing in common to hang it on. An app is one per process, so
  this is the same thing, except in a test binary that builds several
  different apps, where one app's `documents()` also registers channels
  another app declared. Each is still guarded by its own policy.
- **The order matters.** `documents()` registers what has been declared so
  far, so `.web(..)` has to come before `.channels(..)` in `with_routing`,
  as it does in a new app. Laravel runs the callbacks in that order.
- **A route knows whether its channel exists.** Each handler holds its
  document's `registered` flag and refuses to run while it is false, with a
  message that says to add `channel.documents()`. Otherwise the mistake is
  silent: what one person types is saved, and nobody else ever sees it.
- **`channel.document(name, ability)`** registers one channel directly, for
  a document whose route the app wrote itself.

The channel is named after the document's key, so the app could also
register the pattern by hand. The name is no secret; the policy check is
what protects it.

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

## 3. `sync_for` reads the request and hands it to the engine

The browser posts one of two bodies to the route. Nothing about the request
is kept between them, so any process can serve any document. The engine is
built per request, from the store, a relay that knows which socket to leave
out, and an authorizer.

```rust
// src/lib.rs
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum SyncRequest {
    Open,                      // {"op": "open"}
    Message { data: Value },   // {"op": "message", "data": {update, id}}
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
            Ok(Json(json!({ "channel": Yrby::channel(key), "handshake": opened.handshake })))
        }
        SyncRequest::Message { data } => {
            let replies = engine.receive(key, &data).await?;
            Ok(Json(Value::Array(replies)))
        }
    }
}
```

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

On MySQL and MariaDB the migration widens the binary columns, because the
schema builder's `binary` is a 64 KB `blob` there.

When a document is encrypted (its model declares it, or `YRBY_ENCRYPT=true`
covers every document; see section 9), the store encrypts each update and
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

`sync_for(&post, "body", &request)` names the document after the record, and
when a page opens it, records which record and attribute the document holds.
Both come from Laravel's own description of the model, so the package needs
no configuration and never sees your types:

```rust
// src/lib.rs
pub fn key_for<M: Model>(record: &M, name: &str) -> String {
    // M::META.morph is the name Laravel stores for this model in a
    // polymorphic type column: "post" for Post, or #[model(morph = "..")].
    format!("{}/{}/{}", M::META.morph, M::META.key.get(record), name)
}

pub async fn sync_for<M: Collaborative>(
    &self,
    record: &M,
    name: &str,
    request: &Request,
) -> laravel::Result<Json<Value>> {
    let key = Self::key_for(record, name);
    let body: SyncRequest = parse_body(request)?;
    // Once per page load, not on every keystroke.
    if matches!(body, SyncRequest::Open) {
        self.store
            .bind(&key, M::META.morph, *M::META.key.get(record), name)
            .await
            .map_err(plain)?;
    }
    self.handle(&key, body, socket_of(request), M::encrypts(name)).await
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
  `state_for` asks only for a `Model`.
- **`YRBY_ENCRYPT=true` is the store's own default,** so it encrypts every
  document, declared or not. The Rails gem has no such switch.
- **The clone is two fields,** the compaction threshold and the flag. The
  store holds no connection; it uses Laravel's.

## 10. Server code edits a document the way a browser does

`edit` loads the document, lets a closure change it, and collects what
changed by listening to the document rather than comparing before and after.
A comparison of state vectors would miss a deletion, which adds nothing new.

```rust
// src/lib.rs, trimmed
pub async fn edit<M: Collaborative>(
    &self,
    record: &M,
    name: &str,
    change: impl FnOnce(&Doc),
) -> laravel::Result<Option<Vec<u8>>> {
    let doc = self.y_doc_for(record, name).await?;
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

    self.append(record, name, &update).await?;      // bind, then store
    let frame = Message::Sync(SyncMessage::Update(update.clone())).encode_v1();
    ReverbRelay { socket: None }                    // nobody is left out
        .relay(&Self::key_for(record, name), json!({ "update": STANDARD.encode(frame) }).to_string())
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

