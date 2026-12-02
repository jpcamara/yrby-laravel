# yrby-laravel

Collaborative documents for [Laravel Rust](https://laravel.com/rust), built on
[yrby](https://github.com/jpcamara/yrby). Several people edit the same
[Yjs](https://yjs.dev) document, every change is stored in your app's database
before anyone else sees it, and Reverb carries it to the other editors.

A document is a route in your app. You guard it the way you guard any route,
with the session and a policy, and every change goes through that check.
There are no tokens to issue or expire.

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

### 2. Point broadcasting at Reverb

```sh
# .env
# Reverb's own settings, the same ones any Laravel broadcasting needs.
BROADCAST_CONNECTION=reverb
REVERB_APP_ID=1                   # names your app to Reverb
REVERB_APP_KEY=my-app-key         # public: browsers connect with it
REVERB_APP_SECRET=my-app-secret   # private: your app signs its broadcasts with it
REVERB_HOST=localhost
REVERB_PORT=8080
```

None of these are yrby's; it needs no settings of its own. The three
`REVERB_APP_*` values belong to Reverb, which speaks the Pusher protocol and
identifies each app by an id, a public key and a secret. For local
development any values work, as long as the app and `reverb:start` read the
same ones. `reverb:start` won't run without all three.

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
/// person who leaves the team can't listen in again. It is the same policy
/// the body's route checks.
async fn may_edit(post: Post, user: Authenticated<User>) -> laravel::Result<bool> {
    user.can(PostPolicy::edit, &post).await
}
```

The channel's name is no secret, so this callback is what keeps a document's
changes private. Laravel refuses any channel you haven't registered.

The provider adds the `Yrby` service and a migration for two tables. It adds
no routes: a document's route is yours, in step 5.

### 4. Create the tables

```sh
laravel migrate        # or: cargo run -- migrate
```

This creates `y_documents` and `y_document_updates`.

### 5. Give the document a route, and guard it

The browser sends every change to a route in your app. You decide who may
use it, with whatever authorization you already have, and hand the request
to yrby. In the demo, a policy says everyone on a post's team may edit it:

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

The route for a post's body checks that policy, then calls `sync_for`:

```rust
// src/handlers/posts.rs
pub async fn body(
    user: Authenticated<User>,
    post: Post,
    yrby: Inject<Yrby>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    user.authorize(PostPolicy::edit, &post).await?;
    yrby.sync_for(&post, "body", &request).await
}
```

```rust
// src/routes.rs
route.post("/posts/{post}/body", posts::body);
```

- **Every request is checked.** Opening the document and each change after
  it all come through this route, so they all meet the session, Laravel's
  CSRF protection and your policy. A guest gets a `401`, and someone who may
  not edit the post a `403`.
- **Losing access takes effect on the next change.** Someone taken off the
  team while their page is open has their next keystroke refused; it is not
  stored and nobody else receives it.
- **`sync_for` checks nothing itself.** Whoever reaches it may read and
  change the document, so never call it before authorizing.
- **It costs about a millisecond per change.** That is what the session,
  user and post lookups added when measured in a browser, with sessions kept
  in the database, on both Postgres and SQLite.

`sync_for(&record, name, &request)` names the document after the record: the
model's morph name, its id and the attribute, so `post/42/body`. It also
records that binding, which is how the app finds the document later (see
[A record's documents](#a-records-documents)). For a document that belongs to
no record, `yrby.sync(key, &request)` takes any key.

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
`openDocument`, given the URL of the document's route. It opens the document
over [Laravel Echo](https://laravel.com/docs/broadcasting#client-side-installation),
sends each change to the route, and tells everyone else who this person is.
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
const { doc, provider } = openDocument(`/posts/${postId}/body`, {
  echo,
  user,
  // The app said no: stop the person typing into a document that won't save.
  onRefused(status) {
    editor.setEditable(false);
  },
});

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

- **The requests are ordinary same-origin requests,** so the browser sends
  the session cookie. `openDocument` adds Laravel's CSRF token itself, from
  the `XSRF-TOKEN` cookie or, failing that, the meta tag.
- **`onRefused(status)` is called when the app refuses a request:** `401`
  for someone signed out, `403` for someone no longer allowed, `419` when
  the page's session has expired. The document stops syncing, and anything
  typed after that stays in the page only.
- **With `echo` left out** it uses `window.Echo`.

The package is a thin layer over
[yrby-client](https://www.npmjs.com/package/yrby-client), which needs to be
installed beside it; `createLaravelConsumer` is the piece underneath, for
using yrby-client's own API.

### A record's documents

`sync_for` stores which record a document belongs to in `y_documents`, as
`record_type`, `record_id` and `name`: the columns Laravel's polymorphic
relationships use, with the model's own morph name in `record_type`. So you
relate records to their documents the way you relate anything else. Laravel
needs the list of parent models to do that, and only your app knows it, so
you declare a small model over yrby's table:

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

- **`name` is the attribute,** so a post with a `body` and a `summary` has
  two documents.
- **The model leaves the contents out on purpose,** so loading the
  relationship never drags a snapshot along. To read a document's contents,
  call `yrby.state_for(&post, "body")`, which gives one Yjs update to apply
  to a `yrs::Doc`.
- **When a record is deleted,** call `yrby.forget(&post, "body")` to delete
  its document and the changes stored for it.
- **The record's key has to be an integer** for now.

### Settings

| Setting | Where | Default | What it does |
|---|---|---|---|
| `YRBY_COMPACT_EVERY` | `.env` | `64` | How many changes a document collects before they're merged into its snapshot. |
| `YRBY_ENCRYPT` | `.env` | `false` | Encrypt documents at rest. See below. |
| `onRefused` | `openDocument` | none | Called with the HTTP status when the app refuses a request for the document. |
| `headers` | `openDocument` | none | Extra headers on the requests to the document's route. |
| `fetch` | `openDocument` | the browser's | A `fetch` of your own, for a route on another origin or a client that isn't a browser. |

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

To see the check on every change, move Grace to the other team while her
page is open (`UPDATE users SET team_id = 2 WHERE email = 'grace@example.com'`).
Her next keystroke is refused and her page says so.

### What the tests cover

- **In real browser pages** (`npm run e2e:browser`, Chromium through
  Playwright):
  - a guest is sent to the login page, and lands on the post after signing in;
  - two people see each other's typing, carets and names;
  - a reload brings the document back from the database;
  - someone taken off the team mid-session has their next keystroke refused,
    their page says so, and nobody else receives it;
  - someone on another team is refused the page and the document;
  - signing out works.
- **From Node clients** (`npm run e2e`): catching up after a disconnect, large
  pastes, compaction, and who may open a post's document or join its channel:
  not a guest, not another team's member, not a request without Laravel's
  CSRF token, and not someone who has just left the team. It also checks
  that a document is bound to its post, and that the app's polymorphic
  relationship finds it.
- **Both** run in CI on SQLite and Postgres, using the built binary's
  `migrate`, `db:seed` and `reverb:start` commands (not the `laravel` CLI).
  The Node test also runs on MySQL and MariaDB.
- **Sessions are kept in the database** in these runs, as in the demo's
  `.env.example`.
- **Only Chromium** has been tried, and only on `localhost` over plain HTTP.

## How it works

Reverb speaks the Pusher protocol, where the server never sees what a client
sends over its socket. So a client sends its changes over HTTP, and the app
relays them through Reverb. Both kinds of request go to the document's route
in your app, after your authorization:

- `{"op": "open"}` answers the document's private channel and the server's
  side of the sync handshake.
- `{"op": "message", "data": ...}` stores a change, broadcasts it to everyone
  except the tab that sent it, and answers with an acknowledgment.

This is how Laravel apps usually authorize: on each request, not with a
token handed out in advance. Livewire does the same, re-running a page's
`auth` and `can:` middleware on every later request so that someone who
loses permission is stopped. yrby's Rails engine uses signed grants because
its changes travel over a long-lived socket, where there is no fresh request
to check. Here every change already is one.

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

- Cutting off someone's reading at once. Their writing stops on the next
  change, but a person who loses access keeps receiving other people's
  changes until their socket reconnects or they try to write, because Reverb
  checks the channel only when someone subscribes.
- Recovering a page the app has refused. After a `401` or `419` the person
  has to sign in and reload, and what they typed after the refusal is lost.
- Clients without a session cookie, such as a mobile app. The route can use
  any authentication Laravel has, but only session sign-in has been tried.
- Someone who joins late doesn't see who is already there for up to 15
  seconds, because the published yrby-client doesn't answer a new peer's
  presence yet ([jpcamara/yrby#147](https://github.com/jpcamara/yrby/pull/147)).
  `openDocument` does it by hand until then.
- Production Reverb: `reverb:start` is one process; Laravel's docs point
  production at managed Reverb on Laravel Cloud.

## License

MIT
