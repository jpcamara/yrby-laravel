// A CableConsumer for Laravel Rust apps that run yrby-laravel. Reverb speaks
// the Pusher protocol, where the server never sees what a client sends over
// its socket, so changes go to the app over HTTP and come back to everyone
// else through Reverb:
//
//   import Echo from "laravel-echo";
//   const echo = new Echo({ broadcaster: "reverb", ... });
//   const consumer = createLaravelConsumer({ echo });
//   new ActionCableProvider(doc, consumer, "yrby", { url: "/posts/42/body" });
//
// A document is a route in the app, which the app guards with its session and
// a policy on every request. Opening one POSTs {op: "open"} to that route,
// which answers with a private channel and the server's SyncStep1. Each
// message the provider sends is POSTed there as {op: "message", data}, with
// Echo's socket id, so the app relays it to everyone but this tab; the
// response holds the replies for this tab (a sync reply or an ack). Awareness
// goes peer to peer as a whisper.
import type { CableConsumer, CableSubscription } from "yrby-client";

/** The slice of a Laravel Echo instance this consumer uses. */
export interface EchoLike {
  private(channel: string): EchoChannelLike;
  leave(channel: string): void;
  socketId(): string | undefined;
  /**
   * Echo's connector. With Reverb or Pusher it holds the pusher-js client,
   * whose connection state this watches. Typed loosely so that every Echo
   * fits, including the one `echo()` from `@laravel/echo-react` returns.
   */
  connector?: unknown;
}

interface PusherConnection {
  bind(event: string, callback: (states: { previous: string; current: string }) => void): void;
  unbind(event: string, callback?: unknown): void;
}

// The pusher-js connection behind an Echo instance, if it has one.
function connectionOf(echo: EchoLike): PusherConnection | undefined {
  return (echo.connector as { pusher?: { connection?: PusherConnection } } | undefined)?.pusher?.connection;
}

export interface EchoChannelLike {
  listen(event: string, callback: (data: unknown) => void): EchoChannelLike;
  listenForWhisper(event: string, callback: (data: unknown) => void): EchoChannelLike;
  whisper(event: string, data: unknown): EchoChannelLike;
  subscribed(callback: () => void): EchoChannelLike;
  error(callback: (error: unknown) => void): EchoChannelLike;
}

export interface LaravelConsumerOptions {
  echo: EchoLike;
  /** Extra headers for the requests to a document's route. */
  headers?: Record<string, string>;
  fetch?: typeof fetch;
  /**
   * The app refused a request to the document at `url`: 401 for someone
   * signed out, 403 for someone no longer allowed, 419 when the page's
   * session expired. The document stops syncing.
   */
  onRefused?(url: string, status: number): void;
}

interface Handlers {
  received?(message: unknown): void;
  connected?(): void;
  disconnected?(): void;
  rejected?(): void;
}

const UPDATE_EVENT = ".update";
// A change too large for one Reverb publish arrives as parts, in order.
const UPDATE_PART_EVENT = ".update-part";
const AWARENESS_WHISPER = "yrby-awareness";
const RETRY_DELAYS_MS = [500, 1_000, 2_000, 5_000, 10_000];

export function createLaravelConsumer(opts: LaravelConsumerOptions): CableConsumer {
  return {
    subscriptions: {
      create(identifier: string | object, handlers: Handlers = {}): CableSubscription {
        // yrby-client's sessions call whatever opens a document its "grant".
        // Here that is the document's URL.
        const params = (typeof identifier === "string" ? {} : identifier) as { url?: string; grant?: string };
        return new LaravelSubscription(opts, params.url ?? params.grant ?? "", handlers);
      },
    },
  };
}

class RefusedError extends Error {
  constructor(readonly status: number) {
    super(`the app refused the request (HTTP ${status})`);
  }
}

// Laravel's CSRF token, the way its own JavaScript clients send it: from the
// XSRF-TOKEN cookie, which follows the session if the person signs in again
// in another tab. Failing that, from the page's meta tag.
function csrfHeaders(): Record<string, string> {
  if (typeof document === "undefined") return {};
  const cookie = document.cookie.split("; ").find((pair) => pair.startsWith("XSRF-TOKEN="));
  if (cookie) return { "x-xsrf-token": decodeURIComponent(cookie.slice("XSRF-TOKEN=".length)) };
  const meta = document.querySelector('meta[name="csrf-token"]')?.getAttribute("content");
  return meta ? { "x-csrf-token": meta } : {};
}

interface UpdatePart { id: string; index: number; count: number; data: string }

class LaravelSubscription implements CableSubscription {
  #channel: string | null = null;
  #echoChannel: EchoChannelLike | null = null;
  #stopped = false;
  #connected = false;
  #attempts = 0;
  #retryTimer: ReturnType<typeof setTimeout> | undefined;
  // The handshake from the open that created the channel, until Reverb
  // confirms the subscription.
  #pending: unknown = null;
  #parts = new Map<string, string[]>();
  readonly #fetch: typeof fetch;

  constructor(
    private readonly opts: LaravelConsumerOptions,
    private readonly url: string,
    private readonly handlers: Handlers,
  ) {
    this.#fetch = opts.fetch ?? fetch.bind(globalThis);
    connectionOf(opts.echo)?.bind("state_change", this.#onStateChange);
    void this.#open();
  }

  send(data: unknown): void {
    if (this.#stopped) return;
    this.#post({ op: "message", data })
      .then((replies) => {
        if (this.#stopped || !Array.isArray(replies)) return;
        for (const reply of replies) this.handlers.received?.(reply);
      })
      .catch((error) => {
        if (error instanceof RefusedError) this.#refused(error.status);
        // Anything else is retried by the provider, which resends unacked changes.
      });
  }

  whisper(data: unknown): void {
    if (this.#connected) this.#echoChannel?.whisper(AWARENESS_WHISPER, data);
  }

  unsubscribe(): void {
    if (this.#stopped) return;
    this.#stopped = true;
    clearTimeout(this.#retryTimer);
    connectionOf(this.opts.echo)?.unbind("state_change", this.#onStateChange);
    if (this.#channel) this.opts.echo.leave(this.#channel);
  }

  // The app said no: this person signed out, lost access, or their session
  // expired. Stop, and say so, so the change isn't resent forever.
  #refused(status: number): void {
    if (this.#stopped) return;
    this.unsubscribe();
    this.opts.onRefused?.(this.url, status);
    this.handlers.rejected?.();
  }

  #onStateChange = ({ previous, current }: { previous: string; current: string }) => {
    if (this.#stopped) return;
    if (previous === "connected" && current !== "connected" && this.#connected) {
      this.#connected = false;
      this.#parts.clear();
      this.handlers.disconnected?.();
    }
  };

  async #open(): Promise<void> {
    if (this.#stopped) return;
    let opened: { channel: string; handshake: unknown };
    try {
      opened = await this.#post({ op: "open" });
    } catch (error) {
      if (this.#stopped) return;
      if (error instanceof RefusedError) this.#refused(error.status);
      else this.#retry();
      return;
    }
    if (this.#stopped) return;
    if (this.#channel !== opened.channel) {
      if (this.#channel) this.opts.echo.leave(this.#channel);
      this.#channel = opened.channel;
      this.#echoChannel = this.opts.echo
        .private(opened.channel)
        .listen(UPDATE_EVENT, (message) => { if (!this.#stopped) this.handlers.received?.(message); })
        .listen(UPDATE_PART_EVENT, (part) => this.#part(part as UpdatePart))
        .listenForWhisper(AWARENESS_WHISPER, (message) => { if (!this.#stopped) this.handlers.received?.(message); })
        .error(() => { if (!this.#stopped) this.#retry(); });
      // Echo calls this once Reverb confirms the subscription, and again when
      // Pusher resubscribes after a reconnect. Broadcasts sent while the
      // socket was down are gone, so a resubscribe opens the document again:
      // the fresh handshake starts a sync that fills the gap.
      this.#pending = opened.handshake;
      this.#echoChannel.subscribed(() => {
        if (this.#stopped) return;
        const handshake = this.#pending;
        this.#pending = null;
        if (handshake) this.#ready(handshake);
        else void this.#open();
      });
    } else {
      this.#ready(opened.handshake);
    }
  }

  // Parts of one change share an id. A change missing a part (the socket
  // dropped mid-way) is never delivered; the sync on reconnect brings it.
  #part({ id, index, count, data }: UpdatePart): void {
    if (this.#stopped) return;
    const parts = this.#parts.get(id) ?? [];
    parts[index] = data;
    this.#parts.set(id, parts);
    if (parts.filter((p) => p !== undefined).length < count) return;
    this.#parts.delete(id);
    this.handlers.received?.({ update: parts.join("") });
  }

  #ready(handshake: unknown): void {
    if (this.#stopped || this.#connected) return;
    this.#connected = true;
    this.#attempts = 0;
    this.handlers.connected?.();
    this.handlers.received?.(handshake);
  }

  #retry(): void {
    const delay = RETRY_DELAYS_MS[Math.min(this.#attempts++, RETRY_DELAYS_MS.length - 1)];
    clearTimeout(this.#retryTimer);
    this.#retryTimer = setTimeout(() => void this.#open(), delay);
  }

  async #post(body: { op: "open" } | { op: "message"; data: unknown }): Promise<any> {
    const socket = this.opts.echo.socketId();
    const response = await this.#fetch(this.url, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        accept: "application/json",
        ...(socket ? { "x-socket-id": socket } : {}),
        ...csrfHeaders(),
        ...this.opts.headers,
      },
      body: JSON.stringify(body),
    });
    if ([401, 403, 419].includes(response.status)) throw new RefusedError(response.status);
    if (!response.ok) throw new Error(`yrby-laravel ${body.op}: HTTP ${response.status}`);
    return response.json();
  }
}
