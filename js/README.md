# yrby-laravel

This is the browser package for
[yrby-laravel](https://github.com/jpcamara/yrby-laravel), which adds
collaborative editing to [Laravel Rust](https://laravel.com/rust) apps.

Your app passes a document to the page, and this is the package that opens
it in the browser. You get a [Yjs](https://yjs.dev) document back that stays
in sync with everyone else on the page, and saves to your database through a
route in your app.

You can try it out at [yrby.dev/laravel](https://yrby.dev/laravel).

> yrby-laravel is currently in beta. Releases before 1.0 may include
> breaking changes to APIs and configuration.

```sh
npm install yrby-laravel yrby-client
```

The server side is the
[`yrby-laravel` crate](https://crates.io/crates/yrby-laravel). Its
[README](https://github.com/jpcamara/yrby-laravel#getting-started) walks
through the whole setup, and has fuller versions of the examples below.

## React

Pass the document to your page as a prop. By the time it reaches the page
it's just a string - the document's URL - and you hand that to
`useDocument`:

```tsx
import { useDocument } from 'yrby-laravel/react';

export default function Post({ body, userName }: { body: string; userName: string }) {
    const user = { name: userName, color: '#2563eb' };
    const { document, refused } = useDocument(body, { user });

    // `document` is null until it has synced.
    return document && <Editor document={document} user={user} editable={!refused} />;
}
```

If you've used Echo's `useEcho` it works the same way, opening the document
when the component mounts and closing it again on unmount. `document.doc` is
the `Y.Doc`, and `document.provider` is the provider that editor bindings
ask for, so with [Tiptap](https://tiptap.dev) you'd write:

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

`document` and `refused` are both refs here. `document` is a shallow one,
and you'll want to keep it out of `reactive()` and `ref()` because Yjs
documents break when Vue proxies them. This needs Vue 3.3 or later.

## A template page

If your pages are server-rendered templates there's a tag instead. In a
MiniJinja view, `{{ yrby_document(body, user=user) }}` writes it for you:

```html
<yrby-document src="/yrby/post/42/body" user='{"name":"Ada","color":"#2563eb"}'></yrby-document>
```

From there you import the element and attach your editor once a document has
synced. You only need to do this once, because the event bubbles up from
every tag on the page:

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

There's also a `yrby:refused` event for when the app refuses a request, with
the status in `detail.status`.

## Without a hook or a tag

The hooks and the tag are all just calling `openDocument` underneath, and
you can call it yourself if you'd rather wire things up by hand:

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

- The requests are same-origin, which means your session cookie gets sent
  along with them. The package also adds Laravel's CSRF token for you.
- `laravel-echo` and `pusher-js` get installed as dependencies, but you can
  leave them unconfigured, since the page gets Reverb's address from the
  document's route.
- React and Vue are optional peer dependencies, so you only need whichever
  one you're using.
- Neither package installs Yjs itself. Normally your editor's Yjs binding
  brings it in (Tiptap's collaboration extension does, for instance), but if
  you're using a document without an editor you'll need to install `yjs` and
  `y-protocols` yourself.

## License

MIT
