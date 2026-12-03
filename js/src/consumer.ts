// A CableConsumer for Laravel Rust apps that run yrby-laravel. Reverb speaks
// the Pusher protocol, where the server never sees what a client sends over
// its socket, so changes go to the app over HTTP and come back to everyone
// else through Reverb.
//
// A document is a route in the app, which the app guards with its session and
// a policy on every request. Everything goes through that route:
//
// - {op: "open"} answers the document's private channel, the server's
//   SyncStep1, and where the app's Reverb server is. The first open connects
//   to Reverb with that, so the page sets up no Echo of its own.
// - {op: "subscribe", socket_id} signs this socket's subscription to the
//   channel. The route decides who may listen, with the check that decides
//   who may write, so the app registers no channel either.
// - {op: "message", data} carries each message the provider sends, with the
//   socket's id, so the app relays it to everyone but this tab. The response
//   holds the replies for this tab (a sync reply or an ack).
//
// Awareness goes peer to peer as a whisper.
import Echo from "laravel-echo";
import Pusher from "pusher-js";
import type { CableConsumer, CableSubscription } from "yrby-client";

/** The slice of a Laravel Echo instance this consumer uses. */
export interface EchoLike {
  private(channel: string): EchoChannelLike;
  leave(channel: string): void;
  socketId(): string | undefined;
  /**
   * Echo's connector. With Reverb it holds the pusher-js client, whose
   * connection state this watches.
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

/** Where the app's Reverb server is, as the document's route reports it. */
export interface ReverbConnection {
  key: string;
  host: string;
  port: number;
  scheme: string;
  /** A path the server is under, such as `/reverb`, when it sits behind a proxy. */
  path?: string;
}

/**
 * Signs a socket's subscription to a channel, by asking the document's route.
 * It has the shape of Echo's `authorizer` option.
 */
export type ChannelAuthorizer = (channel: { name: string }) => {
  authorize(socketId: string, callback: (error: Error | null, auth: unknown) => void): void;
};

export interface LaravelConsumerOptions {
  /** Extra headers for the requests to a document's route. */
  headers?: Record<string, string>;
  fetch?: typeof fetch;
  /**
   * The app refused a request to the document at `url`: 401 for someone
   * signed out, 403 for someone no longer allowed, 419 when the page's
   * session expired. The document stops syncing.
   */
  onRefused?(url: string, status: number): void;
  /**
   * Build the connection to Reverb yourself. By default this makes a Laravel
   * Echo from `reverb`. Whatever you build has to use `authorizer` for its
   * private channels.
   */
  connect?(reverb: ReverbConnection, authorizer: ChannelAuthorizer): EchoLike;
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

export function createLaravelConsumer(opts: LaravelConsumerOptions = {}): CableConsumer {
  const connection = new Connection(opts);
  return {
    subscriptions: {
      create(identifier: string | object, handlers: Handlers = {}): CableSubscription {
        // yrby-client's sessions call whatever opens a document its "grant".
        // Here that is the document's URL.
        const params = (typeof identifier === "string" ? {} : identifier) as { url?: string; grant?: string };
        return new LaravelSubscription(opts, connection, params.url ?? params.grant ?? "", handlers);
      },
    },
  };
}

// One connection to Reverb for every document a consumer opens, made when
// the first document's route says where Reverb is.
class Connection {
  echo: EchoLike | null = null;
  // Who to ask when Reverb wants a channel subscription signed.
  readonly #channels = new Map<string, LaravelSubscription>();

  constructor(private readonly opts: LaravelConsumerOptions) {}

  open(reverb: ReverbConnection): EchoLike {
    if (this.echo) return this.echo;
    const authorizer: ChannelAuthorizer = (channel) => ({
      authorize: (socketId, callback) => {
        const subscription = this.#channels.get(channel.name);
        if (!subscription) return callback(new Error(`yrby-laravel: no open document for ${channel.name}`), null);
        subscription.authorize(socketId).then((auth) => callback(null, auth), (error) => callback(error, null));
      },
    });
    this.echo = this.opts.connect?.(reverb, authorizer) ?? new Echo({
      broadcaster: "reverb",
      key: reverb.key,
      wsHost: reverb.host,
      wsPort: reverb.port,
      wssPort: reverb.port,
      wsPath: reverb.path,
      forceTLS: reverb.scheme === "https",
      enabledTransports: ["ws", "wss"],
      Pusher,
      authorizer,
    } as ConstructorParameters<typeof Echo>[0]) as unknown as EchoLike;
    return this.echo;
  }

  join(channel: string, subscription: LaravelSubscription): void {
    this.#channels.set(`private-${channel}`, subscription);
  }

  /** Leave `channel`, unless a newer subscription has taken it over. */
  leave(channel: string, subscription: LaravelSubscription): void {
    if (this.#channels.get(`private-${channel}`) !== subscription) return;
    this.#channels.delete(`private-${channel}`);
    this.echo?.leave(channel);
  }
}

// Said once: a page with several documents shouldn't repeat it for each.
let warnedAboutReverb = false;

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

  #watching: PusherConnection | undefined;

  constructor(
    private readonly opts: LaravelConsumerOptions,
    private readonly connection: Connection,
    private readonly url: string,
    private readonly handlers: Handlers,
  ) {
    this.#fetch = opts.fetch ?? fetch.bind(globalThis);
    void this.#open();
  }

  /** Reverb asks for this socket's subscription to be signed: ask the route. */
  async authorize(socketId: string): Promise<unknown> {
    try {
      return await this.#post({ op: "subscribe", socket_id: socketId });
    } catch (error) {
      if (error instanceof RefusedError) this.#refused(error.status);
      throw error;
    }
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
    this.#watching?.unbind("state_change", this.#onStateChange);
    if (this.#channel) this.connection.leave(this.#channel, this);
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
    let opened: { channel: string; handshake: unknown; reverb: ReverbConnection | null };
    try {
      opened = await this.#post({ op: "open" });
    } catch (error) {
      if (this.#stopped) return;
      if (error instanceof RefusedError) this.#refused(error.status);
      else this.#retry();
      return;
    }
    if (this.#stopped) return;
    if (!opened.reverb) {
      // A new Laravel app starts with BROADCAST_CONNECTION=log. The document
      // still loads and saves, so let the editor work, and say what is
      // missing: there is nowhere to hear anyone else from.
      if (!warnedAboutReverb) {
        warnedAboutReverb = true;
        console.error("yrby-laravel: the app's BROADCAST_CONNECTION isn't \"reverb\", so changes are saved but never reach other people. Set it in .env, with the REVERB_APP_* values, and run `laravel reverb:start`.");
      }
      this.#ready(opened.handshake);
      return;
    }
    const echo = this.connection.open(opened.reverb);
    if (!this.#watching) {
      this.#watching = connectionOf(echo);
      this.#watching?.bind("state_change", this.#onStateChange);
    }
    if (this.#channel !== opened.channel) {
      if (this.#channel) this.connection.leave(this.#channel, this);
      this.#channel = opened.channel;
      this.connection.join(opened.channel, this);
      this.#echoChannel = echo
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

  async #post(body: { op: "open" } | { op: "subscribe"; socket_id: string } | { op: "message"; data: unknown }): Promise<any> {
    const socket = this.connection.echo?.socketId();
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
