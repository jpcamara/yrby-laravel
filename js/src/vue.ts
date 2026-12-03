// useDocument: openDocument for a Vue component, for an app whose pages are
// Vue (Inertia and Vue).
//
//   const { document, refused } = useDocument(() => props.body, { user });
//
//   <Editor v-if="document" :document="document" :editable="!refused" />
//
// It opens the document when the component is set up and closes it when the
// component leaves. There is no Echo to set up: the document's route says
// where the app's Reverb server is.
import { ref, shallowRef, toValue, watch } from "vue";
import type { MaybeRefOrGetter, Ref, ShallowRef } from "vue";
import { openDocument } from "./open.js";
import type { OpenDocument, OpenDocumentOptions } from "./open.js";

export type UseDocumentOptions = Omit<OpenDocumentOptions, "onRefused">;

export interface UsedDocument {
  /**
   * The open document, once it has caught up with the server: bind your
   * editor to `document.value.doc` and `document.value.provider`. Null until
   * then, and while rendering on the server.
   *
   * A shallow ref, so Vue doesn't wrap the Yjs document in a proxy. Keep it
   * out of `reactive()` and `ref()` for the same reason.
   */
  document: ShallowRef<OpenDocument | null>;
  /**
   * The HTTP status if the app refused the document (401 signed out, 403 not
   * allowed, 419 session expired), otherwise null. The document has stopped
   * syncing, so make the editor read-only.
   */
  refused: Ref<number | null>;
}

/**
 * Open the document at `url`, as `post.document("body")` arrives in a page's
 * props, for as long as the component is mounted. `options.user` is who this
 * person is, for other people's cursors. Pass a getter or a ref for either,
 * and the document is reopened when the URL or the user changes.
 */
export function useDocument(
  url: MaybeRefOrGetter<string>,
  options: MaybeRefOrGetter<UseDocumentOptions> = {},
): UsedDocument {
  const document = shallowRef<OpenDocument | null>(null);
  const refused = ref<number | null>(null);
  // Nothing to open while rendering on the server.
  if (typeof window === "undefined") return { document, refused };

  watch(
    // As text, so new options that say the same thing don't reopen the
    // document.
    () => JSON.stringify([toValue(url), toValue(options).user ?? null]),
    (_now, _before, onCleanup) => {
      let current = true;
      document.value = null;
      refused.value = null;
      const opened = openDocument(toValue(url), {
        ...toValue(options),
        onRefused: (status) => {
          if (current) refused.value = status;
        },
      });
      // An editor attached before the server's copy arrives can add its own
      // empty first paragraph on top of the one already stored.
      void opened.synced.then(() => {
        if (current) document.value = opened;
      });
      // Also runs when the component leaves, which stops the watcher.
      onCleanup(() => {
        current = false;
        opened.close();
      });
    },
    { immediate: true },
  );

  return { document, refused };
}
