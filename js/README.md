# yrby-laravel

The browser side of [yrby-laravel](https://github.com/jpcamara/yrby-laravel),
which adds collaborative editing to a
[Laravel Rust](https://laravel.com/rust) app. Your app gives a page a
document's URL, and this package opens it: you get a
[Yjs](https://yjs.dev) document that stays in sync with everyone else
looking at it, and saves to your database through your app's own route.

You can try it at [yrby.dev/laravel](https://yrby.dev/laravel).

> yrby-laravel is currently in beta. Releases before 1.0 may include
> breaking changes to APIs and configuration.

```sh
npm install yrby-laravel yrby-client
```

The server half is a Rust crate,
[`yrby-laravel` on crates.io](https://crates.io/crates/yrby-laravel). Its
[README](https://github.com/jpcamara/yrby-laravel#getting-started) walks
through the whole setup, and has a full editor with a toolbar for each of
the examples below.

## React

Pass the document to the page as a prop. It arrives as its URL.

```tsx
import { useDocument } from 'yrby-laravel/react';

export default function Post({ body, userName }: { body: string; userName: string }) {
    const user = { name: userName, color: '#2563eb' };
    const { document, refused } = useDocument(body, { user });

    // `document` is null until it has caught up with the server.
    return document && <Editor document={document} user={user} editable={!refused} />;
}
```

`useDocument` works like Echo's `useEcho`: it opens the document when the
component mounts and closes it when the component unmounts. `document.doc`
is the `Y.Doc` and `document.provider` is what an editor's Yjs binding asks
for, so with [Tiptap](https://tiptap.dev) that's:

```ts
Collaboration.configure({ document: document.doc }),
CollaborationCaret.configure({ provider: document.provider, user }),
```

## Vue

```vue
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

`document` and `refused` are refs. `document` is a shallow ref on purpose: a
Yjs document breaks if Vue wraps it in a proxy. You need Vue 3.3 or later.

## A template page

A page without a component gets a tag. In a MiniJinja view,
`{{ yrby_document(body, user=user) }}` writes it for you:

```html
<yrby-document src="/yrby/post/42/body" user='{"name":"Ada","color":"#2563eb"}'></yrby-document>
```

Import the element once, and attach your editor in one listener:

```js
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

`yrby:refused` fires when the app turns a request down, with the status in
`detail.status`.

## Without a hook or a tag

`openDocument` is what all three call.

```js
import { openDocument } from "yrby-laravel";

const { doc, awareness, provider, synced, close } = openDocument("/yrby/post/42/body", {
  user: { name: "Ada", color: "#2563eb" },
  onRefused(status) {
    // 401, 403 or 419: the document has stopped syncing.
  },
});
```

## Good to know

- The requests are same-origin, so the session cookie goes along. The
  package adds Laravel's CSRF token itself.
- It brings `laravel-echo` and `pusher-js` with it, and you don't set either
  one up. The document's route tells the page where your Reverb server is.
- React and Vue are optional. Install whichever you use.
- Yjs comes with your editor's Yjs binding; Tiptap's collaboration extension
  installs it, for one. Without an editor, add `yjs` and `y-protocols`
  yourself.

## License

MIT
