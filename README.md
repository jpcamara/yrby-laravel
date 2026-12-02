# laravel-yrby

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
laravel-yrby = { git = "https://github.com/jpcamara/laravel-yrby" }
```

Register the provider in `src/app.rs`, authorize the channel in
`src/routes/channels.rs`, set `YRBY_SECRET`, and run `laravel migrate`:

```rust
providers.add(laravel_yrby::YrbyServiceProvider);
```

```rust
channel.private("yrby.{token}", laravel_yrby::authorize_channel);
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
import { createLaravelConsumer } from "laravel-yrby";

const consumer = createLaravelConsumer({ echo });
const provider = new ActionCableProvider(doc, consumer, "yrby", { grant, name: "body" });
```

Pass `headers` for a CSRF token if your routes need one.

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
