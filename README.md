# yrby-laravel

Collaborative documents for [Laravel Rust](https://laravel.com/rust), built on
[yrby](https://github.com/jpcamara/yrby). Several people edit the same
[Yjs](https://yjs.dev) document, every change is stored in your app's database
before anyone else sees it, and Reverb carries it to the other editors.

> [!WARNING]
> yrby-laravel is currently in beta. Releases before 1.0 may include breaking changes to APIs and configuration.

A document is a route in your app, guarded the way you guard any route: with
the session and a policy. Every change goes through that check, and there
are no tokens to issue or expire. Once the package is installed, a model is
two lines on the server, whatever documents it has, and each document is
one line in the page. There is no channel to register and no Echo to set up:

```rust
impl Collaborative for Post {}        // the model
route.documents(PostPolicy::edit);    // who may edit a post's documents
```

```rust
inertia::render("Post", props! { body => post.document("body") })   // the page's handler
```

```js
const { document } = useDocument(body);   // the page, in React or Vue
```

A template page has a tag instead: `{{ yrby_document(body) }}`. Nobody
writes a URL.

Laravel Rust is in beta too, and this depends on `yrby-core` from a branch of
yrby ([jpcamara/yrby#166](https://github.com/jpcamara/yrby/pull/166)) until
that crate is published.

## Using it

![Two people editing a post together](docs/editor.png)

The code below is from [`examples/demo`](examples/demo): a small app where
people sign in and everyone on a post's team edits its body together. CI runs
it end to end, from real browser pages, on SQLite and Postgres.

### 1. Add the crate

Add `yrby-laravel`, and add `reverb` to the features `laravel-rust` already
has in your `Cargo.toml`. PostgreSQL, MySQL, MariaDB and SQLite all work.

```toml
# Cargo.toml
[dependencies]
laravel-rust = { version = "0.1", features = ["database-postgres", "reverb"] }
yrby-laravel = { git = "https://github.com/jpcamara/yrby-laravel" }
```

### 2. Turn on Reverb

A new app's `.env` already has these lines, with `BROADCAST_CONNECTION=log`
and the three `REVERB_APP_*` values empty. Fill them in:

```sh
# .env
# Reverb's own settings, the same ones any Laravel broadcasting needs.
BROADCAST_CONNECTION=reverb
REVERB_APP_ID=1                   # names your app to Reverb
REVERB_APP_KEY=my-app-key         # public: browsers connect with it
REVERB_APP_SECRET=my-app-secret   # private: your app signs with it
REVERB_HOST=localhost
REVERB_PORT=8080
```

None of these are yrby's; it needs no settings of its own. The three
`REVERB_APP_*` values belong to Reverb, which speaks the Pusher protocol and
identifies each app by an id, a public key and a secret. For local
development any values work, as long as the app and `reverb:start` read the
same ones. `reverb:start` won't run without all three.

Until you do this, a document still opens and saves for one person, and the
browser's console says that its changes aren't reaching anyone else.

### 3. Register the provider

```rust
// src/app.rs in a new app (the demo keeps this in src/lib.rs)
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

The provider adds the `Yrby` service and a migration for two tables. That
is all the app-wide setup there is.

### 4. Create the tables

```sh
laravel migrate        # or: cargo run -- migrate
```

This creates `y_documents` and `y_document_updates`.

### 5. Declare the model and who may edit it

Say which model has documents, and who may edit them. In the demo, a policy
says everyone on a post's team may edit it:

```rust
// src/models.rs
impl Collaborative for Post {}

pub struct PostPolicy;

#[policy]
impl PostPolicy {
    /// Everyone on a post's team may edit it.
    pub fn edit(user: &User, post: &Post) -> bool {
        user.team_id == post.team_id
    }
}
```

Then give posts their route, naming that policy method. This one line
covers every document a post has:

```rust
// src/routes/web.rs in a new app
use yrby_laravel::DocumentRoutes;

pub fn routes(route: &mut Router) {
    route.documents(PostPolicy::edit);
}
```

`route.documents` registers `POST /yrby/post/{post}/{document_name}`, so the
body of post 42 is at `/yrby/post/42/body`. The browser opens the document
there, sends every change there, and asks there to listen for other
people's changes. The model and the user type come from the policy method,
so the line names neither.

- **A new attribute needs no server change.** Put a tag for
  `/yrby/post/42/summary` in a page and the post has a summary.
- **A new model needs these two lines** and nothing else: its
  `impl Collaborative` and its `route.documents`.
- **You don't write that URL.** Pass `post.document("body")` to the page
  and it arrives as the URL (step 7).

- **Every request is checked.** Opening the document and each change after
  it all come through the route, so they all meet the session, Laravel's
  CSRF protection and your policy. A guest gets a `401`, someone who may not
  edit the post a `403`, and a post that doesn't exist a `404`.
- **Losing access takes effect on the next change.** Someone taken off the
  team while their page is open has their next keystroke refused; it is not
  stored and nobody else receives it.
- **Listening is checked by the same route.** A document's changes go out
  on a private Reverb channel, and a browser may join it only with a
  signature from this route. So you register no channel, and the policy
  that decides who may write also decides who may read.
- **It costs about a millisecond per change.** That is what the session,
  user and post lookups added when measured in a browser, with sessions kept
  in the database, on both Postgres and SQLite.
- **Which names it serves is up to the model.** One that lists its
  documents (`DOCUMENTS`, below) serves only those, and any other name is a
  `404`. One that lists none serves any name made of letters, digits, `_`
  and `-`, so whoever may edit a post may start a document on it.
- **`route.documents` returns the route,** so you can add middleware or a
  name to it as you would to any other.

The document is named after the record: the model's morph name, its id and
the attribute, so `post/42/body`. That is also recorded in the database,
which is how the app finds the document later (see
[A record's documents](#a-records-documents)).

#### A document with a rule or a URL of its own

`route.document` is the same thing for one document, at a URL you choose:

```rust
route.documents(PostPolicy::edit);
route.document("/posts/{post}/review-notes", "review_notes", PostPolicy::review);
```

A document with a route of its own is served only there. The model's shared
route answers `404` for it, so the stricter rule can't be walked around.

#### When one policy method isn't enough

Both are short for a handler you can write yourself, for a route that needs
more than one check or a user from another guard:

```rust
// src/handlers/posts.rs
use yrby_laravel::Collaborative;

pub async fn body(
    user: Authenticated<User>,
    post: Post,
    request: Request,
) -> laravel::Result<Json<Value>> {
    user.authorize(PostPolicy::edit, &post).await?;
    post.document("body").sync(&request).await
}

// src/routes/web.rs
route.post("/posts/{post}/body", posts::body);
```

`sync` checks nothing itself. Whoever reaches it may read and change the
document, so never call it before authorizing. The shared route doesn't
know about a handler of your own: if the model also has `route.documents`,
list its documents and leave this one out of the list.

#### A document that belongs to no record

`yrby_laravel::document(key)` is a document under a key of your choosing,
such as one shared pad or a document per room. It does everything a
record's document does:

```rust
route.post("/pad", |request: Request| async move {
    yrby_laravel::document("pad").sync(&request).await
});
```

### 6. Run the app and Reverb

```sh
laravel dev            # the app             (or: cargo run)
laravel reverb:start   # Reverb, in another terminal (or: cargo run -- reverb:start)
```

### 7. Open the document in the browser

The browser package isn't on npm yet, so build a tarball from this repo and
install that, with [yrby-client](https://www.npmjs.com/package/yrby-client)
beside it:

```sh
git clone https://github.com/jpcamara/yrby-laravel
(cd yrby-laravel/js && npm install && npm run build && npm pack)

# in your app
npm install ../yrby-laravel/js/yrby-laravel-0.0.1.tgz yrby-client
```

Install the tarball, not the folder. A linked folder brings a second copy of
Yjs into the bundle, and the editors stop syncing ("Yjs was already
imported").

That brings `laravel-echo` and `pusher-js` with it. You don't set either
up: the document's route tells the page where your Reverb server is, and the
package connects to it.

#### In a React page

`laravel new` gives you Inertia and React, so this is the page most apps
have. Pass the document as a prop, and it arrives as its URL, which is what
`useDocument` takes:

```rust
// the page's handler
inertia::render("Post", props! { body => post.document("body"), user_name => &user.name })
```

`useDocument` is a hook like Echo's `useEcho`. It opens the document when a
component mounts and closes it when the component leaves, sends each change
to the route, and tells everyone else who this person is. It gives back a
Yjs document, so any editor with a Yjs binding works. This page binds a
[Tiptap](https://tiptap.dev) editor:

```tsx
// resources/js/pages/Post.tsx
import Collaboration from '@tiptap/extension-collaboration';
import CollaborationCaret from '@tiptap/extension-collaboration-caret';
import { EditorContent, useEditor } from '@tiptap/react';
import StarterKit from '@tiptap/starter-kit';
import type { OpenDocument } from 'yrby-laravel';
import { useDocument } from 'yrby-laravel/react';

type User = { name: string; color: string };

export default function Post({ body, userName }: { body: string; userName: string }) {
    const user = { name: userName, color: '#2563eb' };
    const { document, refused } = useDocument(body, { user });

    // `document` is null until it has caught up with the server.
    return document && <Editor document={document} user={user} editable={!refused} />;
}

function Editor({ document, user, editable }: { document: OpenDocument; user: User; editable: boolean }) {
    const editor = useEditor(
        {
            editable,
            extensions: [
                // The document keeps its own history, so Tiptap's undo is turned off.
                StarterKit.configure({ undoRedo: false }),
                Collaboration.configure({ document: document.doc }),
                CollaborationCaret.configure({ provider: document.provider, user }),
            ],
        },
        [document],
    );
    return <EditorContent editor={editor} />;
}
```

- **`document`** is what `openDocument` gives back (see the table below),
  once the document has caught up with the server. Waiting keeps an editor
  from adding its own empty first paragraph on top of the stored one.
- **`refused`** is the HTTP status if the app refused the document: `401`
  for someone signed out, `403` for someone not allowed, `419` when the
  session expired. Otherwise it is `null`.
- **`user`** is who this person is, for everyone else's carets.

This was tried in an app made from Laravel's skeleton
([laravel/rust](https://github.com/laravel/rust)): with steps 1 to 6 and
this one file, two people edited a post together in real browsers, saw
each other's carets, kept syncing after the component was remounted, and
got the text back from the database after a reload.

#### In a Vue page

The handler is the same, and so is the hook, from `yrby-laravel/vue`:

```vue
<!-- resources/js/pages/Post.vue -->
<script setup lang="ts">
import { useDocument } from 'yrby-laravel/vue';
import Editor from '../components/Editor.vue';

const props = defineProps<{ body: string; userName: string }>();

const user = { name: props.userName, color: '#2563eb' };
const { document, refused } = useDocument(() => props.body, { user });
</script>

<template>
    <!-- `document` is null until it has caught up with the server. -->
    <Editor v-if="document" :document="document" :user="user" :editable="!refused" />
</template>
```

```vue
<!-- resources/js/components/Editor.vue -->
<script setup lang="ts">
import Collaboration from '@tiptap/extension-collaboration';
import CollaborationCaret from '@tiptap/extension-collaboration-caret';
import StarterKit from '@tiptap/starter-kit';
import { EditorContent, useEditor } from '@tiptap/vue-3';
import { watch } from 'vue';
import type { OpenDocument } from 'yrby-laravel';

const props = defineProps<{
    document: OpenDocument;
    user: { name: string; color: string };
    editable: boolean;
}>();

const editor = useEditor({
    editable: props.editable,
    extensions: [
        // The document keeps its own history, so Tiptap's undo is turned off.
        StarterKit.configure({ undoRedo: false }),
        Collaboration.configure({ document: props.document.doc }),
        CollaborationCaret.configure({ provider: props.document.provider, user: props.user }),
    ],
});
watch(() => props.editable, (editable) => editor.value?.setEditable(editable));
</script>

<template>
    <EditorContent :editor="editor" />
</template>
```

- **`document` and `refused` are refs,** holding what the React hook's
  fields hold.
- **Pass the URL as a getter,** `() => props.body`, and the document is
  reopened when the prop changes. A plain string or a ref works too.
- **`document` is a shallow ref,** so Vue doesn't wrap the Yjs document in a
  proxy, which breaks it. Keep it out of `reactive()` and `ref()` for the
  same reason.
- **It needs Vue 3.3 or later.**

#### In a template page

A page that is a template has no component to call a hook from, so it has
a tag. Pass the document to the view, and `yrby_document` writes the tag
where the editor goes:

```rust
// the page's handler
Ok(view("post", data! {
    body => post.document("body"),
    user => json!({ "name": user.name, "color": "#2563eb" }),
}))
```

```html
<!-- resources/views/post.html -->
{{ yrby_document(body, user=user) }}
```

That renders `<yrby-document src="/yrby/post/42/body" user="...">`. The
document knows its own URL, so you never write one.

- **`user`** is who this person is, for everyone else's carets. Leave it
  out and people are anonymous.
- **Anything else you pass becomes an attribute:**
  `yrby_document(body, id="editor", class="prose")`.
- **For a route you wrote yourself, pass its URL as a string:**
  `data! { body => "/pad" }` works with the same `yrby_document(body)`.
  That covers a document with a key of its own
  (`yrby_laravel::document("pad")`), which has no URL to give and says so
  if you pass it, and a record's document on a `route.document` or a
  handler of your own, which isn't at the URL it would give.
- **The helper comes with the provider.** It needs MiniJinja, which a
  Laravel Rust app has unless you turned it off. In that case use
  `yrby-laravel` with `default-features = false`, and write the tag
  yourself: `<yrby-document src="{{ body }}">`.

Then import the element once, and bind your editor in one listener. It
serves every `<yrby-document>` in the app, whatever the model:

```js
// resources/js/app.js
import { Editor } from "@tiptap/core";
import StarterKit from "@tiptap/starter-kit";
import Collaboration from "@tiptap/extension-collaboration";
import CollaborationCaret from "@tiptap/extension-collaboration-caret";
import "yrby-laravel/element";

document.addEventListener("yrby:synced", ({ target, detail }) => {
  const editor = new Editor({
    element: target,
    extensions: [
      // The document keeps its own history, so Tiptap's undo is turned off.
      StarterKit.configure({ undoRedo: false }),
      Collaboration.configure({ document: detail.doc }),
      CollaborationCaret.configure({ provider: detail.provider, user: detail.user }),
    ],
  });
  detail.signal.addEventListener("abort", () => editor.destroy(), { once: true });
});
```

| On `<yrby-document>` | What it is |
|---|---|
| `src` | The document's URL. Changing it closes the document and opens the other one. |
| `user` | Who this person is, as JSON, for everyone else's carets. Optional. |
| `yrby:synced` | Fires once the document has caught up with the server. Its `detail` has `doc`, `provider`, `awareness`, `session`, `user` and `signal`. |
| `detail.signal` | Aborts when the element leaves the page or names another document. Remove the editor then. |
| `yrby:refused` | The app refused a request for the document, and it has stopped syncing. `detail.status` is `401`, `403` or `419`. |
| `element.current` | The same `detail`, for code that runs after the event. Undefined until synced. |

- **Both events bubble,** so one listener on `document` covers elements
  added to the page later.
- **The element is `inert` until its document has synced,** so nobody types
  into an editor that isn't showing the stored text yet.
- **Give it `display: block`** in your stylesheet. A custom element is
  inline until you say otherwise.
- **It is the same element as in yrby's Rails client,** with `src` where
  Rails has a signed `grant`.

#### Without a hook or a tag

`openDocument` is what the hooks and the tag all call. Use it directly when
you want the document without them:

```js
import { Editor } from "@tiptap/core";
import StarterKit from "@tiptap/starter-kit";
import Collaboration from "@tiptap/extension-collaboration";
import CollaborationCaret from "@tiptap/extension-collaboration-caret";
import { openDocument } from "yrby-laravel";

const user = { name: userName, color: "#2563eb" };
const { doc, provider } = openDocument(`/yrby/post/${postId}/body`, {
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
  the session cookie. The package adds Laravel's CSRF token itself, from
  the `XSRF-TOKEN` cookie or, failing that, a `csrf-token` meta tag.
- **`onRefused(status)` is called when the app refuses a request:** `401`
  for someone signed out, `403` for someone no longer allowed, `419` when
  the page's session has expired. The document stops syncing, and anything
  typed after that stays in the page only.
- **Every document on a page shares one connection to Reverb.** It is the
  package's own. If the page also uses Echo for something else, that is a
  second connection.

The package is a thin layer over
[yrby-client](https://www.npmjs.com/package/yrby-client);
`createLaravelConsumer` is the piece underneath, for using yrby-client's
own API.

### A record's documents

yrby stores which record a document belongs to in `y_documents`, as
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
  relationship never drags a snapshot along. Read a document's contents
  with `post.document("body")`, below.
- **When a record is deleted,** call `post.document("body").forget()` to
  delete its document and the changes stored for it.
- **The record's key has to be an integer** for now.

### Reading and editing from server code

A record hands out its documents, the way a searchable model hands out
`Post::search`. In a handler, a job or a command, `post.document("body")` is
the post's body. There is nothing to inject.

```rust
use yrby_laravel::Collaborative;
use yrby_laravel::yrs::{Transact, XmlElementPrelim, XmlFragment, XmlTextPrelim};

// From the demo: add a paragraph to a post's body. Tiptap keeps its content
// in the XML fragment "default", where a paragraph is an element holding text.
post.document("body")
    .edit(|doc| {
        let body = doc.get_or_insert_xml_fragment("default");
        let paragraph = XmlElementPrelim::new("paragraph", [XmlTextPrelim::new(note).into()]);
        body.push_back(&mut doc.transact_mut(), paragraph);
    })
    .await?;
```

`edit` changes the document the way a browser does: your closure gets the
current document, what it changed is stored, and every open editor receives
it.

| On `post.document("body")` | What it does |
|---|---|
| `.sync(&request)` | Answers the editor's request. This is what the document's route returns. |
| `.edit(\|doc\| ...)` | Changes the document, stores the change and sends it to every open editor. Gives back the change, or `None` if the closure wrote nothing. |
| `.to_html(&renderer)`, `.to_text(&renderer)` | The document as HTML or plain text. See the next section. |
| `.y_doc()` | The document as a `yrs::Doc`, built from the database on each call. Empty if nothing has been written. |
| `.state()` | The same contents as one Yjs update, or `None`. |
| `.append(&update)` | Stores a Yjs update you already have, such as an import. Nobody is told; editors get it when they next sync. |
| `.row()` | The document's row: its key and the record it belongs to. |
| `.forget()` | Deletes the document and every change stored for it. |
| `.key()`, `.channel()` | What it is stored under (`post/42/body`) and the channel its changes go out on. |
| `.path()` | Where `route.documents` serves it (`/yrby/post/42/body`). Passing the document to a view or as a prop gives the page the same string. |

- **Getting the handle reads nothing.** Each call above goes to the
  database when you make it.
- **Bring the trait into scope** with `use yrby_laravel::Collaborative;`
  where you call `.document(...)`.
- **A model that lists its documents has only those.** With the list below,
  `post.document("bdoy")` is an error when it's used, instead of a second,
  empty document. A model with an empty `impl Collaborative` takes any
  name.

  ```rust
  impl Collaborative for Post {
      const DOCUMENTS: &'static [DocumentOptions] =
          &[DocumentOptions::new("body"), DocumentOptions::new("summary")];
  }
  ```
- **Use `yrby_laravel::yrs`** for the document's types. It is the `yrs` this
  package was built with, so the versions can't drift apart.
- **What goes in the document depends on your editor.** Tiptap and
  ProseMirror keep an XML fragment, a plain textarea binding a `Y.Text`.
- **None of these check who is asking.** They are for code that already may.

### Showing a document without an editor

The server can turn a document into HTML itself, with no Node and no
headless browser. Use it for a page people read, an email, or a feed.

```rust
use yrby_laravel::{Collaborative, ProseMirror};

let tiptap = ProseMirror::tiptap();
let html = post.document("body").to_html(&tiptap).await?.unwrap_or_default();
```

To render one document more than once, load it once and hand it to the
renderer yourself:

```rust
let doc = post.document("body").y_doc().await?;
let html = tiptap.to_html(&doc).unwrap_or_default();
let text = tiptap.to_text(&doc).unwrap_or_default();
```

| Your editor | Renderer | What `to_html` gives |
|---|---|---|
| Tiptap | `ProseMirror::tiptap()` | The same HTML as the editor's own `getHTML()` |
| Another ProseMirror editor | `ProseMirror::new()` | Core ProseMirror nodes and marks |
| A Lexical editor | `Lexical::new()` | Core Lexical nodes. Your editor's own nodes need rules |

- **`to_text` is the document as plain text**, one line per block, for a
  search index or a preview.
- **Both give `None`** for a document nobody has written in yet, and for one
  the other kind of editor wrote.
- **They read the editor's default root**: `"default"` for Tiptap, `"root"`
  for Lexical. `to_html_in(&doc, "content")` reads another.
- **The output is markup.** The renderer escapes the document's text and
  attribute values, so a view prints it as it is (`{{ body | safe }}`).
- **Build a renderer once and reuse it.** It is cheap to clone and safe to
  share between requests.

Your own node types need a rule, or they render as their text with no markup
of their own. `tiptap.unknown_types(&doc)` lists the ones a document uses
that nothing covers.

```rust
use yrby_laravel::render::{Content, escape_attr};

let tiptap = ProseMirror::tiptap().node("callout", Content::Blocks, |node| {
    // Collaborators write these attribute values, so escape them.
    let kind = node.text("kind").unwrap_or_default();
    format!(
        r#"<aside class="callout callout--{}">{}</aside>"#,
        escape_attr(&kind),
        node.content
    )
});
```

The demo's `/posts/{post}/read` page is rendered this way. The renderers are
the Rust crates behind `Y::Tiptap` and `Y::Lexical` in yrby's Ruby gem,
[`prosemirror-yjs-html`](https://crates.io/crates/prosemirror-yjs-html) and
[`lexical-yjs-html`](https://crates.io/crates/lexical-yjs-html), whose
READMEs cover rules in full.

### Settings

| Setting | Where | Default | What it does |
|---|---|---|---|
| `DocumentOptions::encrypted()` | the model | off | Encrypt one attribute's document at rest. See below. |
| `YRBY_COMPACT_EVERY` | `.env` | `64` | How many changes a document collects before they're merged into its snapshot. |
| `YRBY_REVERB_URL` | `.env` | none | Where browsers reach Reverb, when that isn't where the app does: behind a proxy, or under a path, such as `https://example.com/reverb`. |
| `onRefused` | `openDocument` | none | Called with the HTTP status when the app refuses a request for the document. |
| `headers` | `openDocument` | none | Extra headers on the requests to the document's route. |
| `fetch` | `openDocument` | the browser's | A `fetch` of your own, for a route on another origin or a client that isn't a browser. |
| `connect` | `openDocument` | a Laravel Echo | Build the connection to Reverb yourself, from the address the route reports. |

`useDocument` takes the same options, except `onRefused`, which it turns
into the `refused` value it returns.

### Encryption at rest

Declare it on the model, per attribute:

```rust
// src/models.rs
use yrby_laravel::{Collaborative, DocumentOptions};

impl Collaborative for Post {
    const DOCUMENTS: &'static [DocumentOptions] = &[DocumentOptions::new("body").encrypted()];
}
```

Every update and snapshot yrby writes for a post's body is then encrypted
with Laravel's own encrypter, whether it came from a browser or from
`edit`. That means your `APP_KEY` and `APP_CIPHER`, and after a key
rotation, the old keys in `APP_PREVIOUS_KEYS` still read what they wrote.
Other attributes and other models stay plain.

A document with a key of its own has no model to declare it on, so say it
where the document is written, in its route and in any job that edits it:

```rust
yrby_laravel::document("pad").encrypted().sync(&request).await
```

- **Turning it on or off is safe.** An encrypted value is marked as such, so
  existing documents stay readable either way. A document's next compaction
  rewrites its snapshot under the current declaration and key.
- **A value is tied to its document.** A row copied onto another document
  fails to decrypt.
- **The state vector stays plain.** It holds client ids and counters, no
  content, and it's what lets a join start without decrypting anything.
- **It costs space.** Laravel's encrypter works on strings, so an encrypted
  value is about 2.4 times the size of the plain one (measured on a 48 KB
  update).
- **Presence isn't stored at all,** and changes still cross Reverb as they
  did before. This protects the database, not the wire; use TLS for that.

### Coming from yrby's Rails gem

The same things, said the Laravel way:

| yrby-rails | yrby-laravel |
|---|---|
| `rails generate yrby:install` | `providers.add(YrbyServiceProvider)`, once |
| `<%= collaborative_document_tag @post, :body %>` | `{{ yrby_document(body) }}`, with `post.document("body")` passed to the view as `body` |
| `import "yrby-client/element"` and a `yrby:synced` listener | `useDocument(body)` in React or Vue. In a template page, `import "yrby-laravel/element"` and the same listener |
| Nothing per model: the tag's grant names the record | `route.documents(PostPolicy::edit)`, once per model |
| `include Y::Collaborative` | `impl Collaborative for Post {}` |
| `has_collaborative_document :body, encrypted: true` | `DocumentOptions::new("body").encrypted()` in the model's `DOCUMENTS` |
| A signed grant in the page, checked by the channel's `authorized?` | No grant. The model's route checks the session and the policy on every change |
| `post.collaborative_document(:body)` | `post.document("body")` |
| `.edit { \|doc\| ... }` | `.edit(\|doc\| ...)` |
| `.y_doc`, `.load_state`, `.append(update)` | `.y_doc()`, `.state()`, `.append(&update)` |
| `Y::Tiptap.new(doc).to_html`, `Y::Lexical.new(doc).to_html` | `.to_html(&ProseMirror::tiptap())`, `.to_html(&Lexical::new())` |
| `Y::Lexxy.new(doc).to_html` | Not here yet: `Lexical::new()` renders core Lexical, without Lexxy's own nodes |
| `Y::Decoder.text(state)` | `.to_text(&renderer)` |
| `.key` | `.key()` |
| A key-only document on `Y::DocumentChannel` | `yrby_laravel::document("pad")` |
| `has_collaborative_document :body, channel: "..."` | Not here: write the route yourself (step 5) |
| Any record key, through GlobalID | Integer keys only |

### Try the demo

There are three example apps. [`examples/minimal`](examples/minimal) is the
smallest one that works: one model, one page, no sign-in, about 90 lines of
Rust and JavaScript. [`examples/live`](examples/live) is the one running at
[yrby.dev/laravel](https://yrby.dev/laravel), which that whole page is
served by: open to anyone, a room per visitor, with limits in place of
sign-in. `examples/demo`, below, has
sign-in, a document per post and a policy.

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

"Add a note from the server" makes the app itself write a paragraph into the
post, with `post.document("body").edit`. It appears in every open editor.

The post's page uses a `<yrby-document>` tag. `/posts/1/react` is the same
editor as a React component using `useDocument`, the way a page is written
in an app made with `laravel new`, and `/posts/1/vue` is it as a Vue
component.

The "Read" link, `/posts/1/read`, is the post as a page to read: the server
renders the document to HTML and plain text, with no editor and no
JavaScript.

To see the check on every change, move Grace to the other team while her
page is open (`UPDATE users SET team_id = 2 WHERE email = 'grace@example.com'`).
Her next keystroke is refused and her page says so.

### What the tests cover

- **In real browser pages** (`npm run e2e:browser`, Chromium through
  Playwright):
  - a guest is sent to the login page, and lands on the post after signing in;
  - two people see each other's typing, carets and names;
  - a change the server makes with `edit` appears in both editors;
  - a page with a `<yrby-document>` tag, a React page and a Vue page, each
    using its `useDocument`, sync with each other, and the React and Vue
    ones keep syncing after their components are remounted;
  - taking the tag out of the page removes its editor;
  - the page the server renders for a post has the same HTML the Tiptap
    editor gives for it, and its plain text;
  - a reload brings the document back from the database;
  - someone taken off the team mid-session has their next keystroke refused,
    their page says so, and nobody else receives it;
  - someone on another team is refused the page and the document;
  - signing out works.
- **The live demo** (`npm run e2e:live`) runs behind a proxy that serves the
  app and Reverb under paths of one origin, as it is deployed: a visit gets
  a room, two windows edit it together, the app sets no cookies, idle rooms
  are deleted and a room over its size is refused.
- **From Node clients** (`npm run e2e`): catching up after a disconnect, large
  pastes, compaction, and who may open a post's document or join its channel:
  not a guest, not another team's member, not a request without Laravel's
  CSRF token, and not someone who has just left the team. It also checks
  that a document is bound to its post, and that the app's polymorphic
  relationship finds it.
- **The Rust tests** (`cargo test`) cover the package on its own, on all four
  databases: what `route.documents` and `route.document` answer a guest,
  someone the policy refuses and someone it allows, for opening, changing
  and joining the channel; which names a model's route serves; the tag
  `yrby_document` writes for a document; that the channel signature is the one Reverb expects; server
  edits; reading a document as HTML and as text; one model encrypted beside
  one that isn't, and a keyed document encrypted; compaction; and the
  storage rules.
- **Both end-to-end tests** run in CI on SQLite and Postgres, using the built binary's
  `migrate`, `db:seed` and `reverb:start` commands (not the `laravel` CLI).
  The Node test also runs on MySQL and MariaDB.
- **Sessions are kept in the database** in these runs, as in the demo's
  `.env.example`.
- **Only Chromium** has been tried, and only on `localhost` over plain HTTP.

## How it works

Reverb speaks the Pusher protocol, where the server never sees what a client
sends over its socket. So a client sends its changes over HTTP, and the app
relays them through Reverb. Every request goes to the document's route in
your app, after your authorization:

- `{"op": "open"}` answers the document's private channel, the server's
  side of the sync handshake, and where your Reverb server is (its address
  and public key, from the settings your app already has). The page
  connects with that, so it needs no Echo setup.
- `{"op": "subscribe", "socket_id": ...}` signs that socket's subscription
  to the channel, the way Laravel's `/broadcasting/auth` does for a channel
  in your own list. Reverb lets a socket into a private channel only with
  such a signature, so this route is the only way in.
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
  production at managed Reverb on Laravel Cloud. Browsers are sent to the
  address in `REVERB_HOST`, `REVERB_PORT` and `REVERB_SCHEME`; a setup where
  browsers reach Reverb at a different address than the app does isn't
  covered yet.
- Sharing a connection with the page's own Echo. A page that uses Echo for
  other things has two connections to Reverb.

## License

MIT
