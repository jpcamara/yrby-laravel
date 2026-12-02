# yrby-laravel

Collaborative documents for [Laravel Rust](https://laravel.com/rust), built on
[yrby](https://github.com/jpcamara/yrby). Several people edit the same
[Yjs](https://yjs.dev) document, every change is stored in your app's database
before anyone else sees it, and Reverb carries it to the other editors.

Experimental. Laravel Rust is in beta, and this depends on `yrby-core` from a
branch of yrby ([jpcamara/yrby#166](https://github.com/jpcamara/yrby/pull/166))
until that crate is published.

## Using it

![Two people editing a post together](docs/editor.png)

The code below is from [`examples/demo`](examples/demo): a small app where
people sign in and everyone on a post's team edits its body together. CI runs
it end to end, from real browser pages, on SQLite and Postgres.

### 1. Add the crate

Your app needs Laravel's `reverb` feature for broadcasting, along with its
database driver. PostgreSQL, MySQL, MariaDB and SQLite all work.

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

# Reverb's own settings, the same ones any Laravel broadcasting needs.
BROADCAST_CONNECTION=reverb
REVERB_APP_ID=1                   # names your app to Reverb
REVERB_APP_KEY=my-app-key         # public: browsers connect with it
REVERB_APP_SECRET=my-app-secret   # private: your app signs its broadcasts with it
REVERB_HOST=localhost
REVERB_PORT=8080
```

Only `YRBY_SECRET` is yrby's. The three `REVERB_APP_*` values belong to
Reverb, which speaks the Pusher protocol and identifies each app by an id, a
public key and a secret. For local development any values work, as long as
the app and `reverb:start` read the same ones. `reverb:start` won't run
without all three.

### 3. Register the provider and the channel

```rust
// src/lib.rs
pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(laravel::db::migrations!("database/migrations"))
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_providers(|providers| {
            providers.add(YrbyServiceProvider);
        })
        .with_routing(|routing, _| {
            routing
                .web(routes::web)
                .channels(routes::channels)
                .health("/up");
        })
}
```

A document's changes go out on a private channel named after its key: the
body of post 42 is the document `post/42/body`, which broadcasts on
`yrby.post.42.body`. So you authorize
it like any other Laravel channel, with the record and the user. Laravel runs
the callback each time someone subscribes:

```rust
// src/routes.rs
pub fn channels(channel: &mut Channels) {
    channel.private("yrby.post.{post}.body", may_edit);
}

/// A post's body is the document `post/{id}/body`, and its changes go out
/// on this channel. Laravel runs this each time someone subscribes, so a
/// person who leaves the team can't listen in again.
async fn may_edit(post: Post, user: Authenticated<User>) -> laravel::Result<bool> {
    user.can(PostPolicy::edit, &post).await
}
```

The channel's name is no secret, so this callback is what keeps a document's
changes private. Laravel refuses any channel you haven't registered.

The provider also adds two routes, `POST /api/yrby/open` and
`POST /api/yrby/message`, and a migration for two tables. You don't call the
routes yourself; the browser package does.

### 4. Create the tables

```sh
laravel migrate        # or: cargo run -- migrate
```

This creates `y_documents` and `y_document_updates`.

### 5. Hand out grants to the people who may edit

A grant lets a page open one document for a limited time. Your app decides
who gets one, with whatever authorization it already has. In the demo, a
policy says everyone on a post's team may edit it:

```rust
// src/models.rs
pub struct PostPolicy;

#[policy]
impl PostPolicy {
    /// Everyone on a post's team may edit it.
    pub fn edit(user: &User, post: &Post) -> bool {
        user.team_id == post.team_id
    }
}
```

The grant route checks that policy. A guest gets a `401`, and someone on
another team a `403`:

```rust
// src/handlers/posts.rs, routed as GET /posts/{post}/grant
pub async fn grant(
    user: Authenticated<User>,
    post: Post,
    yrby: Inject<Yrby>,
) -> laravel::Result<Json<Value>> {
    user.authorize(PostPolicy::edit, &post).await?;
    let grant = yrby.grant_for(&post, "body", 3600).await?;
    Ok(Json(json!({ "grant": grant })))
}
```

`grant_for(&record, name, seconds)` names the document after the record: the
model's morph name, its id and the attribute, so `post/42/body`. It also
records that binding, which is how the app finds the document later (see
[Reading a record's document](#reading-a-records-document)). For a document
that belongs to no record, `yrby.grant(key, name, seconds)` takes any key.

### 6. Run the app and Reverb

```sh
laravel dev            # the app             (or: cargo run)
laravel reverb:start   # Reverb, in another terminal (or: cargo run -- reverb:start)
```

### 7. Open the document in the browser

The page needs Laravel's CSRF token in a meta tag. Echo reads it when it
authorizes the document's private channel:

```html
<!-- resources/views/layout.html -->
<meta name="csrf-token" content="{{ csrf_token() }}">
```

The script needs one call from this repo's `js/` package (not on npm yet):
`openDocument`, given the URL of your grant route. It fetches the grant, opens
the document over [Laravel Echo](https://laravel.com/docs/broadcasting#client-side-installation),
renews the grant when it expires, and tells everyone else who this person is.
The demo binds a [Tiptap](https://tiptap.dev) editor; any editor with a Yjs
binding works the same way.

```js
// resources/js/editor.js, trimmed
import Echo from "laravel-echo";
import Pusher from "pusher-js";
import { Editor } from "@tiptap/core";
import StarterKit from "@tiptap/starter-kit";
import Collaboration from "@tiptap/extension-collaboration";
import CollaborationCaret from "@tiptap/extension-collaboration-caret";
import { openDocument } from "yrby-laravel";

const echo = new Echo({
  broadcaster: "reverb",
  key: reverbKey,             // REVERB_APP_KEY, rendered into the page
  wsHost: reverbHost,
  wsPort: Number(reverbPort),
  forceTLS: false,
  enabledTransports: ["ws"],
  Pusher,
});

const user = { name: userName, color: "#2563eb" };
const { doc, provider } = await openDocument(`/posts/${postId}/grant`, { echo, user });

const editor = new Editor({
  element,
  extensions: [
    // The document keeps its own history, so Tiptap's undo is turned off.
    StarterKit.configure({ undoRedo: false }),
    Collaboration.configure({ document: doc }),
    CollaborationCaret.configure({ provider, user }),
  ],
});
```

`openDocument` gives back:

| Field | What it is |
|---|---|
| `doc` | The shared `Y.Doc`. Bind your editor to it, or use it directly: `doc.getText("content").insert(0, "hello")`. |
| `awareness` | Who else is here, and where their cursors are. |
| `provider` | What editor bindings that ask for a "provider" want. Also `provider.status` and `provider.onStatusChange`. |
| `synced` | A promise that resolves once the document has caught up with the server. |
| `close()` | Stops syncing, after sending anything still unsaved. |

If the app refuses the grant, it throws `GrantRefused` with the HTTP `status`
(401 for a guest, 403 for someone not allowed). With `echo` left out it uses
`window.Echo`. The package is a thin layer over
[yrby-client](https://www.npmjs.com/package/yrby-client), which needs to be
installed beside it; `createLaravelConsumer` is the piece underneath, for
using yrby-client's own API.

### Reading a record's document

Because `grant_for` binds the document to its record, the app can find it
from Rust. The demo's posts page marks the posts someone has written in:

```rust
// src/handlers/posts.rs
for post in &posts {
    // The body lives in a yrby document bound to the post.
    let written = yrby.state_for(post, "body").await?.is_some();
    rows.push(json!({ "id": post.id, "title": post.title, "written": written }));
}
```

| Call | Gives you |
|---|---|
| `yrby.state_for(&post, "body")` | The contents as one Yjs update, or `None`. Apply it to a `yrs::Doc` to read it. |
| `yrby.document_for(&post, "body")` | The document's row: its id, key, and the record it's bound to. |
| `yrby.forget(&post, "body")` | Deletes the document and every change stored for it. Call it when the record is deleted. |
| `Yrby::key_for(&post, "body")` | The key, `post/42/body`. |

The record's key has to be an integer for now.

#### A polymorphic relationship to a record's documents

The binding is stored in `y_documents` as `record_type`, `record_id` and
`name`: the columns Laravel's polymorphic relationships use, with the
model's own morph name in `record_type`. So your app can relate records to
their documents the usual way. Laravel needs the list of parent models to do
that, and only your app knows it, so you declare a small model over yrby's
table:

```rust
// src/models.rs
#[model]
pub struct Post {
    pub id: i64,
    pub team_id: i64,
    pub title: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    /// The yrby documents that hold this post's attributes.
    #[morph_many(Document::record)]
    pub documents: MorphMany<Document>,
}

/// Every model in this app that has yrby documents.
#[morph]
pub enum Documented {
    Post(Post),
}

/// A row of yrby's `y_documents` table, as a model of this app's own.
#[model(table = "y_documents")]
pub struct Document {
    pub id: i64,
    pub key: String,
    pub record_type: Option<MorphType<Documented>>,
    pub record_id: Option<i64>,
    pub name: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    #[morph_to]
    pub record: MorphTo<Option<Documented>>,
}
```

```rust
// src/handlers/posts.rs
let documents = post.documents().order_by(Document::id.asc()).get().await?;
```

The model leaves out the document's contents on purpose, so loading a
relationship never drags a snapshot along. Read contents with `state_for`.

### Settings

| Setting | Where | Default | What it does |
|---|---|---|---|
| `YRBY_SECRET` | `.env` | none, required | Signs grants and derives channel names. Without it the app boots with a warning and yrby's routes fail. |
| `YRBY_COMPACT_EVERY` | `.env` | `64` | How many changes a document collects before they're merged into its snapshot. |
| `YRBY_ENCRYPT` | `.env` | `false` | Encrypt documents at rest. See below. |
| `endpoint` | `openDocument` | `/api/yrby` | Where the two routes live, if your API has a different prefix or host. |
| `headers` | `openDocument` | none | Extra headers on the grant request and those routes. |
| `name` | `openDocument` | from the grant | The document's attribute, if you need to override what the grant names. |

### Encryption at rest

Set `YRBY_ENCRYPT=true` and yrby encrypts every update and snapshot it
writes, with Laravel's own encrypter. That means your `APP_KEY` and
`APP_CIPHER`, and after a key rotation, the old keys in `APP_PREVIOUS_KEYS`
still read what they wrote.

- **Turning it on or off is safe.** An encrypted value is marked as such, so
  existing documents stay readable either way. A document's next compaction
  rewrites its snapshot under the current setting and key.
- **A value is tied to its document.** A row copied onto another document
  fails to decrypt.
- **The state vector stays plain.** It holds client ids and counters, no
  content, and it's what lets a join start without decrypting anything.
- **It costs space.** Laravel's encrypter works on strings, so an encrypted
  value is about 2.4 times the size of the plain one (measured on a 48 KB
  update).
- **Presence isn't stored at all,** and changes still cross Reverb as they
  did before. This protects the database, not the wire; use TLS for that.

### Try the demo

```sh
cd js && npm install && npm run build && cd ..
cd examples/demo
npm install && npm run build        # bundles the editor page's JavaScript
cargo run -- key:generate           # creates .env from .env.example
cargo run -- migrate
cargo run -- db:seed                # Ada and Grace on one team, Mallory on another
cargo run                           # http://localhost:8000
cargo run -- reverb:start           # in another terminal
```

Sign in as `ada@example.com` in one browser and `grace@example.com` in
another (the password is `password`), and open "Team notes" in both.
`mallory@example.com` is on another team and gets a 403 for that post.

### What the tests cover

- **In real browser pages** (`npm run e2e:browser`, Chromium through
  Playwright):
  - a guest is sent to the login page, and lands on the post after signing in;
  - two people see each other's typing, carets and names;
  - a reload brings the document back from the database;
  - someone on another team is refused the page and the grant;
  - signing out works.
- **From Node clients** (`npm run e2e`): catching up after a disconnect, large
  pastes, compaction, a forged grant being refused, and who may join a post's
  channel: not a guest, not another team's member, and not someone who has
  just left the team. It also checks that a document is bound to its post,
  and that the app's polymorphic relationship finds it.
- **Both** run in CI on SQLite and Postgres, using the built binary's
  `migrate`, `db:seed` and `reverb:start` commands (not the `laravel` CLI).
  The Node test also runs on MySQL and MariaDB.
- **Only Chromium** has been tried, and only on `localhost` over plain HTTP.

## How it works

Reverb speaks the Pusher protocol, where the server never sees what a client
sends over its socket. So a client sends its changes over HTTP, and the app
relays them through Reverb:

- `POST /api/yrby/open` checks a grant and answers the document's private
  channel and the server's side of the sync handshake.
- `POST /api/yrby/message` stores a change, broadcasts it to everyone except
  the tab that sent it, and answers with an acknowledgment.

Documents live in two tables, `y_documents` and `y_document_updates`, laid
out like the ones in yrby's Rails engine.

[docs/internals.md](docs/internals.md) walks through the Rust code: the
provider, the engine's store-relay-ack order, compaction, and the Reverb
relay.

## Development

Rust 1.99 (pinned in `rust-toolchain.toml`). The crate needs a database
driver feature to build on its own:

```sh
cargo test --features sqlite
YRBY_TEST_DATABASE_URL=postgres://user@localhost/db cargo test --features postgres
YRBY_TEST_DATABASE_URL=mysql://root@localhost/db cargo test --features mysql    # or mariadb://

cd js && npm install && npm run build
npm run e2e                    # Node clients against examples/demo, on SQLite
npm run e2e:browser            # real browser pages (npx playwright install chromium)
E2E_DB=postgres npm run e2e    # either one on Postgres at PG_URL
E2E_DB=mysql npm run e2e       # or on MySQL at MYSQL_URL (E2E_DB=mariadb for MariaDB)
ENCRYPT=1 npm run e2e          # with documents encrypted at rest
LATENCY=1 npm run e2e          # also time keystrokes between two clients
```

## Not done yet

- Cutting someone off at once. Access is checked when a grant is issued and
  when someone joins the channel. A person who loses access keeps receiving
  changes until their socket reconnects, and can keep sending them until
  their grant expires, so keep grants short if that matters.
- Someone who joins late doesn't see who is already there for up to 15
  seconds, because the published yrby-client doesn't answer a new peer's
  presence yet ([jpcamara/yrby#147](https://github.com/jpcamara/yrby/pull/147)).
  `openDocument` does it by hand until then.
- Production Reverb: `reverb:start` is one process; Laravel's docs point
  production at managed Reverb on Laravel Cloud.

## License

MIT
