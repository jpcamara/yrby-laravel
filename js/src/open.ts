// openDocument: everything between "the app says this person may edit" and
// "here is a Y.Doc to hand to an editor".
//
//   const { doc, provider } = await openDocument(`/posts/${id}/grant`, { echo, user });
//
// It fetches the grant from your app, opens the document over Echo, keeps the
// grant fresh, and announces who this person is.
import { DocumentSessionStore } from "yrby-client";
import type { DocumentLease, DocumentSession } from "yrby-client";
import { createLaravelConsumer } from "./consumer.js";
import type { EchoLike } from "./consumer.js";

export interface OpenDocumentOptions {
  /** Your Laravel Echo instance. Defaults to `window.Echo`. */
  echo?: EchoLike;
  /** Who this person is, for other people's cursors and presence lists. */
  user?: Record<string, unknown>;
  /** The document's attribute. Defaults to the one the grant names. */
  name?: string;
  /**
   * SPIKE: the document's own sync route, guarded by the app's session. With
   * it there is no grant: `grantUrl` is ignored and `name` is required.
   */
  documentUrl?: string;
  /** Where yrby-laravel's routes live. Defaults to `/api/yrby`. */
  endpoint?: string;
  /** Extra headers for the grant request and yrby's routes. */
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

/** The app refused the grant: `status` is 401 for a guest, 403 for someone not allowed. */
export class GrantRefused extends Error {
  constructor(readonly status: number) {
    super(`the app refused a grant (HTTP ${status})`);
  }
}

// One store per Echo, so every document on a page shares its connection.
const stores = new WeakMap<object, DocumentSessionStore>();

// A grant is a JWT whose payload names the attribute it opens.
function attributeOf(grant: string): string | undefined {
  try {
    const payload = grant.split(".")[1]!.replace(/-/g, "+").replace(/_/g, "/");
    return JSON.parse(atob(payload)).name;
  } catch {
    return undefined;
  }
}

/**
 * Open the document a grant from `grantUrl` allows. The URL is a route in
 * your app that answers `{ "grant": "..." }` to someone who may edit.
 */
export async function openDocument(grantUrl: string, options: OpenDocumentOptions = {}): Promise<OpenDocument> {
  const echo = options.echo ?? (globalThis as { Echo?: EchoLike }).Echo;
  if (!echo) throw new Error("openDocument needs a Laravel Echo instance: pass { echo } or set window.Echo");
  const request = options.fetch ?? fetch.bind(globalThis);

  let grant: string;
  let named: string | undefined;
  if (options.documentUrl) {
    grant = options.documentUrl;
  } else {
    const response = await request(grantUrl, { headers: { accept: "application/json", ...options.headers } });
    if (!response.ok) throw new GrantRefused(response.status);
    ({ grant, name: named } = (await response.json()) as { grant: string; name?: string });
  }
  const name = options.name ?? named ?? attributeOf(grant);
  if (!name) throw new Error("openDocument couldn't read the attribute from the grant: pass { name }");

  let store = stores.get(echo);
  if (!store) {
    const consumer = createLaravelConsumer({ echo, endpoint: options.endpoint, headers: options.headers, fetch: options.fetch });
    stores.set(echo, (store = DocumentSessionStore.for(consumer)));
  }
  // `refresh` lets the session fetch a new grant when this one expires.
  const lease = store.acquire({ channel: "yrby", grant, name, ...(options.documentUrl ? {} : { refresh: grantUrl }) });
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
      lease.release();
    },
  };
}
