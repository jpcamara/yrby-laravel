# yrby-laravel

The browser package for
[yrby-laravel](https://github.com/jpcamara/yrby-laravel), which adds
collaborative editing to [Laravel Rust](https://laravel.com/rust).

Your app passes a document to the page, and this package opens it. You get a
[Yjs](https://yjs.dev) document that syncs with everyone else on the page
and saves to your database through a route in your app.

You can try it at [yrby.dev/laravel](https://yrby.dev/laravel).

> yrby-laravel is currently in beta. Releases before 1.0 may include
> breaking changes to APIs and configuration.

```sh
npm install yrby-laravel yrby-client
```

The server side is the
[`yrby-laravel` crate](https://crates.io/crates/yrby-laravel). Its
[README](https://github.com/jpcamara/yrby-laravel#getting-started) has the
full setup, and fuller versions of the examples below.

## React

Pass the document to the page as a prop. On the page it's a string, the
document's URL:

```tsx
import { useDocument } from 'yrby-laravel/react';

export default function Post({ body, userName }: { body: string; userName: string }) {
    const user = { name: userName, color: '#2563eb' };
    const { document, refused } = useDocument(body, { user });

    // `document` is null until it has caught up with the server.
    return document && <Editor document={document} user={user} editable={!refused} />;
}
```

If you've used Echo's `useEcho` it's the same idea: the hook opens the
document on mount and closes it on unmount. `document.doc` is the `Y.Doc`,
and `document.provider` is the provider that editor bindings ask for. With
[Tiptap](https://tiptap.dev):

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

`document` and `refused` are refs. `document` is a shallow ref, so don't put
it in `reactive()` or `ref()`. Yjs documents break when Vue proxies them.
You need Vue 3.3 or later.

## A template page

For server-rendered pages there's a tag. In a MiniJinja view,
`{{ yrby_document(body, user=user) }}` writes it for you:

```html
<yrby-document src="/yrby/post/42/body" user='{"name":"Ada","color":"#2563eb"}'></yrby-document>
```

Import the element and attach your editor once a document has synced. One
listener handles every tag in your app:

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

`yrby:refused` fires when the app refuses a request, with the status in
`detail.status`.

## Without a hook or a tag

The hooks and the tag all call `openDocument`. You can call it yourself:

```js
import { openDocument } from "yrby-laravel";

const { doc, awareness, provider, synced, close } = openDocument("/yrby/post/42/body", {
  user: { name: "Ada", color: "#2563eb" },
  onRefused(status) {
    // 401, 403 or 419: the document has stopped syncing.
  },
});
```

## Notes

- Requests are same-origin, so your session cookie is sent with them. The
  CSRF token is added for you.
- `laravel-echo` and `pusher-js` come along as dependencies, but you don't
  configure them. The page finds out where Reverb is from the document's
  route.
- React and Vue are optional peers. Install whichever one you use.
- Yjs comes in with your editor's Yjs binding. Tiptap's collaboration
  extension installs it, for instance. If you're not using an editor,
  install `yjs` and `y-protocols` too.

## License

MIT
