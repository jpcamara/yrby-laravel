// useDocument: openDocument for a React component, in a new Laravel Rust
// app's own setup (Inertia, React, and Echo from @laravel/echo-react).
//
//   const { document, refused } = useDocument(`/posts/${post.id}/body`, { user });
//   return document && <Editor document={document} editable={!refused} />;
//
// It opens the document when the component mounts and closes it when the
// component leaves, and uses the Echo that `configureEcho` set up.
import { echo as configuredEcho } from "@laravel/echo-react";
import { useEffect, useRef, useState } from "react";
import { openDocument } from "./open.js";
import type { OpenDocument, OpenDocumentOptions } from "./open.js";

export type UseDocumentOptions = Omit<OpenDocumentOptions, "onRefused">;

export interface UsedDocument {
  /**
   * The open document, once it has caught up with the server: bind your
   * editor to `document.doc` and `document.provider`. Null until then, and
   * while rendering on the server.
   */
  document: OpenDocument | null;
  /**
   * The HTTP status if the app refused the document (401 signed out, 403 not
   * allowed, 419 session expired), otherwise null. The document has stopped
   * syncing, so make the editor read-only.
   */
  refused: number | null;
}

/**
 * Open the document at `url`, a route registered with `route.document`, for
 * as long as the component is mounted. `options.user` is who this person is,
 * for other people's cursors.
 */
export function useDocument(url: string, options: UseDocumentOptions = {}): UsedDocument {
  const [document, setDocument] = useState<OpenDocument | null>(null);
  const [refused, setRefused] = useState<number | null>(null);
  // The latest options, without reopening the document when a parent passes
  // a new object that says the same thing.
  const latest = useRef(options);
  latest.current = options;
  const user = JSON.stringify(options.user ?? null);

  useEffect(() => {
    let current = true;
    setDocument(null);
    setRefused(null);
    const opened = openDocument(url, {
      ...latest.current,
      echo: latest.current.echo ?? configuredEcho(),
      onRefused: (status) => current && setRefused(status),
    });
    // An editor attached before the server's copy arrives can add its own
    // empty first paragraph on top of the one already stored.
    void opened.synced.then(() => current && setDocument(opened));
    return () => {
      current = false;
      opened.close();
    };
  }, [url, user]);

  return { document, refused };
}
