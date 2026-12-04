// End-to-end: yrby-client against a Laravel Rust app running yrby-laravel.
//
//   clients (openDocument + laravel-echo/pusher-js), each signed in as one
//            of the demo's users
//     -> HTTP: examples/demo (yrby-laravel) -> y_documents + y_document_updates
//     <- Reverb (the app's own `reverb:start`), Pusher protocol
//
// Each client has its own connection to Reverb, the way two browser tabs
// would. e2e/browser.mjs covers the same app from real browser pages. Needs
// cargo (the repo's rust-toolchain.toml picks Rust 1.99), and sqlite3 or a
// Postgres with psql on PATH. Run from js/ after `npm run build`:
//
//   npm run e2e                     # SQLite
//   E2E_DB=postgres npm run e2e     # Postgres at PG_URL
//   E2E_DB=mysql npm run e2e        # MySQL at MYSQL_URL (or E2E_DB=mariadb)
//   E2E_DB=postgres E2E_INSERT_ONLY_LOG=1 npm run e2e   # with the insert-only log
//   LATENCY=1 npm run e2e           # also time keystrokes between two clients
//
// PG_URL names a server whose user can create databases (default
// postgres://yrby@127.0.0.1:55433).
import Echo from "laravel-echo";
import Pusher from "pusher-js";
import { openDocument } from "../dist/index.js";
import { APP, BACKEND, COMPACT_EVERY, INSERT_ONLY_LOG, REVERB_KEY, Tab, WS_PORT, documentId, exec, sql, startApp, tailOf } from "./app.mjs";
import { check, measureLatency, run, sleep, type, verbose, waitFor } from "./harness.mjs";

const DOCUMENT = documentId(1);

// --- clients -----------------------------------------------------------------
const clients = [];
// Each client is a browser tab signed in as `email`: the document's requests
// send that tab's session cookie and CSRF token. The package connects to
// Reverb itself. `connect` is only here so the test can reach that
// connection, to count what it hears and to drop its socket.
async function client(label, email = "ada@example.com") {
  const tab = await new Tab().signIn(email);
  // Count the relayed updates this client hears, to check it never hears its own.
  const heard = { updates: 0 };
  const connect = (reverb, authorizer) => {
    const echo = new Echo({
      broadcaster: "reverb",
      key: reverb.key,
      wsHost: reverb.host,
      wsPort: reverb.port,
      forceTLS: false,
      enabledTransports: ["ws"],
      Pusher,
      authorizer,
    });
    self.echo = echo;
    if (verbose) echo.connector.pusher.connection.bind("state_change", (s) => console.log(label, s.previous, "->", s.current));
    return {
      private: (name) => {
        const channel = echo.private(name);
        const listen = channel.listen.bind(channel);
        channel.listen = (event, callback) => listen(event, (data) => { heard.updates++; callback(data); });
        return channel;
      },
      leave: (name) => echo.leave(name),
      socketId: () => echo.socketId(),
      connector: echo.connector,
    };
  };
  // One function per client: openDocument keeps one Reverb connection per `fetch`.
  const fetch = (url, init) => tab.fetch(url, init);
  const self = {
    label,
    tab,
    echo: null,
    heard,
    // Open a post's body, as the editor page does.
    open(post) {
      const view = { refused: null };
      const { lease, session } = openDocument(`/yrby/post/${post}/body`, {
        connect,
        fetch,
        onRefused: (status) => { view.refused = status; },
      });
      return Object.assign(view, { lease, session, text: () => session.doc.getText("content").toString() });
    },
  };
  clients.push(self);
  return self;
}

// "synced" follows "connected" once the first sync completes.
const live = (view) => ["connected", "synced"].includes(view.session.provider.status);

// --- run ---------------------------------------------------------------------
await startApp();

await run(`yrby-client syncs with a Laravel Rust app (${BACKEND}${INSERT_ONLY_LOG ? " with the insert-only log" : ""}, Reverb)`, async () => {
  // Who may open a document is the app's decision, made in its own route.
  const guest = new Tab();
  await guest.fetch("/login");
  check("a guest can't open a post's document (401)", (await guest.open(1)) === 401);
  const mallory = await new Tab().signIn("mallory@example.com");
  check("someone on another team can't open it (403)", (await mallory.open(1)) === 403);
  check("her own team's post opens (200)", (await mallory.open(2)) === 200);
  const forged = await mallory.open(2, { "x-xsrf-token": "forged" });
  check(`a request without Laravel's CSRF token is refused (${forged})`, forged === 419);
  // So is who may listen: a socket joins a post's channel by asking the
  // post's route, which checks the same policy.
  const guestJoin = await guest.join(1);
  check(`a guest can't join the post's channel (${guestJoin})`, guestJoin === 401);
  check("someone on another team can't join it, even knowing its name (403)", (await mallory.join(1)) === 403);
  check("her own team's channel she may join (200)", (await mallory.join(2)) === 200);
  // The app registers no channel of its own, so Laravel's channel endpoint
  // lets nobody into a document's channel.
  const ada = await new Tab().signIn("ada@example.com");
  const sideDoor = await ada.joinThroughLaravel(1);
  check(`Laravel's own channel endpoint lets nobody into a document's channel, not even its editor (${sideDoor})`, [403, 404].includes(sideDoor));

  const a = await client("a", "ada@example.com");
  const b = await client("b", "grace@example.com");
  const va = a.open(1);
  const vb = b.open(1);
  await waitFor("both clients open the document", () => live(va) && live(vb));

  type(va, "hello");
  await waitFor("b sees a's typing through Reverb", () => vb.text() === "hello");
  await waitFor("a's change is stored", () => sql(`SELECT count(*) AS n FROM y_document_updates WHERE document_id = ${DOCUMENT}`)[0].n >= 1);
  await waitFor("a's change is acknowledged", () => !va.session.provider.hasPending);
  // The app's own polymorphic relationship finds the document from the post.
  const related = await (await a.tab.fetch("/posts/1/documents", { headers: { accept: "application/json" } })).json();
  check("post.documents() finds it through Laravel's polymorphic relationship",
    related.length === 1 && related[0].name === "body" && related[0].key === "post/1/body");
  const unopened = await (await a.tab.fetch("/posts/3/documents", { headers: { accept: "application/json" } })).json();
  check("a post nobody has opened has no documents", unopened.length === 0);
  const [bound] = sql("SELECT record_type, record_id, name FROM y_documents WHERE record_id = 1");
  check("the document is bound to its post (post, 1, body)",
    bound?.record_type === "post" && Number(bound.record_id) === 1 && bound.name === "body");
  await sleep(300);
  check(`a never hears its own change relayed back (heard ${a.heard.updates})`, a.heard.updates === 0);
  // At least once, not exactly once: the client resends a change that isn't
  // acked within a second, and the server relays the resend too. Applying an
  // update twice is harmless. A slow first request on CI did exactly that.
  check(`b hears a's change (heard ${b.heard.updates})`, b.heard.updates >= 1);

  type(vb, " world");
  await waitFor("a sees b's typing", () => va.text() === "hello world");

  const c = await client("c");
  const vc = c.open(1);
  await waitFor("a late joiner loads the document from the store", () => vc.text() === "hello world");

  va.session.provider.awareness.setLocalState({ user: { name: "A" } });
  await waitFor("b sees a's presence, whispered through Reverb", () =>
    [...vb.session.provider.awareness.getStates().values()].some((state) => state?.user?.name === "A"));

  // b drops off; a keeps typing; b reconnects and catches up from the store.
  b.echo.connector.pusher.disconnect();
  await waitFor("b notices it is offline", () => !live(vb));
  type(va, "!");
  await sleep(300);
  check("b missed the change while offline", vb.text() === "hello world");
  b.echo.connector.pusher.connect();
  await waitFor("b catches up after reconnecting", () => vb.text() === "hello world!", 15_000);

  // A paste bigger than Reverb's default 10 KB publish limit.
  type(va, "x".repeat(12_000));
  await waitFor("a large paste reaches b", () => vb.text().length === "hello world!".length + 12_000, 15_000);
  await waitFor("a large paste is acknowledged", () => !va.session.provider.hasPending, 15_000);

  // Keystrokes one at a time, past the compaction threshold.
  for (const char of "compaction-threshold") {
    type(va, char);
    await waitFor(`'${char}' is acknowledged`, () => !va.session.provider.hasPending);
  }
  const expected = va.text();
  await waitFor("b sees every keystroke", () => vb.text() === expected);
  const [doc] = sql(`SELECT count(*) AS n FROM y_documents WHERE id = ${DOCUMENT} AND state IS NOT NULL`);
  const [tail] = sql(`SELECT count(*) AS n FROM ${tailOf(DOCUMENT)}`);
  check(`the tail folded into a snapshot (${tail.n} rows left, threshold ${COMPACT_EVERY})`, Number(doc.n) === 1 && Number(tail.n) < COMPACT_EVERY);
  if (INSERT_ONLY_LOG) {
    const [log] = sql(`SELECT count(*) AS n FROM y_document_updates WHERE document_id = ${DOCUMENT}`);
    const [folded] = sql(`SELECT count(*) AS n FROM y_documents WHERE id = ${DOCUMENT} AND folded IS NOT NULL`);
    check(`the insert-only log recorded what the snapshot folded, and deleted nothing (${log.n} rows in the log)`,
      Number(folded.n) === 1 && Number(log.n) > Number(tail.n));
  }
  const d = await client("d");
  const vd = d.open(1);
  await waitFor("a joiner after compaction loads the whole document", () => vd.text() === expected);

  const m = await client("mallory", "mallory@example.com");
  const other = m.open(2);
  await waitFor("another post's document opens empty", () => other.session.provider.status === "synced");
  check("documents stay apart", other.text() === "");

  // Mallory's page asks for the other team's post anyway.
  const barred = m.open(1);
  await waitFor("a page that opens a post it may not edit is told so (403)", () => barred.refused === 403);
  check("and its session is blocked", barred.session.state === "blocked");

  // LATENCY=1: time keystrokes between two clients on one document.
  if (process.env.LATENCY) {
    const ta = (await client("ta")).open(3);
    const tb = (await client("tb")).open(3);
    await waitFor("the timing clients open", () => live(ta) && live(tb));
    await measureLatency(`laravel HTTP + Reverb (${BACKEND})`, ta, tb);
  }

  // Grace leaves the team while her page is still open. Her very next change
  // is refused, because every change goes through the policy.
  check("while on the team, Grace may join the channel (200)", (await b.tab.join(1)) === 200);
  const before = va.text();
  exec("UPDATE users SET team_id = 2 WHERE email = 'grace@example.com'");
  type(vb, " (Grace, after leaving)");
  await waitFor("after leaving the team, Grace's next change is refused (403)", () => vb.refused === 403);
  check("her session is blocked", vb.session.state === "blocked");
  await sleep(500);
  check("nobody else received that change", va.text() === before);
  const late = (await client("late")).open(1);
  await waitFor("and it was never stored", () => late.session.provider.status === "synced" && late.text() === before);
  check("she can't open the document again (403)", (await b.tab.open(1)) === 403);
  check("and can't rejoin the post's channel (403)", (await b.tab.join(1)) === 403);

  for (const c of clients) c.echo?.disconnect();
});
