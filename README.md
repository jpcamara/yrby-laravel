# yrby-laravel

Collaborative editing for [Laravel Rust](https://laravel.com/rust), built on
[yrby](https://github.com/jpcamara/yrby). Several people type in the same
[Yjs](https://yjs.dev) document and see each other's changes and cursors as
they go. Every change is saved to your app's database before anyone else
sees it, and Reverb carries it to the other editors.

![Two people editing a post together: Ada writes while Grace adds a task list, and the server adds a note](docs/editor.gif)

> [!WARNING]
> yrby-laravel is currently in beta. Releases before 1.0 may include breaking changes to APIs and configuration.

Once it's installed, making a model collaborative takes two lines on the
server and one in the page:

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

A document is just a route in your app, and you protect it the way you'd
protect any other route: with the session and a policy. The policy runs on
every change, so you don't issue tokens, register channels or set up Echo.
If your pages are templates and not React or Vue, there's a tag for that:
`{{ yrby_document(body) }}`.

You can try it at [yrby.dev/laravel](https://yrby.dev/laravel). That page is
served by a Laravel Rust app using this package.

It isn't on crates.io or npm yet. Until it is, it installs from this
repository and takes `yrby-core` from
[yrby's](https://github.com/jpcamara/yrby).

## Getting started

The code below comes from [`examples/demo`](examples/demo), the app in the
GIF: people sign in, and everyone on a post's team edits its body together.
CI runs it end to end in real browsers.

### 1. Add the crate

Add `yrby-laravel` to `Cargo.toml`, and add the `reverb` feature to
`laravel-rust` if you don't have it yet. PostgreSQL, MySQL, MariaDB and
SQLite all work.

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

These are Reverb's settings, and yrby doesn't need any of its own. For local
development any values will do, as long as your app and `reverb:start` read
the same ones. `reverb:start` won't run until all three `REVERB_APP_*`
values are set.

If you skip this step, a document still opens and saves for one person, and
the browser console tells you its changes aren't reaching anyone else.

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

The provider adds the `Yrby` service and a migration for two tables,
`y_documents` and `y_document_updates`. That's all the app-wide setup.

### 4. Make a model collaborative

Tell yrby the model has documents, and write the policy that says who may
edit them. In the demo, everyone on a post's team can:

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

Then add one route for the model, and name that policy method:

```rust
// src/routes/web.rs in a new app
use yrby_laravel::DocumentRoutes;

pub fn routes(route: &mut Router) {
    route.documents(PostPolicy::edit);
}
```

That registers `POST /yrby/post/{post}/{document_name}`, so the body of post
42 lives at `/yrby/post/42/body`. The browser opens the document there,
sends every change there, and asks there for permission to listen for other
people's changes. The model and the user type come from the policy method,
which is why the line names neither.

You never write that URL yourself. Pass `post.document("body")` to the page
and it arrives as the URL (step 5).

One route covers every document the model has. If posts need a summary too,
open `/yrby/post/42/summary` from a page and it exists. A second model costs
the same two lines: its `impl Collaborative` and its `route.documents`.

`route.documents` returns the route, so you can add middleware or a name to
it like any other. [Who can edit, and who can read](#who-can-edit-and-who-can-read)
covers what the route checks and how to tighten it.

### 5. Put an editor on the page

The browser package isn't on npm yet, so for now you build a tarball from
this repository and install that, with
[yrby-client](https://www.npmjs.com/package/yrby-client) beside it:

```sh
git clone https://github.com/jpcamara/yrby-laravel
(cd yrby-laravel/js && npm install && npm run build && npm pack)

# in your app
npm install ../yrby-laravel/js/yrby-laravel-0.0.1.tgz yrby-client
```

Install the tarball, not the folder. A linked folder pulls a second copy of
Yjs into your bundle, and the editors stop syncing ("Yjs was already
imported").

It brings `laravel-echo` and `pusher-js` along, but you don't set either one
up. The document's route tells the page where your Reverb server is, and the
package connects to it.

#### React

`laravel new` gives you Inertia and React, so most apps start here. Pass the
document to the page as a prop. It arrives as its URL, which is what
`useDocument` wants:

```rust
// the page's handler
inertia::render("Post", props! { body => post.document("body"), user_name => &user.name })
```

`useDocument` works like Echo's `useEcho`. It opens the document when the
component mounts and closes it when the component unmounts. In between, it
sends each change to the route and shares this person's name and cursor
with everyone else. What you get back is a Yjs document, so any editor with
a Yjs binding will work. Here's a [Tiptap](https://tiptap.dev) editor with a
toolbar, task lists and highlights:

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

The yrby parts are `document`, `refused` and `user`:

- `document` is null until the document has caught up with the server. The
  wait matters: an editor mounted too early adds its own empty first
  paragraph on top of the stored one.
- `refused` is the HTTP status if the app turned the document down (`401`
  signed out, `403` not allowed, `419` session expired), and `null`
  otherwise.
- `user` is who this person is, for everyone else's carets.

The demo's `/posts/1/react` page is this component in plain JSX. The hook has also been
tried in an app made from Laravel's own skeleton
([laravel/rust](https://github.com/laravel/rust)): with the steps above and
one page component, two people edited a post together in real browsers and
got the text back from the database after a reload.

#### Vue

The handler is the same and so is the hook, imported from
`yrby-laravel/vue`:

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

`document` and `refused` are refs here. Pass the URL as a getter
(`() => props.body`) and the document reopens when the prop changes; a plain
string or a ref works too.

`document` is a shallow ref on purpose. A Yjs document breaks if Vue wraps
it in a proxy, so keep it out of `reactive()` and `ref()`. You need Vue 3.3
or later.

#### Templates

A template page has no component to call a hook from, so it gets a tag.
Pass the document to the view, and `yrby_document` writes the tag where the
editor should go:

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

That renders `<yrby-document src="/yrby/post/42/body" user="...">`. `user`
is who this person is, for everyone else's carets; leave it out and people
show up as anonymous. Anything else you pass becomes an attribute, so
`yrby_document(body, id="editor", class="prose")` works.

Then import the element once and attach your editor in a single listener.
It fires for every `<yrby-document>` in the app, whatever the model:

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

Both events bubble, so one listener on `document` also covers elements added
to the page later. The element stays `inert` until its document has synced,
so nobody types into an editor that isn't showing the saved text yet. Custom
elements are inline by default, so give it `display: block` in your
stylesheet. If you've used yrby's Rails client, it's the same element, with
`src` where Rails has a signed `grant`.

The demo's post page is a fuller version of this, with a full toolbar:
[`examples/demo/resources/js/editor.js`](examples/demo/resources/js/editor.js).

Two cases need a little more:

- For a route you wrote yourself, pass its URL as a string.
  `data! { body => "/pad" }` works with the same `yrby_document(body)`. You
  need this for a document with a key of its own
  (`yrby_laravel::document("pad")`), which has no URL to give and says so if
  you pass it, and for a record's document you serve from `route.document`
  or your own handler.
- The helper needs MiniJinja, which a Laravel Rust app has unless you turned
  it off. If you did, use `yrby-laravel` with `default-features = false` and
  write the tag yourself: `<yrby-document src="{{ body }}">`.

#### Without a hook or a tag

`openDocument` is what the hooks and the tag call. Use it directly if you'd
rather wire things up yourself:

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

The requests are ordinary same-origin requests, so the browser sends the
session cookie along. The package adds Laravel's CSRF token for you, from
the `XSRF-TOKEN` cookie or, failing that, a `csrf-token` meta tag.

When the app refuses a request, `onRefused(status)` is called: `401` for
someone signed out, `403` for someone no longer allowed, `419` when the
page's session has expired. The document stops syncing, and anything typed
after that stays in the page only.

Every document on a page shares one connection to Reverb, and it's the
package's own. If your page also uses Echo for something else, that's a
second connection.

The package is a thin layer over
[yrby-client](https://www.npmjs.com/package/yrby-client).
`createLaravelConsumer` is the piece underneath, if you want yrby-client's
own API.

### 6. Run it

```sh
laravel dev            # the app             (or: cargo run)
laravel reverb:start   # Reverb, in another terminal (or: cargo run -- reverb:start)
```

## Who can edit, and who can read

Opening a document and every change after it go through the route, so each
one meets the session, Laravel's CSRF protection and your policy. A guest
gets a `401`, someone the policy turns down gets a `403`, and a post that
doesn't exist is a `404`.

Because the check runs on every change, losing access takes effect on the
next one. If someone is taken off the team while their page is open, their
next keystroke is refused: it isn't stored, and nobody else receives it.

Reading goes through the same route. A document's changes go out on a
private Reverb channel, and a browser can only join it with a signature from
this route. That's why there's no channel for you to register, and why the
policy that decides who can write also decides who can read.

The check costs about a millisecond per change. That's what the session,
user and post lookups added when measured in a browser, with sessions kept
in the database, on both Postgres and SQLite.

### Which documents a model has

By default, a model's route serves any name made of letters, digits, `_` and
`-`, so whoever may edit a post may start a new document on it. To pin the
list down, declare it:

```rust
impl Collaborative for Post {
    const DOCUMENTS: &'static [DocumentOptions] =
        &[DocumentOptions::new("body"), DocumentOptions::new("summary")];
}
```

Now the route answers `404` for any other name, and
`post.document("bdoy")` is an error when it's used, where before it would
have quietly become a second, empty document.

### A document with its own URL or rule

`route.document` does the same job for one document, at a URL you choose:

```rust
route.documents(PostPolicy::edit);
route.document("/posts/{post}/review-notes", "review_notes", PostPolicy::review);
```

A document with a route of its own is only served there. The model's shared
route answers `404` for it, so nobody can get around the stricter rule.

### When one policy method isn't enough

Both helpers are shorthand for a handler you can write yourself. Do that
when a route needs more than one check, or a user from another guard:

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

`sync` doesn't check anything. Whoever reaches it can read and change the
document, so always authorize first. The shared route doesn't know about
your handler either: if the model also has `route.documents`, list the
model's documents and leave this one off the list.

### A document that doesn't belong to a record

`yrby_laravel::document(key)` is a document under a key you choose, like one
shared pad or a document per room. It can do everything a record's document
can:

```rust
route.post("/pad", |request: Request| async move {
    yrby_laravel::document("pad").sync(&request).await
});
```

## A record's documents

Each document is named after its record: the model's morph name, its id and
the attribute, so `post/42/body`. yrby also stores those three in
`y_documents` as `record_type`, `record_id` and `name`, which are the
columns Laravel's polymorphic relationships use. That means you can relate
records to their documents like anything else. Laravel needs to know which
models can be the parent, and only your app knows that, so you declare a
small model over yrby's table:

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
documents. The model leaves the contents out on purpose, so loading the
relationship doesn't pull every snapshot along with it. To read a document's
contents, use `post.document("body")`, which the next section covers.

When you delete a record, call `post.document("body").forget()` to delete
its document and the changes stored for it. And for now, a record's key has
to be an integer.

## Editing from the server

`post.document("body")` is the post's body anywhere in your app: a handler,
a job, a command. It's the same idea as `Post::search` on a searchable
model, and there's nothing to inject.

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

`edit` changes the document the way a browser would. Your closure gets the
current document, yrby stores whatever it changed, and every open editor
receives it.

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

A few things to know:

- Getting the handle doesn't touch the database. Each method goes there
  when you call it.
- Bring the trait into scope with `use yrby_laravel::Collaborative;`
  wherever you call `.document(...)`.
- Use `yrby_laravel::yrs` for the document's types. It's the `yrs` this
  package was built with, so the two versions can't drift apart.
- What goes in the document depends on your editor. Tiptap and ProseMirror
  keep an XML fragment; a plain textarea binding keeps a `Y.Text`.
- None of these methods check who's asking. They're for code that is
  already allowed.

## Rendering without an editor

Sooner or later you need the document as HTML, for a public page, an email
or a feed. The server can render it on its own, without Node or a headless
browser:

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
| Tiptap | `ProseMirror::tiptap()` | The same HTML as the editor's own `getHTML()` |
| Another ProseMirror editor | `ProseMirror::new()` | Core ProseMirror nodes and marks |
| A Lexical editor | `Lexical::new()` | Core Lexical nodes. Your editor's own nodes need rules |

- `to_text` gives you the document as plain text, one line per block, for
  search or a preview.
- Both return `None` for a document nobody has written in yet, and for one
  written by the other kind of editor.
- They read the editor's default root: `"default"` for Tiptap, `"root"` for
  Lexical. Use `to_html_in(&doc, "content")` to read another.
- The output is markup. The renderer escapes the document's text and
  attribute values, so a view prints it as it is (`{{ body | safe }}`).
- Build a renderer once and reuse it. It's cheap to clone and safe to share
  between requests.

Your own node types need a rule. Without one they render as their text,
with no markup of their own. `tiptap.unknown_types(&doc)` lists the types a
document uses that nothing covers.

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
[`lexical-yjs-html`](https://crates.io/crates/lexical-yjs-html), and their
READMEs cover rules in full.

## Encryption at rest

Turn it on per attribute, on the model:

```rust
// src/models.rs
use yrby_laravel::{Collaborative, DocumentOptions};

impl Collaborative for Post {
    const DOCUMENTS: &'static [DocumentOptions] = &[DocumentOptions::new("body").encrypted()];
}
```

From then on, every update and snapshot yrby writes for a post's body is
encrypted with Laravel's own encrypter, whether it came from a browser or
from `edit`. That means your `APP_KEY` and `APP_CIPHER`, and after you
rotate keys, the old ones in `APP_PREVIOUS_KEYS` still read what they wrote.
Other attributes and other models aren't affected.

A document with a key of its own has no model to declare it on, so say it
wherever the document is written: in its route, and in any job that edits
it.

```rust
yrby_laravel::document("pad").encrypted().sync(&request).await
```

Before you turn it on:

- You can switch it on or off at any time. Encrypted values are marked, so
  existing documents stay readable either way, and a document's next
  compaction rewrites its snapshot under the current setting and key.
- A value is tied to its document. Copy a row onto another document and it
  won't decrypt.
- The state vector stays plain. It holds client ids and counters but no
  content, and it's what lets someone join without anything being
  decrypted.
- It costs space. Laravel's encrypter works on strings, so an encrypted
  value is about 2.4 times the size of the plain one (measured on a 48 KB
  update).
- This protects the database, not the wire. Presence isn't stored at all,
  and changes still cross Reverb as they did before, so use TLS.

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

`useDocument` takes the same options except `onRefused`, which it turns into
the `refused` value it returns.

## Coming from yrby's Rails gem

The same things, the Laravel way:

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

There are three:

- [`examples/minimal`](examples/minimal) is the smallest thing that works:
  one model, one page, no sign-in, about 90 lines of Rust and JavaScript.
- [`examples/live`](examples/live) is the app behind
  [yrby.dev/laravel](https://yrby.dev/laravel). It's open to anyone, gives
  each visitor a room, and has limits where sign-in would be.
- [`examples/demo`](examples/demo) is the one in the GIF, with sign-in, a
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
another (the password is `password`), and open "Team notes" in both.
`mallory@example.com` is on another team and gets a 403 for that post.

Worth trying:

- "Add a note from the server" has the app itself write a paragraph into the
  post, with `post.document("body").edit`. It shows up in every open editor.
- `/posts/1/react` and `/posts/1/vue` are the same post as a React and a Vue
  component using `useDocument`. The main page uses the `<yrby-document>`
  tag.
- "Read" (`/posts/1/read`) is the post rendered on the server to HTML and
  plain text, with no editor and no JavaScript.
- To watch the check on every change, move Grace to the other team while
  her page is open
  (`UPDATE users SET team_id = 2 WHERE email = 'grace@example.com'`). Her
  next keystroke is refused and her page says so.

The GIF at the top is recorded from this app: `npm run record` in `js/`.

## Tests

In real browsers (`npm run e2e:browser`, Chromium through Playwright), the
demo is checked for:

- a guest being sent to the login page, and landing on the post after
  signing in;
- two people seeing each other's typing, carets and names;
- a change the server makes with `edit` appearing in both editors;
- the tag page, the React page and the Vue page syncing with each other,
  and the React and Vue ones still syncing after a remount;
- the editor going away when its tag is taken out of the page;
- the server-rendered page having exactly the HTML the Tiptap editor gives,
  task lists and highlights included, and its plain text;
- a reload bringing the document back from the database;
- someone taken off the team mid-session having their next keystroke
  refused, their page saying so, and nobody else receiving it;
- someone on another team being refused both the page and the document.

The live demo (`npm run e2e:live`) runs behind a proxy that serves the app
and Reverb under paths of one origin, the way it's deployed: a visit gets a
room, two windows edit it together, the app sets no cookies, idle rooms are
deleted and a room over its size limit is refused.

From Node clients (`npm run e2e`): catching up after a disconnect, large
pastes, compaction, and who may open a post's document or join its channel
(not a guest, not another team's member, not a request without Laravel's
CSRF token, and not someone who has just left the team). It also checks
that a document is bound to its post, and that the app's polymorphic
relationship finds it.

The Rust tests (`cargo test`) cover the package on its own, on all four
databases: what `route.documents` and `route.document` answer a guest,
someone the policy refuses and someone it allows; which names a model's
route serves; the tag `yrby_document` writes; the channel signature Reverb
expects; server edits; rendering to HTML and text; encryption on one model
beside one without it, and on a keyed document; compaction; and the storage
rules.

CI runs the end-to-end tests on SQLite and Postgres, and the Node one on
MySQL and MariaDB too, using the built binary's own `migrate`, `db:seed`
and `reverb:start`. Sessions are kept in the database in these runs. Only
Chromium has been tried, and only on `localhost` over plain HTTP.

## How it works

Reverb speaks the Pusher protocol, and in that protocol the server never
sees what a client sends over its socket. So the browser sends its changes
over HTTP, and your app relays them through Reverb. Every request goes to
the document's route, after your authorization:

- `{"op": "open"}` answers with the document's private channel, the server's
  side of the sync handshake, and where your Reverb server is (its address
  and public key, from settings your app already has). The page connects
  with that, which is why it needs no Echo setup.
- `{"op": "subscribe", "socket_id": ...}` signs that socket's subscription
  to the channel, the way Laravel's `/broadcasting/auth` does for a channel
  in your own list. Reverb only lets a socket into a private channel with a
  signature like that, so this route is the only way in.
- `{"op": "message", "data": ...}` stores a change, broadcasts it to
  everyone except the tab that sent it, and answers with an acknowledgment.

This is how Laravel apps usually authorize: on each request, not with a
token handed out in advance. Livewire does the same thing, re-running a
page's `auth` and `can:` middleware on every later request so that someone
who loses permission is stopped. yrby's Rails engine uses signed grants
because its changes travel over a long-lived socket, where there's no fresh
request to check. Here, every change already is one.

Documents live in two tables, `y_documents` and `y_document_updates`, laid
out like the ones in yrby's Rails engine.

[docs/internals.md](docs/internals.md) walks through the Rust code: the
provider, the engine's store-relay-ack order, compaction, and the Reverb
relay.

## Development

You need Rust 1.99 (pinned in `rust-toolchain.toml`). The crate needs a
database driver feature to build on its own:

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

- Cutting off someone's reading right away. Their writing stops on the next
  change, but someone who loses access keeps receiving other people's
  changes until their socket reconnects or they try to write, because Reverb
  only checks the channel when someone subscribes.
- Recovering a page the app has refused. After a `401` or `419` the person
  has to sign in and reload, and whatever they typed after the refusal is
  lost.
- Clients without a session cookie, such as a mobile app. The route can use
  any authentication Laravel has, but only session sign-in has been tried.
- Someone who joins late can wait up to 15 seconds to see who's already
  there, because the published yrby-client doesn't answer a new peer's
  presence yet ([jpcamara/yrby#147](https://github.com/jpcamara/yrby/pull/147)).
  `openDocument` does it by hand until then.
- Production Reverb. `reverb:start` is a single process, and Laravel's docs
  point production at managed Reverb on Laravel Cloud. yrby.dev runs
  `reverb:start` behind a proxy, which is fine for a demo.
- Sharing a connection with the page's own Echo. A page that uses Echo for
  other things has two connections to Reverb.

## License

MIT
