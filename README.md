# yrby-laravel

Collaborative editing for [Laravel Rust](https://laravel.com/rust), built on
[yrby](https://github.com/jpcamara/yrby).

Multiple people edit the same [Yjs](https://yjs.dev) document and see each
other's changes and cursors live. Changes are saved to your database first,
then broadcast to everyone else over Reverb.

![Two people editing a post together: Ada writes while Grace adds a task list, and the server adds a note](docs/editor.gif)

> [!WARNING]
> yrby-laravel is currently in beta. Releases before 1.0 may include breaking changes to APIs and configuration.

Mark a model as collaborative and add a route for its documents:

```rust
impl Collaborative for Post {}        // the model
route.documents(PostPolicy::edit);    // who may edit a post's documents
```

Pass a document to your page:

```rust
inertia::render("Post", props! { body => post.document("body") })   // the page's handler
```

And open it:

```js
const { document } = useDocument(body);   // the page, in React or Vue
```

There are no tokens to issue, no channels to register and no Echo to set up.
A document is a route in your app. It's protected by your session and a
policy like any other route, and the policy is checked on every change.

Not using React or Vue? There's a tag for templates:
`{{ yrby_document(body) }}`.

You can try it at [yrby.dev/laravel](https://yrby.dev/laravel), which is a
Laravel Rust app running this package.

## Getting started

These steps follow [`examples/demo`](examples/demo), the app in the GIF.
People sign in, and everyone on a post's team can edit the post's body.

### 1. Add the crate

```toml
# Cargo.toml
[dependencies]
laravel-rust = { version = "0.1", features = ["database-postgres", "reverb"] }
yrby-laravel = "0.1"
```

If you don't have the `reverb` feature on `laravel-rust` yet, add it. All of
Laravel's databases work: PostgreSQL, MySQL, MariaDB and SQLite.

### 2. Turn on Reverb

A new app's `.env` has these already, with `BROADCAST_CONNECTION=log` and
the `REVERB_APP_*` values blank:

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

These are all Reverb's own settings. yrby doesn't add any. Locally the
values can be anything, but `reverb:start` won't run until all three
`REVERB_APP_*` values are set.

> [!NOTE]
> Without Reverb a document still opens and saves, but only for one person.
> The browser console will tell you changes aren't being broadcast.

### 3. Register the provider and migrate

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

```sh
laravel migrate        # or: cargo run -- migrate
```

The migration adds two tables, `y_documents` and `y_document_updates`.

### 4. Make a model collaborative

Implement `Collaborative` on the model and write a policy for who can edit.
In the demo that's anyone on the post's team:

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

Then add a route for the model's documents and give it the policy method:

```rust
// src/routes/web.rs in a new app
use yrby_laravel::DocumentRoutes;

pub fn routes(route: &mut Router) {
    route.documents(PostPolicy::edit);
}
```

That registers `POST /yrby/post/{post}/{document_name}`. The body of post 42
is at `/yrby/post/42/body`.

You won't write that URL yourself. `post.document("body")` turns into it
when you pass it to a page, which is the next step.

The one route handles every document on the model. If posts get a `summary`
later, `post.document("summary")` just works. Another model is the same two
lines again.

`route.documents` returns the route, so you can chain middleware or a name
onto it. [Who can edit, and who can read](#who-can-edit-and-who-can-read)
has more on what the route checks.

### 5. Put an editor on the page

```sh
npm install yrby-laravel yrby-client
```

You need both. `yrby-laravel` is built on
[yrby-client](https://www.npmjs.com/package/yrby-client). `laravel-echo` and
`pusher-js` come along as dependencies, but you don't configure them. The
page finds out where Reverb is from the document's route.

Yjs comes in with your editor's Yjs binding. Tiptap's collaboration
extension installs it, for instance. If you're not using an editor, install
`yjs` and `y-protocols` too.

#### React

New Laravel Rust apps come with Inertia and React. Pass the document as a
prop:

```rust
// the page's handler
inertia::render("Post", props! { body => post.document("body"), user_name => &user.name })
```

On the page it's a string, the document's URL, and you give it to
`useDocument`. If you've used Echo's `useEcho` it's the same idea: it opens
the document on mount and closes it on unmount.

What you get back is a Yjs document, so any editor with a Yjs binding
works. Here's [Tiptap](https://tiptap.dev) with a toolbar, task lists and
highlights:

```tsx
// resources/js/pages/Post.tsx
import type { ChainedCommands, Editor as TiptapEditor } from '@tiptap/core';
import Collaboration from '@tiptap/extension-collaboration';
import CollaborationCaret from '@tiptap/extension-collaboration-caret';
import Highlight from '@tiptap/extension-highlight';
import { TaskItem, TaskList } from '@tiptap/extension-list';
import { Placeholder } from '@tiptap/extensions';
import { EditorContent, useEditor, useEditorState } from '@tiptap/react';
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
                Highlight,
                TaskList,
                TaskItem.configure({ nested: true }),
                Placeholder.configure({ placeholder: 'Write something…' }),
                Collaboration.configure({ document: document.doc }),
                CollaborationCaret.configure({ provider: document.provider, user }),
            ],
        },
        [document],
    );

    return (
        <div>
            <Toolbar editor={editor} />
            <EditorContent editor={editor} />
        </div>
    );
}

// The toolbar's buttons: a label, the name Tiptap knows the formatting by,
// and what pressing it does.
const tools: [string, string, (chain: ChainedCommands) => ChainedCommands][] = [
    ['Bold', 'bold', (chain) => chain.toggleBold()],
    ['Italic', 'italic', (chain) => chain.toggleItalic()],
    ['Highlight', 'highlight', (chain) => chain.toggleHighlight()],
    ['Heading', 'heading', (chain) => chain.toggleHeading({ level: 2 })],
    ['List', 'bulletList', (chain) => chain.toggleBulletList()],
    ['Tasks', 'taskList', (chain) => chain.toggleTaskList()],
    ['Quote', 'blockquote', (chain) => chain.toggleBlockquote()],
    ['Code', 'codeBlock', (chain) => chain.toggleCodeBlock()],
];

function Toolbar({ editor }: { editor: TiptapEditor }) {
    // Which formats the cursor is in. useEditorState re-renders the toolbar
    // when the answer changes.
    const active = useEditorState({ editor, selector: ({ editor }) => tools.map(([, name]) => editor.isActive(name)) });

    return (
        <div>
            {tools.map(([label, , run], index) => (
                <button
                    key={label}
                    type="button"
                    aria-pressed={active[index]}
                    // Keep the selection in the editor while the button is pressed.
                    onMouseDown={(event) => event.preventDefault()}
                    onClick={() => run(editor.chain().focus()).run()}
                >
                    {label}
                </button>
            ))}
        </div>
    );
}
```

A few notes on that:

- `document` is null until it has synced with the server. Wait for it before
  mounting the editor. If you don't, the editor adds an empty paragraph of
  its own on top of what's stored.
- `refused` is the HTTP status when the app says no: `401` signed out, `403`
  not allowed, `419` session expired. Otherwise it's `null`.
- `user` is the name and color other people see on your cursor.

The demo has this component at `/posts/1/react`. I've also run these steps
in a fresh app from Laravel's skeleton
([laravel/rust](https://github.com/laravel/rust)), and they were enough to
get two browsers editing a post together.

#### Vue

Same handler, and the same hook from `yrby-laravel/vue`:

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

Here `document` and `refused` are refs. Passing the URL as a getter
(`() => props.body`) reopens the document when the prop changes. A plain
string or a ref works too.

> [!NOTE]
> `document` is a shallow ref. Don't put it in `reactive()` or `ref()`. Yjs
> documents break when Vue proxies them. You need Vue 3.3 or later.

#### Templates

For server-rendered pages there's a tag. Pass the document to the view:

```rust
// the page's handler
Ok(view("post", data! {
    body => post.document("body"),
    user => json!({ "name": user.name, "color": "#2563eb" }),
}))
```

And put it where the editor goes:

```html
<!-- resources/views/post.html -->
{{ yrby_document(body, user=user) }}
```

That renders `<yrby-document src="/yrby/post/42/body" user="...">`. `user`
is optional, and without it people show up as anonymous. Any other argument
becomes an attribute, like `yrby_document(body, id="editor", class="prose")`.

Then import the element and attach your editor once a document has synced.
One listener handles every `<yrby-document>` in your app:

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
| `src` | The document's URL. Change it and the element closes the document and opens the other one. |
| `user` | Who this person is, as JSON, for everyone else's carets. Optional. |
| `yrby:synced` | Fires once the document has caught up with the server. Its `detail` has `doc`, `provider`, `awareness`, `session`, `user` and `signal`. |
| `detail.signal` | Aborts when the element leaves the page or names another document. Remove the editor then. |
| `yrby:refused` | The app refused a request for the document, and it has stopped syncing. `detail.status` is `401`, `403` or `419`. |
| `element.current` | The same `detail`, for code that runs after the event. Undefined until synced. |

- Both events bubble, so a listener on `document` also catches tags added
  later.
- The element is `inert` until it has synced, so nobody can type into it
  early.
- Custom elements are inline by default. Give it `display: block`.
- If you've used yrby's Rails client, this is the same element. It takes a
  `src` where Rails takes a signed `grant`.

The demo's post page is a fuller version with a toolbar:
[`examples/demo/resources/js/editor.js`](examples/demo/resources/js/editor.js).

If the document is served from a route you wrote yourself, pass the URL as a
string: `data! { body => "/pad" }`. You'll need that for keyed documents
(`yrby_laravel::document("pad")`), which don't have a URL of their own, and
for anything you serve from `route.document` or your own handler.

The helper needs MiniJinja. If you've turned that off in `laravel-rust`, set
`default-features = false` on `yrby-laravel` and write the tag by hand:
`<yrby-document src="{{ body }}">`.

#### Without a hook or a tag

The hooks and the tag both call `openDocument`. You can call it yourself:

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

It returns:

| Field | What it is |
|---|---|
| `doc` | The shared `Y.Doc`. Bind your editor to it, or use it directly: `doc.getText("content").insert(0, "hello")`. |
| `awareness` | Who else is here, and where their cursors are. |
| `provider` | What editor bindings that ask for a "provider" want. Also `provider.status` and `provider.onStatusChange`. |
| `synced` | A promise that resolves once the document has caught up with the server. |
| `close()` | Stops syncing, after sending anything still unsaved. |

Requests are same-origin, so your session cookie is sent with them. The CSRF
token is added for you, from the `XSRF-TOKEN` cookie or a `csrf-token` meta
tag.

`onRefused(status)` is called when the app refuses a request. That's a `401`
or `403`, or a `419` if the session expired. Syncing stops at that point,
and anything typed afterwards isn't saved.

All the documents on a page share one Reverb connection. It's separate from
your own Echo instance if you have one, so for now that's two connections.

If you want something lower level, `createLaravelConsumer` gives you a
consumer for yrby-client's own API.

### 6. Run it

```sh
laravel dev            # the app             (or: cargo run)
laravel reverb:start   # Reverb, in another terminal (or: cargo run -- reverb:start)
```

## Who can edit, and who can read

Every request for a document goes through its route, so it goes through your
session, CSRF protection and policy. Guests get a `401`, users the policy
rejects get a `403`, and a missing post is a `404`.

That includes every change, not just opening the document. If someone is
removed from the team while they have the page open, their next keystroke is
rejected. It isn't stored and nobody else sees it.

Reading uses the same policy. Changes are broadcast on a private Reverb
channel, and the only way to join it is with a signature from the document's
route. You don't register the channel yourself.

Checking on every change is cheap. I measured about a millisecond per change
for the session, user and post lookups, using database sessions on both
Postgres and SQLite.

### Which documents a model has

By default the route accepts any document name (letters, digits, `_` and
`-`), so anyone who can edit a post can start a new document on it. To limit
it to a fixed list:

```rust
impl Collaborative for Post {
    const DOCUMENTS: &'static [DocumentOptions] =
        &[DocumentOptions::new("body"), DocumentOptions::new("summary")];
}
```

Other names get a `404`, and a typo like `post.document("bdoy")` is an error
rather than a new empty document.

### A document with its own URL or rule

`route.document` registers one document at a URL you pick, with its own
policy method:

```rust
route.documents(PostPolicy::edit);
route.document("/posts/{post}/review-notes", "review_notes", PostPolicy::review);
```

Once a document has its own route, the shared route returns a `404` for it.
Otherwise the shared route would be a way around the stricter rule.

### When one policy method isn't enough

Both helpers are shorthand for a handler like this one. Write it yourself if
you need more than one check, or a user from another guard:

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

> [!WARNING]
> `sync` doesn't authorize anything. Whoever can reach it can read and
> change the document, so authorize first.

If the model also has `route.documents`, list the model's documents (as
above) and leave this one out, or the shared route will serve it too.

### A document that doesn't belong to a record

`yrby_laravel::document(key)` gives you a document by key, for something
like a shared pad or a document per room. It works the same as a record's
document:

```rust
route.post("/pad", |request: Request| async move {
    yrby_laravel::document("pad").sync(&request).await
});
```

## A record's documents

A document's key is its record's morph name, id and attribute, like
`post/42/body`. The same three values are stored in `y_documents` as
`record_type`, `record_id` and `name`, which are the columns Laravel's
polymorphic relationships expect.

That means you can set up a relationship to them. Laravel needs to know
which models can be the parent, so you define a small model over yrby's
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

`name` is the attribute, so a post with a `body` and a `summary` has two
documents.

The model doesn't include a document's contents, so loading the relationship
stays cheap. To read the contents use `post.document("body")`, which is
covered next.

Deleting a record doesn't delete its documents. Call
`post.document("body").forget()` when you delete one.

Record keys have to be integers for now.

## Editing from the server

`post.document("body")` works anywhere in your app: handlers, jobs,
commands. There's nothing to inject.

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

`edit` gives your closure the current document. Whatever you change is
stored and sent to every open editor, the same as a change from a browser.

Everything on the handle:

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

- Getting the handle doesn't touch the database. Each method does when you
  call it.
- You need `use yrby_laravel::Collaborative;` in scope to call
  `.document(...)`.
- Use `yrby_laravel::yrs` for Yjs types, so you're on the same `yrs` version
  as the package.
- What's inside the document depends on the editor. Tiptap and ProseMirror
  use an XML fragment. A textarea binding uses a `Y.Text`.
- None of these methods check permissions. They're meant for code that's
  already authorized.

## Rendering without an editor

You can render a document to HTML on the server, for a public page, an email
or a feed. There's no Node or headless browser involved:

```rust
use yrby_laravel::{Collaborative, ProseMirror};

let tiptap = ProseMirror::tiptap();
let html = post.document("body").to_html(&tiptap).await?.unwrap_or_default();
```

To render the same document more than once, load it once and pass it to the
renderer:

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

- `to_text` returns plain text, one line per block. It's good for search or
  previews.
- Both return `None` if the document is empty, or was written by a different
  kind of editor.
- They read the editor's default root, which is `"default"` for Tiptap and
  `"root"` for Lexical. `to_html_in(&doc, "content")` reads a different one.
- Text and attribute values are escaped, so you can print the result as
  markup in a view: `{{ body | safe }}`.
- Renderers are cheap to clone and safe to share. Build one and reuse it.

Custom node types need a rule, or they render as plain text.
`tiptap.unknown_types(&doc)` tells you which types in a document don't have
one.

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

The demo's `/posts/{post}/read` page uses this. The renderers are separate
crates, [`prosemirror-yjs-html`](https://crates.io/crates/prosemirror-yjs-html)
and [`lexical-yjs-html`](https://crates.io/crates/lexical-yjs-html). They're
the same ones behind `Y::Tiptap` and `Y::Lexical` in yrby's Ruby gem, and
their READMEs have more on rules.

## Encryption at rest

Encryption is per attribute, set on the model:

```rust
// src/models.rs
use yrby_laravel::{Collaborative, DocumentOptions};

impl Collaborative for Post {
    const DOCUMENTS: &'static [DocumentOptions] = &[DocumentOptions::new("body").encrypted()];
}
```

Updates and snapshots for that document are then encrypted with Laravel's
encrypter, using your `APP_KEY` and `APP_CIPHER`. Key rotation works the way
it does elsewhere in Laravel: keys in `APP_PREVIOUS_KEYS` can still read
what they wrote.

Keyed documents don't have a model, so you say it wherever the document is
used:

```rust
yrby_laravel::document("pad").encrypted().sync(&request).await
```

Some details:

- You can turn it on or off at any time. Existing documents stay readable,
  and each one is rewritten under the current setting the next time it
  compacts.
- Encrypted values are tied to their document. A row copied to a different
  document won't decrypt.
- The state vector isn't encrypted. It has client ids and counters but no
  content, and leaving it plain means someone can join without anything
  being decrypted.
- Encrypted values are about 2.4 times the size, because Laravel's encrypter
  works on strings. I measured that on a 48 KB update.
- This covers the database only. Changes still travel through Reverb as
  before, so use TLS. Presence is never stored.

## Settings

| Setting | Where | Default | What it does |
|---|---|---|---|
| `DocumentOptions::encrypted()` | the model | off | Encrypt one attribute's document at rest. See above. |
| `YRBY_COMPACT_EVERY` | `.env` | `64` | How many changes a document collects before they're merged into its snapshot. |
| `YRBY_REVERB_URL` | `.env` | none | Where browsers reach Reverb, when that isn't where the app does: behind a proxy, or under a path, such as `https://example.com/reverb`. |
| `onRefused` | `openDocument` | none | Called with the HTTP status when the app refuses a request for the document. |
| `headers` | `openDocument` | none | Extra headers on the requests to the document's route. |
| `fetch` | `openDocument` | the browser's | A `fetch` of your own, for a route on another origin or a client that isn't a browser. |
| `connect` | `openDocument` | a Laravel Echo | Build the connection to Reverb yourself, from the address the route reports. |

`useDocument` takes the same options as `openDocument`, except `onRefused`.
It gives you `refused` instead.

## Coming from yrby's Rails gem

How the Rails API maps over:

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
| `has_collaborative_document :body, channel: "..."` | Not here: [write the route yourself](#when-one-policy-method-isnt-enough) |
| Any record key, through GlobalID | Integer keys only |

## Example apps

- [`examples/minimal`](examples/minimal) has one model, one page and no
  sign-in. It's about 90 lines of Rust and JavaScript.
- [`examples/live`](examples/live) is the app behind
  [yrby.dev/laravel](https://yrby.dev/laravel). There's no sign-in, each
  visitor gets a room, and it's rate limited.
- [`examples/demo`](examples/demo) is the app in the GIF, with sign-in, a
  document per post and a policy.

To run the demo:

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
another. The password is `password`. Open "Team notes" in both.
`mallory@example.com` is on a different team and gets a 403.

Things to try:

- "Add a note from the server" writes a paragraph into the post with
  `post.document("body").edit`. It appears in every open editor.
- `/posts/1/react` and `/posts/1/vue` are the same post using `useDocument`.
  The main page uses the `<yrby-document>` tag.
- `/posts/1/read` is the post rendered to HTML and plain text on the server.
- Move Grace to another team while she has the page open
  (`UPDATE users SET team_id = 2 WHERE email = 'grace@example.com'`). Her
  next keystroke is refused, and her page says so.

`npm run record` in `js/` records the GIF at the top from this app.

## Tests

Most of the testing is end to end, against the example apps.

`npm run e2e:browser` drives the demo in Chromium with Playwright:

- guests are sent to log in, then land back on the post
- two people see each other's typing, cursors and names
- a server `edit` shows up in both editors
- the tag, React and Vue pages sync with each other, and the React and Vue
  pages keep syncing after a remount
- removing the tag removes the editor
- the server-rendered HTML matches Tiptap's own, including task lists and
  highlights
- a reload brings the document back from the database
- someone removed from the team mid-session has their next keystroke refused
- someone on another team can't load the page or the document

`npm run e2e:live` runs the live demo the way it's deployed, behind a proxy
with the app and Reverb under paths of one origin. It checks that a visitor
gets a room, two windows can edit it, no cookies are set, idle rooms are
deleted and oversized rooms are refused.

`npm run e2e` uses Node clients. It covers catching up after a disconnect,
large pastes, compaction and access: guests, other teams' members, requests
without a CSRF token and people who just left the team are all refused.

`cargo test` covers the crate by itself on all four databases. That's the
routes' responses, document names, the `yrby_document` tag, Reverb's channel
signatures, server edits, rendering, encryption, compaction and storage.

CI runs the end-to-end suites on SQLite and Postgres, and the Node suite on
MySQL and MariaDB as well.

I've only tested in Chromium, on `localhost` over plain HTTP.

## How it works

Reverb speaks the Pusher protocol, where the server doesn't see what clients
send over the socket. So the browser sends changes over HTTP, and your app
broadcasts them through Reverb.

It all goes through the document's route, as one of three operations:

- `{"op": "open"}` returns the document's private channel, the server's half
  of the sync handshake, and your Reverb server's address and public key.
  That's how the page connects without any Echo setup.
- `{"op": "subscribe", "socket_id": ...}` signs the socket's subscription to
  the channel, like `/broadcasting/auth` does for your own channels. Reverb
  won't let a socket into a private channel without it.
- `{"op": "message", "data": ...}` stores a change, broadcasts it to
  everyone but the sender, and acknowledges it.

Authorizing on each request is the usual way in Laravel. Livewire does it
too, re-running a page's `auth` and `can:` middleware on every update.
yrby's Rails engine uses signed grants because its changes go over a
long-lived socket, with no new request to check. Here there's a request for
every change.

Storage is two tables, `y_documents` and `y_document_updates`, with the same
layout as yrby's Rails engine.

[docs/internals.md](docs/internals.md) goes through the Rust code: the
provider, the store-relay-ack order, compaction and the Reverb relay.

## Development

You need Rust 1.99, which `rust-toolchain.toml` pins. The crate needs a
database driver feature to build by itself:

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

- Reading isn't cut off right away. Someone who loses access can't write on
  their next change, but they keep receiving other people's changes until
  their socket reconnects or they try to write. Reverb only checks the
  channel on subscribe.
- A refused page doesn't recover. After a `401` or `419` the person has to
  sign in and reload, and anything typed after the refusal is lost.
- I've only tried session sign-in. The route can use any of Laravel's
  authentication, so a mobile app with tokens should work, but it's
  untested.
- If you use yrby-client directly through `createLaravelConsumer`, someone
  who joins late can wait up to 15 seconds to see who's already there.
  `openDocument` works around it until
  [jpcamara/yrby#147](https://github.com/jpcamara/yrby/pull/147) is
  released.
- Production Reverb. `reverb:start` is one process, and Laravel's docs
  recommend managed Reverb on Laravel Cloud for production. yrby.dev runs
  `reverb:start` behind a proxy, which is fine for a demo.
- A page that uses Echo for other things ends up with two connections to
  Reverb.

## License

MIT
