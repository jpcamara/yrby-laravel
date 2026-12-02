# yrby-laravel

Collaborative documents for [Laravel Rust](https://laravel.com/rust), built on
[yrby](https://github.com/jpcamara/yrby). Several people edit the same
[Yjs](https://yjs.dev) document, every change is stored in your app's database
before anyone else sees it, and Reverb carries it to the other editors.

Experimental. Laravel Rust is in beta, and this depends on `yrby-core` from a
branch of yrby ([jpcamara/yrby#115](https://github.com/jpcamara/yrby/pull/115))
until that crate is published.

## How it works

Reverb speaks the Pusher protocol, where the server never sees what a client
sends over its socket. So a client sends its changes over HTTP, and the app
relays them through Reverb:

- `POST /api/yrby/open` checks a grant and answers the document's private
  channel and the server's side of the sync handshake.
- `POST /api/yrby/message` stores a change, broadcasts it to everyone except
  the tab that sent it, and answers with an acknowledgment.

Documents live in two tables, `y_documents` and `y_document_updates`, with
the same schema as yrby's Rails engine. Every 64 changes
(`YRBY_COMPACT_EVERY`) are merged into the document's snapshot.

## Server

```toml
[dependencies]
yrby-laravel = { git = "https://github.com/jpcamara/yrby-laravel" }
```

Register the provider in `src/app.rs`, authorize the channel in
`src/routes/channels.rs`, set `YRBY_SECRET`, and run `laravel migrate`:

```rust
providers.add(yrby_laravel::YrbyServiceProvider);
```

```rust
channel.private("yrby.{token}", yrby_laravel::authorize_channel);
```

A grant opens one document for a limited time. Hand one to a page once your
app has decided the user may edit:

```rust
pub async fn grant(Params(id): Params<i64>, yrby: Inject<Yrby>) -> Json<Value> {
    Json(json!({ "grant": yrby.grant(&format!("posts/{id}/body"), "body", 3600) }))
}
```

## Browser

`js/` holds a consumer for [yrby-client](https://www.npmjs.com/package/yrby-client)
over Laravel Echo. It isn't on npm yet.

```js
import { ActionCableProvider } from "yrby-client";
import { createLaravelConsumer } from "yrby-laravel";

const consumer = createLaravelConsumer({ echo });
const provider = new ActionCableProvider(doc, consumer, "yrby", { grant, name: "body" });
```

Pass `headers` for a CSRF token if your routes need one.

## How the Rust side works

There are two layers. `yrby-core` holds the rules for syncing and storing a
Yjs document, with no framework in it. This crate connects those rules to
Laravel Rust's routes, database and broadcasting. The code below is from
`src/lib.rs` and `src/store.rs`, trimmed where marked, and follows one
keystroke from the request to the acknowledgment.

### 1. The provider adds a service, two routes and a migration

```rust
// src/lib.rs
impl ServiceProvider for YrbyServiceProvider {
    fn register(&self, app: &mut Registrar) {
        app.singleton(async |app| {
            let config = app.config().section::<YrbyConfig>();
            Ok(Yrby::new(&config.secret)
                .store(DatabaseStore::default().compact_every(config.compact_every)))
        });
        app.routing().api(|route| {
            route.post("/yrby/open", open);
            route.post("/yrby/message", message);
        });
        app.migrations()
            .add(laravel::db::migrations!("database/migrations"));
    }
    // config() reads YRBY_SECRET and YRBY_COMPACT_EVERY;
    // boot() refuses to start without a secret.
}
```

### 2. A grant opens one document, and names its channel

`Yrby` signs grants with `yrby-core`'s `GrantSigner` (an HS256 JWT naming one
document and one attribute, with an expiry). The channel name is an HMAC of
the document's key, so a client can't guess another document's channel.

```rust
// src/lib.rs
impl Yrby {
    pub fn grant(&self, key: &str, name: &str, ttl_seconds: i64) -> String {
        self.signer.sign(key, name, ttl_seconds)
    }

    pub fn channel(&self, key: &str) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.secret).expect("any key length");
        mac.update(b"yrby-channel:");
        mac.update(key.as_bytes());
        format!("yrby.{}", hex::encode(&mac.finalize().into_bytes()[..16]))
    }
}
```

### 3. The handler checks the grant and hands the message to the engine

Every request carries the grant, so the server keeps no session and any
process can serve any document. The engine is built per request, from the
store, a relay that knows which socket to leave out, and the signer.

```rust
// src/lib.rs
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

impl Yrby {
    fn engine(&self, socket: Option<String>) -> DocumentEngine {
        DocumentEngine::new(
            self.store.clone(),
            Arc::new(ReverbRelay { yrby: self.clone(), socket }),
            Arc::new(self.signer.clone()),
        )
    }
}
```

### 4. The engine stores, then relays, then acknowledges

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

### 5. The store appends a row, and compacts at the threshold

```rust
// src/store.rs
async fn append(&self, key: &str, update: &[u8]) -> Result<(), StoreError> {
    let id = Self::document_id_or_create(key).await?;
    let payload = update.to_vec();
    let now = laravel::now();
    db::query!(
        "INSERT INTO y_document_updates (document_id, payload, created_at) \
         VALUES ({id}, {payload}, {now})"
    )
    .insert()
    .await
    .map_err(error)?;

    let rows = db::query!("SELECT COUNT(*) FROM y_document_updates WHERE document_id = {id}")
        .scalar::<i64>()
        .await
        .map_err(error)?
        .unwrap_or(0);
    if rows >= self.compact_every {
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
// src/store.rs, inside db::transaction(async |tx| { ... })
// SELECT state ... FOR UPDATE on Postgres; SQLite's write lock does the same job.
let rows = db::query!(
    tx,
    "SELECT id, payload FROM y_document_updates WHERE document_id = {document_id} ORDER BY id"
)
.select_as::<(i64, Vec<u8>)>()
.await?;

// The merge is CPU work, so it runs on Tokio's blocking pool.
let Compaction { state, state_vector, delete } =
    tokio::task::spawn_blocking(move || compaction::compact(state.as_deref(), &rows))
        .await
        .map_err(plain)?
        .map_err(plain)?;

db::query!(
    tx,
    "UPDATE y_documents SET state = {state}, state_vector = {state_vector}, \
     updated_at = {now} WHERE id = {document_id}"
)
.update()
.await?;
db::query!(tx, "DELETE FROM y_document_updates WHERE id IN ({...delete})")
    .delete()
    .await?;
```

### 6. The relay broadcasts through Reverb, to everyone but the sender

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

### 7. A joining client is served from stored rows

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
    let state_vector = state_vector.to_vec();
    Ok(Some(
        tokio::task::spawn_blocking(move || {
            compaction::sync_diff(state.as_deref(), &tail, &state_vector)
        })
        .await??,
    ))
}
```

The engine sends the last of those parts as the SyncStep2 and the others as
updates before it, so a client that counts itself synced at SyncStep2 already
holds the whole document.

## Development

Rust 1.99 (pinned in `rust-toolchain.toml`). The crate needs a database
driver feature to build on its own:

```sh
cargo test --features sqlite
YRBY_TEST_POSTGRES_URL=postgres://user@localhost/db cargo test --features postgres

cd js && npm install && npm run build
npm run e2e                    # examples/demo with its own Reverb, on SQLite
E2E_DB=postgres npm run e2e    # on Postgres at PG_URL
LATENCY=1 npm run e2e          # also time keystrokes between two clients
```

## Not done yet

- Encryption at rest, and binding a document to a record.
- MySQL and MariaDB (the store uses `ON CONFLICT`).
- A document's channel name never expires, while grants do.
- Production Reverb: `reverb:start` is one process; Laravel's docs point
  production at managed Reverb on Laravel Cloud.

## License

MIT
