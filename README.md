# yrby-laravel

Collaborative documents for [Laravel Rust](https://laravel.com/rust), built on
[yrby](https://github.com/jpcamara/yrby). Several people edit the same
[Yjs](https://yjs.dev) document, every change is stored in your app's database
before anyone else sees it, and Reverb carries it to the other editors.

Experimental. Laravel Rust is in beta, and this depends on `yrby-core` from a
branch of yrby ([jpcamara/yrby#115](https://github.com/jpcamara/yrby/pull/115))
until that crate is published.

## Using it

The server code below is taken from [`examples/demo`](examples/demo), which CI
runs end to end on SQLite and Postgres.

### 1. Add the crate

Your app needs Laravel's `reverb` feature for broadcasting, along with its
database driver.

```toml
# Cargo.toml
[dependencies]
laravel-rust = { version = "0.1", features = ["database-postgres", "reverb"] }
yrby-laravel = { git = "https://github.com/jpcamara/yrby-laravel" }
```

### 2. Set the secret, and point broadcasting at Reverb

```sh
# .env
YRBY_SECRET=           # any long random string; signs grants and names channels
BROADCAST_CONNECTION=reverb
REVERB_APP_ID=1
REVERB_APP_KEY=my-app-key
REVERB_APP_SECRET=my-app-secret
REVERB_HOST=localhost
REVERB_PORT=8080
```

The app refuses to boot without `YRBY_SECRET`.

### 3. Register the provider and the channel

```rust
// src/app.rs
use laravel::broadcast::Channels;
use laravel::foundation::ApplicationBuilder;
use laravel::prelude::*;
use serde_json::json;
use yrby_laravel::{Yrby, YrbyServiceProvider};

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_providers(|providers| {
            providers.add(YrbyServiceProvider);
        })
        .with_routing(|routing, _| {
            routing.web(web).api(api).channels(channels).health("/up");
        })
}

fn channels(channel: &mut Channels) {
    channel.private("yrby.{token}", yrby_laravel::authorize_channel);
}

fn web(route: &mut Router) {
    // Your pages. A page visit starts the session and sets the XSRF-TOKEN
    // cookie that Echo's channel authorization needs.
    route.get("/", async || "yrby on Laravel Rust");
}
```

The provider adds two routes, `POST /api/yrby/open` and
`POST /api/yrby/message`, and a migration for two tables. You don't call the
routes yourself; the browser package does.

### 4. Create the tables

```sh
laravel migrate        # or: cargo run -- migrate
```

This creates `y_documents` and `y_document_updates`.

### 5. Hand out grants

A grant lets a page open one document for a limited time. Your app decides
who gets one, so this is where your own authorization goes. The first
argument is the document's key: any string that names it, such as
`posts/42/body`.

```rust
// src/app.rs
fn api(route: &mut Router) {
    route.get("/demo/grant/{id}", grant);
}

/// `GET /api/demo/grant/{id}`: a grant for post `id`'s body, good for an hour.
/// A real app checks that the user may edit the post first.
pub async fn grant(Params(id): Params<i64>, yrby: Inject<Yrby>) -> Json<serde_json::Value> {
    Json(json!({ "grant": yrby.grant(&format!("posts/{id}/body"), "body", 3600) }))
}
```

### 6. Run the app and Reverb

```sh
laravel dev            # the app             (or: cargo run)
laravel reverb:start   # Reverb, in another terminal (or: cargo run -- reverb:start)
```

### 7. Open the document in the browser

The browser side is [yrby-client](https://www.npmjs.com/package/yrby-client)
with the consumer from this repo's `js/` folder (not on npm yet), over
[Laravel Echo](https://laravel.com/docs/broadcasting#client-side-installation).

```js
import Echo from "laravel-echo";
import Pusher from "pusher-js";
import { DocumentSessionStore } from "yrby-client";
import { createLaravelConsumer } from "yrby-laravel";

const echo = new Echo({
  broadcaster: "reverb",
  key: "my-app-key",          // REVERB_APP_KEY
  wsHost: "localhost",
  wsPort: 8080,
  forceTLS: false,
  enabledTransports: ["ws"],
  Pusher,
});

// One store per page. It opens each document once, however many editors use it.
const store = DocumentSessionStore.for(createLaravelConsumer({ echo }));

// Ask your app for a grant, then open the document.
const { grant } = await (await fetch("/api/demo/grant/42")).json();
const { session } = store.acquire({ channel: "yrby", grant, name: "body" });
await session.whenSynced;

// session.doc is a Y.Doc: bind your editor to it, or use it directly.
const text = session.doc.getText("content");
text.insert(0, "hello");   // stored by the app, then sent to everyone else

// Presence (cursors, names) goes from browser to browser and isn't stored.
session.provider.awareness.setLocalState({ user: { name: "Ada" } });
```

Any editor with a Yjs binding works from here: hand it `session.doc` and
`session.provider.awareness`.

### Settings

| Setting | Where | Default | What it does |
|---|---|---|---|
| `YRBY_SECRET` | `.env` | none, required | Signs grants and derives channel names. |
| `YRBY_COMPACT_EVERY` | `.env` | `64` | How many changes a document collects before they're merged into its snapshot. |
| `endpoint` | `createLaravelConsumer` | `/api/yrby` | Where the two routes live, if your API has a different prefix or host. |
| `headers` | `createLaravelConsumer` | none | Extra headers on those requests, such as a CSRF token. |

### What has and hasn't been tried

- **Tested in CI:** steps 1 to 6, using the built binary's `migrate` and
  `reverb:start` commands (not the `laravel` CLI), and the step 7 code running
  in Node with one Echo connection per client: typing both ways, presence,
  catching up after a disconnect, large pastes, compaction, and a forged grant
  being refused.
- **Not tested yet:** a real browser page. In Node, the test passes the session
  cookie and CSRF token to Echo's channel authorization by hand. A browser
  sends cookies itself, but Echo's `POST /broadcasting/auth` still needs the
  CSRF token your app issues.
- **Not shown:** a grant route with real authorization. The demo hands a grant
  to anyone.

## How it works

Reverb speaks the Pusher protocol, where the server never sees what a client
sends over its socket. So a client sends its changes over HTTP, and the app
relays them through Reverb:

- `POST /api/yrby/open` checks a grant and answers the document's private
  channel and the server's side of the sync handshake.
- `POST /api/yrby/message` stores a change, broadcasts it to everyone except
  the tab that sent it, and answers with an acknowledgment.

Documents live in two tables, `y_documents` and `y_document_updates`, with
the same schema as yrby's Rails engine.

[docs/internals.md](docs/internals.md) walks through the Rust code: the
provider, the engine's store-relay-ack order, compaction, and the Reverb
relay.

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
