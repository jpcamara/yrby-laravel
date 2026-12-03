# The smallest app with collaborative editing

One model, one page with a Tiptap editor, and the post's body as a document
everybody who opens the page edits together: text, carets and names, saved
in SQLite. Nobody signs in.

It is here to show how little yrby-laravel asks of an app. For sign-in and a
policy deciding who may edit, see [`examples/demo`](../demo).

## Run it

```sh
cd js && npm install && npm run build && cd ..   # the browser package, once
cd examples/minimal
npm install && npm run build        # bundles the page's JavaScript
cargo run -- key:generate           # creates .env from .env.example
cargo run -- migrate
cargo run                           # http://localhost:8000
cargo run -- reverb:start           # in another terminal
```

Open http://localhost:8000 in two windows and type in either.

## All of the code

| File | Lines | What it is |
|---|---|---|
| [`src/main.rs`](src/main.rs) | 61 | The app: the model, the provider, the page's route, the document's route |
| [`resources/js/post.js`](resources/js/post.js) | 30 | Opens the document and hands it to Tiptap |
| [`resources/views/post.html`](resources/views/post.html) | 21 | The page |
| [`database/migrations`](database/migrations) | 10 | The `posts` table |
| [`.env.example`](.env.example) | 14 | SQLite, and Reverb turned on |

The lines that are yrby's:

```rust
// src/main.rs
impl Collaborative for Post {}

providers.add(YrbyServiceProvider);

route.post("/posts/{post}/body", |post: Post, request: Request| async move {
    post.document("body").sync(&request).await
});
```

```js
// resources/js/post.js
const { doc, provider } = openDocument(`/posts/${postId}/body`, { user });
```

- **The model says it has documents.** `post.document("body")` is then the
  post's body, stored under `post/1/body` and tied to the post's row.
- **The provider** adds yrby's two tables to `migrate`.
- **The route is the document.** Laravel finds the post from the URL. The
  editor posts each change to the route. yrby saves the change, then sends
  it to everyone else through Reverb.
- **`openDocument`** gives back a Yjs document and a provider, which is what
  Tiptap's collaboration extensions take. The route tells the page where
  Reverb is, so there is nothing to configure in the browser.

The rest of `main.rs` is an ordinary Laravel Rust app: a `Post` model with a
title, and a handler that shows the page for the one post, creating it on
the first visit.

## What it leaves out

- **Who may edit.** The route checks nothing, so anyone who can open the
  page can read and change the document. In a real app the route takes the
  signed-in user and asks a policy first. `route.document(...)` in the demo
  does that in one line.
- **A build setup.** `.npmrc` is there only because the browser package
  isn't on npm yet: it makes `npm install` copy the package from this
  repository the way a published one would be installed.
