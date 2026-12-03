// <yrby-document src="/yrby/post/42/body" [user='{"name":"Ada"}']>
//
// The document at `src`, opened for as long as the element is in the page.
// Import this module once, and one listener binds every editor in the app:
//
//   import "yrby-laravel/element";
//
//   document.addEventListener("yrby:synced", ({ target, detail }) => {
//     const editor = bindYourEditor(target, detail.doc, detail.provider);
//     detail.signal.addEventListener("abort", () => editor.destroy(), { once: true });
//   });
//
// The element is the same idea as `<yrby-document>` in yrby's Rails client,
// and its events carry the same fields. Here `src` is the document's route
// in your app, which checks the session and your policy on every request.
import { openDocument } from "./open.js";
import type { OpenDocument, OpenDocumentOptions } from "./open.js";

// Lets tests and server rendering import this module where HTMLElement is undefined.
const Base = (typeof HTMLElement === "undefined" ? class {} : HTMLElement) as typeof HTMLElement;

// Holds the page's own `inert` value while the element forces inert on.
const INERT_ATTRIBUTE = "data-yrby-inert";

/** The `yrby:synced` event's detail, which `element.current` also returns. */
export interface SyncedDetail {
  /** The shared document. Bind your editor to it. */
  doc: OpenDocument["doc"];
  /** What editor bindings that ask for a "provider" want. */
  provider: OpenDocument["provider"];
  /** Who else is here, and where their cursors are. */
  awareness: OpenDocument["awareness"];
  session: OpenDocument["session"];
  /** Who this person is, from the element's `user` attribute. */
  user: Record<string, unknown> | undefined;
  /** Aborts when the element leaves the page or names another document: remove the editor then. */
  signal: AbortSignal;
}

/** The `yrby:refused` event's detail. */
export interface RefusedDetail {
  /** 401 for someone signed out, 403 for someone not allowed, 419 when the session expired. */
  status: number;
}

interface Opened {
  src: string;
  document: OpenDocument;
  abort: AbortController;
  user: Record<string, unknown> | undefined;
  announced?: SyncedDetail;
}

export class YrbyDocumentElement extends Base {
  /**
   * Options for every element's `openDocument`, such as `headers`, `fetch` or
   * `connect`. Set it before adding elements to the page.
   */
  static options: Omit<OpenDocumentOptions, "user" | "onRefused"> = {};
  static observedAttributes = ["src", "user"];

  #opened: Opened | undefined;
  #settleQueued = false;

  /**
   * The `yrby:synced` detail of the document the element has open. Undefined
   * until the document has caught up with the server, and once the element
   * leaves the page or names another document.
   */
  get current(): SyncedDetail | undefined {
    return this.#opened?.announced;
  }
  get doc(): OpenDocument["doc"] | undefined { return this.#opened?.document.doc; }
  get provider(): OpenDocument["provider"] | undefined { return this.#opened?.document.provider; }

  connectedCallback(): void {
    if (!this.#opened) this.#holdInert();
    this.#requestSettle();
  }
  // Moving the element within the page keeps its document, because settle
  // looks at isConnected afterwards.
  disconnectedCallback(): void { this.#requestSettle(); }
  attributeChangedCallback(_name: string, oldValue: string | null, newValue: string | null): void {
    if (oldValue !== newValue) this.#requestSettle();
  }

  #requestSettle(): void {
    if (this.#settleQueued) return;
    this.#settleQueued = true;
    queueMicrotask(() => {
      this.#settleQueued = false;
      this.#settle();
    });
  }

  #settle(): void {
    const src = this.isConnected ? this.getAttribute("src") || undefined : undefined;
    const user = this.#user();
    const opened = this.#opened;
    if (opened && opened.src === src) {
      // The same document: only who this person is may have changed.
      if (JSON.stringify(user) !== JSON.stringify(opened.user) && user) {
        opened.user = user;
        opened.document.lease.setPresence({ user });
      }
      return;
    }
    if (opened) this.#close(opened);
    if (src) this.#open(src, user);
  }

  #open(src: string, user: Record<string, unknown> | undefined): void {
    const document = openDocument(src, {
      ...YrbyDocumentElement.options,
      user,
      onRefused: (status) => {
        if (this.#opened !== opened) return;
        const detail: RefusedDetail = { status };
        this.dispatchEvent(new CustomEvent("yrby:refused", { bubbles: true, detail }));
      },
    });
    const opened: Opened = { src, document, abort: new AbortController(), user };
    this.#opened = opened;
    void document.synced.then(() => {
      // Closed, or pointed at another document, while this one was loading.
      if (this.#opened !== opened) return;
      const detail: SyncedDetail = {
        doc: document.doc,
        provider: document.provider,
        awareness: document.awareness,
        session: document.session,
        user: opened.user,
        signal: opened.abort.signal,
      };
      opened.announced = detail;
      this.#restoreInert();
      this.dispatchEvent(new CustomEvent("yrby:synced", { bubbles: true, detail }));
    });
  }

  #close(opened: Opened): void {
    this.#opened = undefined;
    this.#holdInert();
    // The editor goes first, so it stops writing before the document closes.
    opened.abort.abort();
    opened.document.close();
  }

  #user(): Record<string, unknown> | undefined {
    const raw = this.getAttribute("user");
    if (!raw) return undefined;
    try {
      const user: unknown = JSON.parse(raw);
      if (user && typeof user === "object" && !Array.isArray(user)) return user as Record<string, unknown>;
    } catch {
      // Reported below.
    }
    console.warn("yrby-laravel: <yrby-document user> must be a JSON object, such as {\"name\":\"Ada\"}.");
    return undefined;
  }

  // Stay inert until synced, so nobody types into an editor that isn't
  // showing the stored document yet. The page's own inert value is kept in
  // an attribute and put back when the document is ready.
  #holdInert(): void {
    if (!this.hasAttribute(INERT_ATTRIBUTE)) this.setAttribute(INERT_ATTRIBUTE, String(this.inert));
    this.inert = true;
  }
  #restoreInert(): void {
    const saved = this.getAttribute(INERT_ATTRIBUTE);
    if (saved === null) return;
    this.inert = saved === "true";
    this.removeAttribute(INERT_ATTRIBUTE);
  }
}

if (typeof customElements !== "undefined" && !customElements.get("yrby-document")) {
  customElements.define("yrby-document", YrbyDocumentElement);
}

declare global {
  interface HTMLElementTagNameMap {
    "yrby-document": YrbyDocumentElement;
  }
  interface HTMLElementEventMap {
    "yrby:synced": CustomEvent<SyncedDetail>;
    "yrby:refused": CustomEvent<RefusedDetail>;
  }
}
