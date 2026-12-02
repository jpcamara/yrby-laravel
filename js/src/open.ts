// openDocument: from "this page may edit a document" to "here is a Y.Doc to
// hand to an editor".
//
//   const { doc, provider } = openDocument(`/posts/${id}/body`, { echo, user });
//
// The URL is the document's route in your app, which checks the session and
// your policy on every request. openDocument opens the document over Echo,
// sends each change to that route, and announces who this person is.
import { DocumentSessionStore } from "yrby-client";
import type { DocumentLease, DocumentSession } from "yrby-client";
import { createLaravelConsumer } from "./consumer.js";
import type { EchoLike } from "./consumer.js";

export interface OpenDocumentOptions {
  /** Your Laravel Echo instance. Defaults to `window.Echo`. */
  echo?: EchoLike;
  /** Who this person is, for other people's cursors and presence lists. */
  user?: Record<string, unknown>;
  /**
   * The app refused a request for this document, and it has stopped syncing.
   * `status` is 401 for someone signed out, 403 for someone no longer
   * allowed, 419 when the page's session expired.
   */
  onRefused?(status: number): void;
  /** Extra headers for the requests to the document's route. */
  headers?: Record<string, string>;
  fetch?: typeof fetch;
}

export interface OpenDocument {
  /** The shared document. Bind your editor to it. */
  doc: DocumentSession["doc"];
  /** Who else is here, and where their cursors are. */
  awareness: DocumentSession["provider"]["awareness"];
  /** What editor bindings that ask for a "provider" want. */
  provider: DocumentSession["provider"];
  session: DocumentSession;
  lease: DocumentLease;
  /** Resolves once the document has caught up with the server. */
  synced: Promise<void>;
  /** Stop syncing. Changes still waiting to be saved are sent first. */
  close(): void;
}

// One store per Echo, so every document on a page shares its connection. The
// first call's `headers` and `fetch` are the ones that Echo's documents use.
interface Shared {
  store: DocumentSessionStore;
  refused: Map<string, Set<(status: number) => void>>;
}
const shared = new WeakMap<object, Shared>();

/**
 * Open the document at `url`: a route in your app that authorizes the
 * request and hands it to `yrby.sync_for`.
 */
export function openDocument(url: string, options: OpenDocumentOptions = {}): OpenDocument {
  const echo = options.echo ?? (globalThis as { Echo?: EchoLike }).Echo;
  if (!echo) throw new Error("openDocument needs a Laravel Echo instance: pass { echo } or set window.Echo");

  let mine = shared.get(echo);
  if (!mine) {
    const refused: Shared["refused"] = new Map();
    const consumer = createLaravelConsumer({
      echo,
      headers: options.headers,
      fetch: options.fetch,
      onRefused: (refusedUrl, status) => refused.get(refusedUrl)?.forEach((tell) => tell(status)),
    });
    shared.set(echo, (mine = { store: DocumentSessionStore.for(consumer), refused }));
  }
  const { onRefused } = options;
  if (onRefused) {
    if (!mine.refused.has(url)) mine.refused.set(url, new Set());
    mine.refused.get(url)!.add(onRefused);
  }

  // yrby-client's sessions are keyed by a "grant" and a name. The URL is
  // what identifies this document, so it goes in as the grant, and the name
  // is the same for all of them.
  const lease = mine.store.acquire({ channel: "yrby", grant: url, name: "document" });
  const { session } = lease;
  const { awareness } = session.provider;
  if (options.user) lease.setPresence({ user: options.user });

  // Presence goes from browser to browser, and the server keeps none of it.
  // So when someone new shows up, say who we are again, or they wouldn't see
  // us until our presence next renews (every 15 seconds). yrby-client will do
  // this itself once jpcamara/yrby#147 is released.
  let answering: ReturnType<typeof setTimeout> | undefined;
  const answer = ({ added }: { added: number[] }) => {
    if (answering || !added.some((clientId) => clientId !== session.doc.clientID)) return;
    answering = setTimeout(() => {
      answering = undefined;
      const state = awareness.getLocalState();
      if (state) awareness.setLocalState(state);
    }, 250);
  };
  awareness.on("change", answer);

  return {
    doc: session.doc,
    awareness,
    provider: session.provider,
    session,
    lease,
    synced: session.whenSynced,
    close() {
      clearTimeout(answering);
      awareness.off("change", answer);
      if (onRefused) mine.refused.get(url)?.delete(onRefused);
      lease.release();
    },
  };
}
