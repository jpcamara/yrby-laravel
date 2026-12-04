# yrby-laravel

yrby-laravel adds collaborative editing to
[Laravel Rust](https://laravel.com/rust) apps. It's built on
[yrby](https://github.com/jpcamara/yrby), and it lets multiple people edit
the same [Yjs](https://yjs.dev) document and see each other's changes and
cursors as they type. Every change is saved to your database before it's
broadcast to anyone else over Reverb.

![Two people editing a post together: Ada writes while Grace adds a task list, and the server adds a note](docs/editor.gif)

> [!WARNING]
> yrby-laravel is currently in beta. Releases before 1.0 may include
> breaking changes to APIs and configuration.

Here's roughly what it takes once it's installed. On the server you mark a
model as collaborative, and add a route for its documents with the policy
method that decides who can edit them:

```rust
impl Collaborative for Post {}        // the model
route.documents(PostPolicy::edit);    // who can edit a post's documents
```

Then you pass a document to your page, and open it there with a hook:

```rust
inertia::render("Post", props! { body => post.document("body") })   // the page's handler
```

```js
const { document } = useDocument(body);   // the page, in React or Vue
```

Each document is served from a normal route in your app, so your session and
a policy protect it the same way they would any other route. The policy is
checked on every change, which means you don't need to issue tokens,
register a channel or set up Echo to make any of this work.

If you're not using React or Vue, there's also a tag for templates:
`{{ yrby_document(body) }}`.

You can try it out at [yrby.dev/laravel](https://yrby.dev/laravel), which is
a Laravel Rust app running this package.

## Getting started

We'll follow [`examples/demo`](examples/demo) here, which is the app in the
GIF. People sign in, and everyone on a post's team can edit that post's body
together.

### 1. Add the crate

```toml
# Cargo.toml
[dependencies]
laravel-rust = { version = "0.1", features = ["database-postgres", "reverb"] }
yrby-laravel = "0.1"
```

If you don't already have the `reverb` feature on `laravel-rust` you'll need
to add it, since that's how changes get to other people. yrby-laravel itself
works with PostgreSQL, MySQL, MariaDB and SQLite.

If you're on SQLite, add `journal_mode=wal` to your `DATABASE_URL`. Every
change to a document is a write, and under load the slowest requests were
about ten times slower with SQLite's default journal in my testing.

### 2. Turn on Reverb

A new app's `.env` already has these lines, but with
`BROADCAST_CONNECTION=log` and the three `REVERB_APP_*` values left blank:

```sh
# .env
BROADCAST_CONNECTION=reverb
REVERB_APP_ID=1                   # identifies your app to Reverb
REVERB_APP_KEY=my-app-key         # public, browsers connect with this
REVERB_APP_SECRET=my-app-secret   # keep this secret, your app signs with it
REVERB_HOST=localhost
REVERB_PORT=8080
```

These are all Reverb's own settings - yrby doesn't add any. For local
development you can put whatever you like in them, but `reverb:start` won't
run until all three `REVERB_APP_*` values are set.

> [!NOTE]
> If you skip this step a document will still open and save, but only for
> one person. You'll see a warning in the browser console that changes
> aren't being broadcast.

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

The migration adds two tables, `y_documents` and `y_document_updates`, and
that's all the setup the app itself needs.

### 4. Make a model collaborative

There are two parts to this. First, implement `Collaborative` on the model
and write a policy method for who can edit it. In the demo that's anyone on
the post's team:

```rust
// src/models.rs
impl Collaborative for Post {}

pub struct PostPolicy;

#[policy]
impl PostPolicy {
    /// Everyone on a post's team can edit it.
    pub fn edit(user: &User, post: &Post) -> bool {
        user.team_id == post.team_id
    }
}
```

Then add a route for the model's documents and hand it that policy method:

```rust
// src/routes/web.rs in a new app
use yrby_laravel::DocumentRoutes;

pub fn routes(route: &mut Router) {
    route.documents(PostPolicy::edit);
}
```

That registers `POST /yrby/post/{post}/{document_name}`, which puts the body
of post 42 at `/yrby/post/42/body`. You shouldn't need to write that URL by
hand though, because `post.document("body")` turns into it when you pass it
to a page (we'll get to that in the next step).

That one route handles every document on the model, so if posts get a
`summary` later you can call `post.document("summary")` without adding
anything. For another model you'd repeat the same two lines.

`route.documents` gives you back the route, which means you can chain
middleware or a name onto it like normal. If you want to know exactly what
the route checks, that's covered in
[Who can edit, and who can read](#who-can-edit-and-who-can-read).

### 5. Put an editor on the page

```sh
npm install yrby-laravel yrby-client
```

You need both packages because `yrby-laravel` is built on top of
[yrby-client](https://www.npmjs.com/package/yrby-client). `laravel-echo` and
`pusher-js` get installed as dependencies too, but you can leave them
unconfigured, since the page gets Reverb's address from the document's
route.

Neither package installs Yjs itself. Normally your editor's Yjs binding
brings it in (Tiptap's collaboration extension does, for instance), but if
you're using a document without an editor you'll need to install `yjs` and
`y-protocols` yourself.

#### React

New Laravel Rust apps come with Inertia and React, so we'll start there.
Pass the document to your page as a prop:

```rust
// the page's handler
inertia::render("Post", props! { body => post.document("body"), user_name => &user.name })
```

By the time it reaches the page it's just a string - the document's URL -
and you hand that to `useDocument`. If you've used Echo's `useEcho` it works
the same way, opening the document when the component mounts and closing it
again on unmount.

You get a regular Yjs document back, which means any editor with a Yjs
binding will work with it. Here's a [Tiptap](https://tiptap.dev) editor with
a toolbar, task lists and highlights:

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

    // `document` is null until it has synced.
    return document && <Editor document={document} user={user} editable={!refused} />;
}

function Editor({ document, user, editable }: { document: OpenDocument; user: User; editable: boolean }) {
    const editor = useEditor(
        {
            editable,
            extensions: [
                // Collaboration has its own undo, so turn Tiptap's off.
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

// Toolbar buttons: a label, Tiptap's name for the format, and the command
// to run.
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
    // Which formats are active at the cursor. useEditorState re-renders the
    // toolbar when that changes.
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

There's a lot of Tiptap in there, but only three things come from yrby:

- `document` is null until it has synced with the server. You'll want to
  wait for it before mounting the editor, because otherwise the editor adds
  an empty paragraph of its own above the stored content.
- `refused` is the HTTP status if the app refused the document (`401` if
  you're signed out, `403` if you're not allowed, `419` if the session
  expired), and `null` the rest of the time.
- `user` is the name and color that other people see on your cursor.

The demo has this same component at `/posts/1/react`. I also tried these
steps on a brand new app from Laravel's skeleton
([laravel/rust](https://github.com/laravel/rust)), and that was all it took
to get two browsers editing a post together.

#### Vue

The handler doesn't change for Vue, and the hook is the same one, imported
from `yrby-laravel/vue`:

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

The difference is that `document` and `refused` are refs here. If you pass
the URL as a getter (`() => props.body`) the document gets reopened whenever
the prop changes, although a plain string or a ref works too.

> [!NOTE]
> `document` is a shallow ref, and you'll want to keep it out of
> `reactive()` and `ref()` because Yjs documents break when Vue proxies
> them. This needs Vue 3.3 or later.

#### Templates

If your pages are server-rendered templates there's no component to call a
hook from, which is what the tag is for. Pass the document to the view:

```rust
// the page's handler
Ok(view("post", data! {
    body => post.document("body"),
    user => json!({ "name": user.name, "color": "#2563eb" }),
}))
```

And then put the tag wherever the editor should go:

```html
<!-- resources/views/post.html -->
{{ yrby_document(body, user=user) }}
```

That renders `<yrby-document src="/yrby/post/42/body" user="...">`. The
`user` is optional (without it people just show up as anonymous). Any other
argument you pass becomes an attribute on the tag, like
`yrby_document(body, id="editor", class="prose")`.

From there you import the element and attach your editor once a document has
synced. You only need to do this once, because the event bubbles up from
every `<yrby-document>` on the page:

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
| `src` | The document's URL. If it changes, the element closes the old document and opens the new one. |
| `user` | Optional. JSON with the name and color other people see on this person's cursor. |
| `yrby:synced` | Fires once the document has synced. `detail` has `doc`, `provider`, `awareness`, `session`, `user` and `signal`. |
| `detail.signal` | Aborts when the element is removed or its `src` changes. Destroy your editor when it does. |
| `yrby:refused` | Fires when the app refuses a request for the document. Syncing stops. `detail.status` is `401`, `403` or `419`. |
| `element.current` | The same `detail`, for code that runs after the event. Undefined until synced. |

A few other things about the element:

- Both events bubble, which is also why a listener on `document` picks up
  tags that get added to the page later.
- The element stays `inert` until it has synced so that nobody can type into
  it early.
- Custom elements are inline by default, so you'll probably want to give it
  `display: block` in your CSS.
- If you've used yrby's Rails client this is the same element, except it
  takes a `src` where the Rails one takes a signed `grant`.

The demo's post page has a fuller version of this with a toolbar, in
[`examples/demo/resources/js/editor.js`](examples/demo/resources/js/editor.js).

If you're serving a document from a route you wrote yourself, pass its URL
to the view as a string instead (`data! { body => "/pad" }`). You'll need to
do that for keyed documents like `yrby_laravel::document("pad")`, since they
don't have a URL of their own, and for anything you serve from
`route.document` or your own handler.

The helper also depends on MiniJinja. If you've turned that off in
`laravel-rust`, set `default-features = false` on `yrby-laravel` and write
the tag by hand: `<yrby-document src="{{ body }}">`.

#### Without a hook or a tag

The hooks and the tag are both just calling `openDocument` underneath, and
you can call it yourself if you'd rather wire things up by hand:

```js
import { Editor } from "@tiptap/core";
import StarterKit from "@tiptap/starter-kit";
import Collaboration from "@tiptap/extension-collaboration";
import CollaborationCaret from "@tiptap/extension-collaboration-caret";
import { openDocument } from "yrby-laravel";

const user = { name: userName, color: "#2563eb" };
const { doc, provider } = openDocument(`/yrby/post/${postId}/body`, {
  user,
  // The app refused the document. Stop editing, since nothing will save.
  onRefused(status) {
    editor.setEditable(false);
  },
});

const editor = new Editor({
  element,
  extensions: [
    StarterKit.configure({ undoRedo: false }),
    Collaboration.configure({ document: doc }),
    CollaborationCaret.configure({ provider, user }),
  ],
});
```

Here's what it gives you back:

| Field | What it is |
|---|---|
| `doc` | The shared `Y.Doc`. Bind your editor to it, or use it directly: `doc.getText("content").insert(0, "hello")`. |
| `awareness` | The Yjs awareness instance: who's here and where their cursors are. |
| `provider` | Pass this to editor bindings that take a provider. Also has `provider.status` and `provider.onStatusChange`. |
| `synced` | A promise that resolves once the document has synced. |
| `close()` | Stops syncing, after sending anything still unsaved. |

The requests are same-origin, which means your session cookie gets sent
along with them. The package also adds Laravel's CSRF token for you (it
reads the `XSRF-TOKEN` cookie, or a `csrf-token` meta tag if there's no
cookie).

If the app refuses a request, `onRefused(status)` gets called with the
`401`, `403` or `419`. Syncing stops at that point, and anything typed
afterwards won't be saved.

Every document on a page shares a single connection to Reverb. It's separate
from your own Echo instance though, which means a page that already uses
Echo will have two connections for now.

And if you want to go a level lower, `createLaravelConsumer` gives you a
consumer you can use with yrby-client's own API.

### 6. Run it

```sh
laravel dev            # the app             (or: cargo run)
laravel reverb:start   # Reverb, in another terminal (or: cargo run -- reverb:start)
```

## Who can edit, and who can read

Opening a document goes through the document's route, and so does every
change to it. That means each request is checked against your session,
Laravel's CSRF protection and your policy. Guests get a `401`, anyone the
policy rejects gets a `403`, and a post that doesn't exist is a `404`.

Because it's checked on every change, access can be taken away in the middle
of a session. If someone is removed from the team while they have the page
open, the next thing they type is refused with a `403`, and it isn't saved
or sent to anyone else.

Reading works off the same policy. Changes are broadcast on a private Reverb
channel, and the only way to join that channel is with a signature from the
document's route.

In my testing, checking on every change added about a millisecond. That
covers the session, user and post lookups, using database sessions on both
Postgres and SQLite.

### Which documents a model has

By default the route will accept any document name made of letters, digits,
`_` and `-`, which means anyone who can edit a post can also start a new
document on it. If you'd rather limit a model to a fixed list, declare it:

```rust
impl Collaborative for Post {
    const DOCUMENTS: &'static [DocumentOptions] =
        &[DocumentOptions::new("body"), DocumentOptions::new("summary")];
}
```

After that any other name gets a `404`, and a typo like
`post.document("bdoy")` becomes an error rather than quietly creating a new,
empty document.

### A document with its own URL or rule

`route.document` registers a single document at a URL you pick, with its own
policy method:

```rust
route.documents(PostPolicy::edit);
route.document("/posts/{post}/review-notes", "review_notes", PostPolicy::review);
```

Once a document has a route of its own the shared route will return a `404`
for it, because otherwise the shared route would be a way around your
stricter rule.

### Writing the route yourself

Both helpers are really just shorthand for a handler like the one below. You
can write it yourself if you need more than one check, or a user from a
different guard:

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
> change the document, so make sure you authorize before calling it.

If the model also has `route.documents`, you'll want to list the model's
documents (like in the section above) and leave this one off the list,
otherwise the shared route will serve it too.

### A document that doesn't belong to a record

Not every document belongs to a model. `yrby_laravel::document(key)` gives
you a document by a key you choose, which is handy for a shared pad, or a
document per room. Other than that it works the same as a record's document:

```rust
route.post("/pad", |request: Request| async move {
    yrby_laravel::document("pad").sync(&request).await
});
```

## A record's documents

A document's key is made up of its record's morph name, id and attribute, so
the body of post 42 is `post/42/body`. Those same three values are also
stored in `y_documents` as `record_type`, `record_id` and `name`, which
happen to be the columns Laravel's polymorphic relationships expect.

That means you can set up a relationship between a record and its documents.
Laravel needs to know which models can be the parent, so you define a small
model of your own over yrby's table:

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

/// A row in yrby's `y_documents` table.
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

The model has no column for a document's contents, which keeps loading the
relationship from pulling in every snapshot. When you want the contents, use
`post.document("body")` (covered in the next section).

There are a couple of limitations to know about. Deleting a record doesn't
delete its documents - you'll need to call `post.document("body").forget()`
yourself when you delete one. Record keys also have to be integers for now.

## Editing from the server

You can call `post.document("body")` from anywhere in your app (a handler, a
job, a command) without injecting anything:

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

`edit` hands your closure the current document, and whatever you change
inside it gets stored and sent to every open editor, the same as if it had
come from a browser.

Here's everything you can do with the handle:

| On `post.document("body")` | What it does |
|---|---|
| `.sync(&request)` | Answers the editor's request. This is what the document's route returns. |
| `.edit(\|doc\| ...)` | Changes the document, stores the change and sends it to every open editor. Returns the change, or `None` if the closure wrote nothing. |
| `.to_html(&renderer)`, `.to_text(&renderer)` | The document as HTML or plain text. See the next section. |
| `.y_doc()` | The document as a `yrs::Doc`, built from the database on each call. Empty if nothing has been written. |
| `.state()` | The same contents as one Yjs update, or `None`. |
| `.append(&update)` | Stores a Yjs update you already have, such as an import. It isn't broadcast. Editors get it the next time they sync. |
| `.row()` | The document's row: its key and the record it belongs to. |
| `.forget()` | Deletes the document and every change stored for it. |
| `.key()`, `.channel()` | Its key (`post/42/body`) and its Reverb channel. |
| `.path()` | Where `route.documents` serves it (`/yrby/post/42/body`). Passing the document to a view or as a prop gives the page the same string. |

A few things that are useful to know when working with it:

- Getting the handle doesn't touch the database. The queries happen when you
  call one of its methods.
- You need `use yrby_laravel::Collaborative;` in scope to call
  `.document(...)`.
- Use `yrby_laravel::yrs` for the Yjs types. That way you're always on the
  same version of `yrs` as the package.
- What's inside the document depends on your editor. Tiptap and ProseMirror
  keep their content in an XML fragment, while a textarea binding uses a
  `Y.Text`.
- None of these methods check permissions, since they're meant for code
  that's already authorized.

## Rendering without an editor

You can also render a document to HTML on the server, say for a public page
or an email, and you don't need Node or a headless browser to do it:

```rust
use yrby_laravel::{Collaborative, ProseMirror};

let tiptap = ProseMirror::tiptap();
let html = post.document("body").to_html(&tiptap).await?.unwrap_or_default();
```

If you need more than one rendering of the same document, load it once and
hand it to the renderer:

```rust
let doc = post.document("body").y_doc().await?;
let html = tiptap.to_html(&doc).unwrap_or_default();
let text = tiptap.to_text(&doc).unwrap_or_default();
```

| Your editor | Renderer | What `to_html` gives |
|---|---|---|
| Tiptap | `ProseMirror::tiptap()` | The same HTML as the editor's `getHTML()` |
| Another ProseMirror editor | `ProseMirror::new()` | Core ProseMirror nodes and marks |
| A Lexical editor | `Lexical::new()` | Core Lexical nodes. Custom nodes need rules |

- `to_text` returns plain text with one line per block, which works well for
  search or previews.
- Both return `None` if the document is empty, or if it was written by a
  different kind of editor.
- They read the editor's default root, which is `"default"` for Tiptap and
  `"root"` for Lexical. If yours is somewhere else,
  `to_html_in(&doc, "content")` reads a different one.
- Text and attribute values are escaped, so you can print the result as
  markup in a view (`{{ body | safe }}`).
- You can build a renderer once and reuse it, since cloning one is cheap and
  they're safe to share.

If you have custom node types they'll need a rule, otherwise they render as
plain text. `tiptap.unknown_types(&doc)` will tell you which types in a
document don't have one yet.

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

The demo's `/posts/{post}/read` page is rendered this way. The renderers
themselves are separate crates,
[`prosemirror-yjs-html`](https://crates.io/crates/prosemirror-yjs-html) and
[`lexical-yjs-html`](https://crates.io/crates/lexical-yjs-html). They're the
same ones behind `Y::Tiptap` and `Y::Lexical` in yrby's Ruby gem, and their
READMEs go into a lot more detail on rules.

## Encryption at rest

Encryption is turned on per attribute, on the model:

```rust
// src/models.rs
use yrby_laravel::{Collaborative, DocumentOptions};

impl Collaborative for Post {
    const DOCUMENTS: &'static [DocumentOptions] = &[DocumentOptions::new("body").encrypted()];
}
```

From then on, the updates and snapshots for that document are encrypted with
Laravel's own encrypter, which means your `APP_KEY` and `APP_CIPHER`. Key
rotation works the way it does in the rest of Laravel, with keys in
`APP_PREVIOUS_KEYS` still able to decrypt older documents.

Keyed documents don't have a model to declare it on, so you call
`.encrypted()` wherever the document is used instead:

```rust
yrby_laravel::document("pad").encrypted().sync(&request).await
```

Some things to know before you turn it on:

- You can turn it on or off whenever you like. Existing documents stay
  readable either way, and each one gets rewritten under the current setting
  the next time it compacts.
- An encrypted value is tied to its document. If you copy a row onto a
  different document it won't decrypt.
- The state vector is left unencrypted. It only holds client ids and
  counters (no content), and leaving it plain means someone can join without
  anything having to be decrypted.
- Encrypted values come out about 2.4 times the size (that's what I got for
  a 48 KB update), because Laravel's encrypter works on strings.
- This only covers what's in the database. Changes still go through Reverb
  unencrypted, so you'll want TLS there.

## An insert-only log on Postgres

When a document compacts, the changes it merged are deleted, and on Postgres
a deleted row stays on disk until autovacuum clears it. Most of the time
that's fine. But a long-running transaction anywhere in the database, such
as a report or a backup, stops autovacuum from clearing anything deleted
after it began, and `y_document_updates` then grows for as long as that
transaction stays open.

On Postgres 13 or later you can keep the table as an insert-only log
instead. Add a migration of your own that calls `install`:

```rust
// database/migrations/2026_12_10_000000_insert_only_y_document_updates.rs
use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    yrby_laravel::insert_only_log::install(tx).await
}
```

The migration rebuilds the table as two partitions, keeps the rows that are
in it, and from then on records the transaction that wrote each row. A
compaction no longer deletes anything. It records which rows it read, as the
Postgres snapshot it read them under, and reads skip the rows that snapshot
saw. A change whose transaction was still open isn't in the snapshot, so it
stays until the next compaction.

Every 4,096 changes the log rotates. The rows in the older partition that
haven't been merged yet are copied into the current one, and the older one
is truncated, which leaves no dead rows behind. A rotation waits at most 50
milliseconds for the older partition, and if it's still busy the rotation
is left for a later change. You can also rotate from a scheduled job:

```rust
yrby_laravel::insert_only_log::rotate().await?;
```

Some things to know before you turn it on:

- Restart the app after the migration, as a deploy normally does. The store
  looks at the table once and remembers what it found. A process that
  started before the migration keeps deleting what it merges, which the log
  allows.
- On any other database `install` does nothing, so an app that also runs on
  SQLite can keep the migration.
- The log tracks rows by transaction id, and those belong to one Postgres
  cluster. After the database moves to another one (a dump and restore or a
  logical replication cutover, for example), compactions and rotations fail
  with `insert_only_log::OtherCluster` until a migration calls
  `insert_only_log::adopt(tx)`. Documents still load and save in the
  meantime, they just stop compacting. A physical replica or a failover is
  the same cluster, and needs nothing.
- Compactions and rotations need `READ COMMITTED`, which is Postgres's
  default, and refuse to run in a transaction with another isolation level.
- A compaction never counts rows written by its own transaction as merged.
  So in tests that use `refresh_database`, where a whole test is one
  transaction, documents read as they should but their tails only grow.
- A change stored inside a `db::transaction` of yours doesn't rotate the
  log, because the lock would be held until your transaction ends.
- `insert_only_log::uninstall(tx)`, from a later migration, goes back to
  the plain table.

## Settings

| Setting | Where | Default | What it does |
|---|---|---|---|
| `DocumentOptions::encrypted()` | the model | off | Encrypt one attribute's document at rest. See above. |
| `YRBY_COMPACT_EVERY` | `.env` | `64` | The fewest changes a document collects before they're merged into its snapshot. |
| `YRBY_COMPACT_PERCENT` | `.env` | `10` | How large those changes have to be before they're merged, as a percentage of the snapshot. `0` merges every `YRBY_COMPACT_EVERY` changes whatever the document's size. |
| `YRBY_COMPACT_AT_MOST` | `.env` | `1024` | The most changes a document collects before they're merged whatever their size. |
| `YRBY_ROTATE_LOG_EVERY` | `.env` | `4096` | With the [insert-only log](#an-insert-only-log-on-postgres), how many changes go by between rotations. `0` leaves rotation to `insert_only_log::rotate`. |
| `YRBY_ROTATE_LOCK_TIMEOUT` | `.env` | `50` | With the insert-only log, how many milliseconds a rotation waits for the older partition. |
| `YRBY_REVERB_URL` | `.env` | none | The URL browsers use for Reverb, if it's different from the one your app uses. For example behind a proxy or under a path, like `https://example.com/reverb`. |
| `onRefused` | `openDocument` | none | Called with the HTTP status when the app refuses a request for the document. |
| `headers` | `openDocument` | none | Extra headers on the requests to the document's route. |
| `fetch` | `openDocument` | the browser's | A `fetch` of your own, for a route on another origin or a client that isn't a browser. |
| `connect` | `openDocument` | a Laravel Echo | Build the connection to Reverb yourself, from the address the route reports. |

`useDocument` takes the same options as `openDocument` except for
`onRefused`, which it turns into the `refused` value it returns.

The three compaction settings work together. Merging changes into the
snapshot rewrites the whole snapshot, so doing it every 64 changes gets more
expensive as a document grows. With the defaults, a document waits until its
unmerged changes add up to a tenth of its snapshot's size, which keeps what
gets rewritten in proportion to what was written. A small document still
merges every 64 changes or so, and no document goes more than 1,024 changes
without merging, since everyone who joins reads the unmerged ones.

## Coming from yrby's Rails gem

If you already know yrby-rails, here's how its API maps over:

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
| `rails generate yrby:insert_only_log` | `insert_only_log::install(tx)` in [a migration of your own](#an-insert-only-log-on-postgres) |
| `Y::Document.rotate_log!`, `Y::Document.adopt_log!` | `insert_only_log::rotate()`, `insert_only_log::adopt(tx)` |
| `has_collaborative_document :body, channel: "..."` | Not here: [write the route yourself](#writing-the-route-yourself) |
| Any record key, through GlobalID | Integer keys only |

## Example apps

There are three example apps in the repository:

- [`examples/minimal`](examples/minimal) is the smallest thing that works.
  It has one model, one page and no sign-in, in about 90 lines of Rust and
  JavaScript.
- [`examples/live`](examples/live) is the app behind
  [yrby.dev/laravel](https://yrby.dev/laravel). It has no sign-in. Each
  visitor gets their own room, and it's rate limited.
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
another (the password for everyone is `password`), then open "Team notes" in
both. `mallory@example.com` is on a different team and gets a 403 for that
post.

Some things to try while you're in there:

- "Add a note from the server" has the app write a paragraph into the post
  using `post.document("body").edit`, and it shows up in every open editor.
- `/posts/1/react` and `/posts/1/vue` are the same post as React and Vue
  components using `useDocument`. The main page uses the `<yrby-document>`
  tag.
- `/posts/1/read` is the post rendered to HTML and plain text on the server.
- To see the check on every change in action, move Grace to another team
  while she has the page open
  (`UPDATE users SET team_id = 2 WHERE email = 'grace@example.com'`). The
  next thing she types is refused, and her page tells her so.

The GIF at the top was recorded from this app, with `npm run record` in
`js/`.

## Tests

Most of the testing is end to end, against the example apps.

`npm run e2e:browser` drives the demo in Chromium using Playwright, and
checks that:

- guests get sent to log in, and land back on the post afterwards
- two people see each other's typing, cursors and names
- an `edit` from the server shows up in both editors
- the tag, React and Vue pages all sync with each other, and the React and
  Vue pages keep syncing after a remount
- removing the tag removes the editor
- the server-rendered HTML matches Tiptap's own, including task lists and
  highlights
- a reload brings the document back from the database
- someone removed from the team mid-session has their next change refused
- someone on another team can't load the page or the document

`npm run e2e:live` runs the live demo the way it's deployed, which is behind
a proxy with the app and Reverb under paths of a single origin. It checks
that a visitor gets a room, that two windows can edit it, that no cookies
get set, and that idle rooms are deleted and oversized ones are refused.

`npm run e2e` uses Node clients instead of browsers. It covers catching up
after a disconnect, large pastes and compaction, and it also checks access,
making sure guests, members of other teams, requests without a CSRF token
and people who just left the team are all refused.

`cargo test` covers the crate by itself on all four databases. That's what
the routes respond with, which document names are allowed, the
`yrby_document` tag, Reverb's channel signatures, server edits, rendering,
encryption, compaction and storage. On Postgres it also covers the
insert-only log, in `tests/insert_only_log.rs`. Those tests hold
transactions open on connections of their own, so each one creates a
database and drops it again.

`npm run soak` is the long one, and it isn't part of CI. It puts a few dozen
clients on two documents for minutes at a time, typing, deleting, pasting,
dropping offline and coming back, and leaving and being replaced, while the
server edits the same documents. At the end everyone has to agree with each
other and with what's in the database, and it reports latency and the app's
memory along the way. The settings are at the top of `js/e2e/soak.mjs`.

CI runs the end-to-end suites on SQLite and Postgres, and the Node suite on
MySQL and MariaDB as well. So far I've only tested in Chromium, and only on
`localhost` over plain HTTP.

## How it works

Reverb speaks the Pusher protocol, and in that protocol the server never
sees what a client sends over its socket. That rules out sending changes
over the WebSocket, so the browser sends them over HTTP instead and your app
broadcasts them through Reverb.

Everything goes through the document's route, as one of three operations:

- `{"op": "open"}` returns the document's private channel, the server's half
  of the sync handshake, and your Reverb server's address and public key.
  The page uses those to connect to Reverb.
- `{"op": "subscribe", "socket_id": ...}` signs the socket's subscription to
  the channel, the same way `/broadcasting/auth` does for your own channels.
  Reverb won't let a socket into a private channel without it.
- `{"op": "message", "data": ...}` stores a change, broadcasts it to
  everyone but the sender, and then acknowledges it.

Checking authorization on every request is how Laravel normally does things
anyway. Livewire, for example, re-runs a page's `auth` and `can:` middleware
on every update. yrby's Rails engine uses signed grants instead, because its
changes travel over a long-lived socket where there's no new request to
check.

For storage there are two tables, `y_documents` and `y_document_updates`,
laid out the same way as in yrby's Rails engine.

If you want to dig into the Rust code,
[docs/internals.md](docs/internals.md) walks through the provider, the
store-relay-ack order, compaction and the Reverb relay.

## Development

You'll need Rust 1.99, which is pinned in `rust-toolchain.toml`. The crate
also needs a database driver feature to build by itself:

```sh
cargo test --features sqlite
YRBY_TEST_DATABASE_URL=postgres://user@localhost/db cargo test --features postgres
YRBY_TEST_DATABASE_URL=mysql://root@localhost/db cargo test --features mysql    # or mariadb://

cd js && npm install && npm run build
npm run e2e                    # Node clients against examples/demo, on SQLite
npm run e2e:browser            # real browser pages (npx playwright install chromium)
E2E_DB=postgres npm run e2e    # either one on Postgres at PG_URL
E2E_DB=mysql npm run e2e       # or on MySQL at MYSQL_URL (E2E_DB=mariadb for MariaDB)
E2E_DB=postgres E2E_INSERT_ONLY_LOG=1 npm run e2e    # Postgres with the insert-only log (the soak takes it too)
LATENCY=1 npm run e2e          # also time keystrokes between two clients
E2E_RELEASE=1 npm run soak     # a few minutes under load, with an optimized build
```

## Not done yet

- Losing access doesn't stop someone from reading right away. Their next
  change is refused, but they'll keep receiving other people's changes until
  their socket reconnects or they try to write, because Reverb only checks
  the channel when someone subscribes.
- There's no recovery yet once a page has been refused. After a `401` or
  `419` the person has to sign in and reload, and anything they typed after
  the refusal is lost.
- I've only tried session sign-in. The route can use any of Laravel's
  authentication, so a mobile app with tokens should work, but I haven't
  tested it.
- If you use yrby-client directly through `createLaravelConsumer`, someone
  who joins late can wait up to 15 seconds to see who's already there.
  `openDocument` works around that until
  [jpcamara/yrby#147](https://github.com/jpcamara/yrby/pull/147) is
  released.
- Reverb in production is untested. `reverb:start` is a single process, and
  Laravel's docs recommend managed Reverb on Laravel Cloud for production.
  yrby.dev runs `reverb:start` behind a proxy, which is fine for a demo.
- A page that already uses Echo for other things ends up with two
  connections to Reverb.

## License

MIT
