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
Laravel Rust's routes, database and broadcasting.

### What comes from yrby-core

- **`DocumentEngine`** is the sync loop. `open(identity, grant, name)` checks
  a grant and returns the document's key and the server's SyncStep1.
  `receive(key, data)` handles one message from a client:
  - a SyncStep1 is answered with what that client is missing;
  - a document change is stored, then relayed, then acknowledged;
  - presence (awareness) is relayed and never stored.

  The engine keeps nothing in memory between calls.
- **Three traits** are what the engine is built from: `DocumentStore` (where
  documents live), `Relay` (how a change reaches the other editors) and
  `DocumentAuthorizer` (which document a grant opens).
- **`GrantSigner`** is the authorizer. A grant is an HS256 JWT that names one
  document and one attribute and expires.
- **`compaction`** is a set of plain functions over bytes: merge a snapshot
  with its tail, fold a tail into a snapshot, and answer the sync handshake
  from stored rows.

### What this crate adds

| Piece | Where | What it does |
|---|---|---|
| `YrbyServiceProvider` | `src/lib.rs` | Reads `YRBY_SECRET` and `YRBY_COMPACT_EVERY`, registers the `Yrby` service, the two routes and the migration, and refuses to boot without a secret. |
| `Yrby` | `src/lib.rs` | Signs grants, derives a document's channel name (an HMAC of its key, so the name can't be guessed), and builds an engine for each request. |
| `open`, `message` | `src/lib.rs` | The route handlers. Each parses the JSON body and calls the engine. |
| `ReverbRelay` | `src/lib.rs` | Implements `Relay` with `laravel::broadcast`. It publishes to the document's private channel and leaves out the socket named in `X-Socket-ID`. |
| `DatabaseStore` | `src/store.rs` | Implements `DocumentStore` with `laravel::db`. |

### One keystroke, start to finish

1. The browser POSTs `{grant, name, data: {update, id}}` to
   `/api/yrby/message`, with Echo's socket id in `X-Socket-ID`.
2. `message` verifies the grant. Every request carries it, so there is no
   session on the server and any process can serve any document.
3. The engine classifies the frame. For a document change it calls
   `DatabaseStore::append`, which inserts one row into `y_document_updates`.
4. Only once that row is stored, the engine calls `ReverbRelay::relay`, which
   broadcasts the change to everyone else on the channel.
5. Only once that succeeds, the handler answers `[{"ack": id}]`.

If storing or relaying fails, there is no ack and the client sends the change
again. Nobody sees a change that isn't stored.

### Storage and compaction

- **Appending:** each change is one row. When a document reaches
  `YRBY_COMPACT_EVERY` rows, the append also compacts.
- **Compacting:** in one transaction, under a lock on the document's row
  (`FOR UPDATE` on Postgres; SQLite's write lock does the same job), the store
  merges the snapshot with every row it read, writes the new snapshot and its
  state vector, and deletes exactly those rows. A row that arrives during the
  compaction wasn't read, so it stays for next time.
- **Merging works on bytes.** It never asks which updates "applied", so an
  update that arrived before the one it depends on is kept and heals when the
  missing one arrives.
- **Joining:** a new client's handshake is answered from the stored rows and
  the snapshot's stored state vector, without building the document in memory.
- **Blocking work:** merges run on Tokio's blocking pool, off the async
  workers.

### Reverb's size limit

Reverb refuses a publish over 10 KB by default. `ReverbRelay` sends a larger
change as several `update-part` events, in order, and the browser consumer
puts them back together before handing the change to Yjs.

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
