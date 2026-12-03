# The smallest app with collaborative editing

One page with a Tiptap editor, and one document everybody who opens the page
edits together: text, carets and names, saved in SQLite. Nobody signs in.

It is here to show how little yrby-laravel asks of an app. For sign-in, a
document per record and a policy deciding who may edit, see
[`examples/demo`](../demo).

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
| [`src/main.rs`](src/main.rs) | 30 | The app: the provider, the page's route, the document's route |
| [`resources/js/pad.js`](resources/js/pad.js) | 29 | Opens the document and hands it to Tiptap |
| [`resources/views/pad.html`](resources/views/pad.html) | 21 | The page |
| [`.env.example`](.env.example) | 14 | SQLite, and Reverb turned on |

The lines that are yrby's:

```rust
// src/main.rs
providers.add(YrbyServiceProvider);

route.post("/pad", |yrby: Inject<Yrby>, request: Request| async move {
    yrby.sync("pad", &request).await
});
```

```js
// resources/js/pad.js
const { doc, provider } = openDocument("/pad", { user });
```

- **The provider** adds yrby's two tables to `migrate`.
- **The route is the document.** The editor posts each change to it. yrby
  saves the change, then sends it to everyone else through Reverb. `"pad"`
  is the document's name in the database.
- **`openDocument`** gives back a Yjs document and a provider, which is what
  Tiptap's collaboration extensions take. The route tells the page where
  Reverb is, so there is nothing to configure in the browser.

## What it leaves out

- **Who may edit.** The route checks nothing, so anyone who can open the
  page can read and change the document. In a real app the route takes the
  signed-in user and asks a policy first. `route.document(...)` in the demo
  does that in one line.
- **A document per record.** There is one document, named in the route. The
  demo ties a document to each post with `yrby.sync_for(&post, "body", ...)`.
- **A build setup.** `.npmrc` is there only because the browser package
  isn't on npm yet: it makes `npm install` copy the package from this
  repository the way a published one would be installed.
