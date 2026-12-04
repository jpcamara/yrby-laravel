// A soak test for examples/demo: many clients on a few documents, typing,
// deleting and pasting at random for minutes. They go offline and come back,
// leave and are replaced, and the server edits the documents too.
//
// At the end everything is brought back online and has to agree: every
// client with every other, with what the database holds, and with someone
// who joins fresh. A client that left has to find everything it wrote in
// the database. Along the way it times how long a change takes to reach
// other people and to be acknowledged, and watches the app's memory.
//
//   npm run soak
//   SOAK_CLIENTS=40 SOAK_SECONDS=600 SOAK_RATE=5 E2E_RELEASE=1 npm run soak
//   E2E_DB=postgres npm run soak
//   E2E_DB=postgres E2E_INSERT_ONLY_LOG=1 npm run soak    # with the insert-only log
//
// With the log, YRBY_ROTATE_LOG_EVERY=500 (say) rotates it often enough for
// a short run to see rotations. The app rotates every 4096 changes otherwise.
//
// SOAK_SEED repeats a run's choices (not its timing). SOAK_MAX_CHARS keeps
// each document near that many characters, by deleting more once it is
// over and leaving out the largest pastes. Without it the documents grow
// for as long as the run lasts, which is a different test: what a change
// costs as a document gets big. SOAK_PRELOAD starts each document with that
// many characters, to soak a big document at a steady size.
//
// SOAK_STEADY=1 has every client overwrite one value of its own and nothing
// else: what the documents show stays the same size however long it runs.
// SOAK_READS=1 writes nothing at all. Every "change" is a request to open
// the document again, so what is stored never changes: if the app's memory
// climbs then, it is leaking.
import { execFileSync } from "node:child_process";
import { monitorEventLoopDelay } from "node:perf_hooks";
import Echo from "laravel-echo";
import Pusher from "pusher-js";
import * as Y from "yjs";
import { openDocument } from "../dist/index.js";
import { holdTransaction, BACKEND, COMPACT_EVERY, INSERT_ONLY_LOG, Tab, documentId, exec, sql, startApp, tailOf } from "./app.mjs";
import { check, logOf, pidOf, run, sleep, waitFor } from "./harness.mjs";

const CLIENTS = Number(process.env.SOAK_CLIENTS || 20);
const SECONDS = Number(process.env.SOAK_SECONDS || 120);
const RATE = Number(process.env.SOAK_RATE || 4); // changes per client per second
const SEED = Number(process.env.SOAK_SEED || Date.now() % 1_000_000);
const MAX_CHARS = Number(process.env.SOAK_MAX_CHARS || 0);
const PRELOAD = Number(process.env.SOAK_PRELOAD || 0);
// SOAK_HOLD=1 keeps a transaction open on Postgres for the whole run, so
// rows deleted during it can't be cleaned up until it ends.
const HOLD = !!process.env.SOAK_HOLD;
const STEADY = !!process.env.SOAK_STEADY;
const READS = !!process.env.SOAK_READS;
// Team 1's posts, which Ada and Grace may edit: the two the demo seeds, and
// more of them with SOAK_POSTS, to spread the clients over more documents.
const POSTS = [1, 3];
const EXTRA_POSTS = Math.max(0, Number(process.env.SOAK_POSTS || 2) - 2);
const PEOPLE = ["ada@example.com", "grace@example.com"];

// A small seeded generator, so a run's choices can be repeated.
let seed = SEED;
const random = () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const between = (low, high) => low + Math.floor(random() * (high - low + 1));
const pick = (items) => items[Math.floor(random() * items.length)];
const ALPHABET = "abcdefghijklmnopqrstuvwxyz     \n";
const words = (length) => Array.from({ length }, () => ALPHABET[Math.floor(random() * ALPHABET.length)]).join("");

// --- what gets measured --------------------------------------------------------
const http = { requests: 0, refused: {}, failed: 0, ms: [] };
const latency = { relay: [], ack: [] };
const counts = { inserts: 0, deletes: 0, pastes: 0, reads: 0, offline: 0, replaced: 0, reviews: {} };
const refusals = [];
const memory = { app: [], reverb: [] };

// --- clients -------------------------------------------------------------------
const clients = [];
const departed = [];
let born = 0;

// A client is a signed-in browser tab with one document open. The tab
// (its cookies and its Reverb connection) outlives the document: when the
// document is closed, the same tab opens another.
async function join(post) {
  const label = `c${++born}`;
  const tab = await new Tab().signIn(PEOPLE[born % PEOPLE.length]);
  const self = { label, post, tab, echo: null, offline: false, onlineSince: performance.now(), closed: false, marks: 0 };
  self.fetch = async (url, init) => {
    const started = performance.now();
    try {
      const response = await tab.fetch(url, init);
      http.requests++;
      http.ms.push(performance.now() - started);
      if (!response.ok) http.refused[response.status] = (http.refused[response.status] ?? 0) + 1;
      return response;
    } catch (error) {
      http.failed++;
      throw error;
    }
  };
  self.connect = (reverb, authorizer) => {
    self.echo = new Echo({
      broadcaster: "reverb",
      key: reverb.key,
      wsHost: reverb.host,
      wsPort: reverb.port,
      forceTLS: false,
      enabledTransports: ["ws"],
      Pusher,
      authorizer,
    });
    return self.echo;
  };
  open(self, post);
  clients.push(self);
  return self;
}

function open(self, post) {
  const opened = openDocument(`/yrby/post/${post}/body`, {
    connect: self.connect,
    fetch: self.fetch,
    user: { name: self.label },
    onRefused: (status) => refusals.push(`${self.label}: ${status}`),
  });
  // Stamps already in the document when it opens are not timed.
  Object.assign(self, { post, opened, doc: opened.doc, session: opened.session, closed: false, onlineSince: performance.now() });

  // How long a change takes to reach someone else: each client stamps a
  // slot of a shared map now and then, and everyone else times its arrival.
  // Only counted when both ends were online the whole time.
  opened.doc.getMap("marks").observe((event, transaction) => {
    if (transaction.local) return;
    const now = performance.now();
    for (const key of event.keysChanged) {
      const mark = event.target.get(key);
      if (!mark?.online || self.offline || self.onlineSince > mark.at) continue;
      latency.relay.push(now - mark.at);
    }
  });
}

const live = (client) => ["connected", "synced"].includes(client.session.provider.status);
const text = (client) => client.doc.getText("content").toString();

// One change, chosen at random: mostly typing, sometimes deleting, now and
// then a paste, and rarely one bigger than Reverb takes in a single publish.
function change(client) {
  if (READS) {
    counts.reads++;
    void client.fetch(`/yrby/post/${client.post}/body`, {
      method: "POST",
      headers: { "content-type": "application/json", accept: "application/json" },
      body: JSON.stringify({ op: "open" }),
    }).catch(() => {});
    return;
  }
  if (STEADY) {
    client.doc.getMap("steady").set(client.label, between(0, 1_000_000));
    counts.inserts++;
    return;
  }
  const content = client.doc.getText("content");
  const at = random() < 0.7 ? content.length : between(0, content.length);
  const roll = random();
  if (MAX_CHARS && content.length > MAX_CHARS) {
    // Over the limit: mostly cut, a few lines at a time.
    if (roll < 0.6) {
      const from = between(0, content.length - 1);
      content.delete(from, Math.min(between(20, 200), content.length - from));
      counts.deletes++;
    } else {
      content.insert(at, words(between(1, 3)));
      counts.inserts++;
    }
    return;
  }
  if (roll < 0.82) {
    content.insert(at, words(between(1, 3)));
    counts.inserts++;
  } else if (roll < 0.99 && content.length > 0) {
    const from = between(0, content.length - 1);
    content.delete(from, Math.min(between(1, 6), content.length - from));
    counts.deletes++;
  } else {
    content.insert(at, words(roll > 0.9995 && !MAX_CHARS ? between(11_000, 14_000) : between(50, 400)));
    counts.pastes++;
  }
}

// Stamp the client's slot, and time how long until the server has
// acknowledged it along with anything else this client had waiting.
async function mark(client) {
  const at = performance.now();
  client.doc.getMap("marks").set(client.label, { n: ++client.marks, at, online: !client.offline });
  if (client.offline) return;
  while (client.session.hasPending) {
    if (performance.now() - at > 15_000 || client.offline || client.closed) return;
    await sleep(1);
  }
  latency.ack.push(performance.now() - at);
}

async function type(client, until) {
  let sinceMark = 0;
  while (performance.now() < until) {
    // Exponential gaps: bursts and pauses, RATE changes a second on average.
    await sleep(Math.min(5_000, (-Math.log(1 - random()) * 1000) / RATE));
    if (performance.now() >= until) break;
    // Between closing one document and opening the next.
    if (client.closed) continue;
    change(client);
    if (++sinceMark >= RATE * 2 && !READS) {
      sinceMark = 0;
      void mark(client);
    }
    // Now and then, drop the socket for a few seconds and keep typing.
    if (!client.offline && client.echo && random() < 0.004) {
      client.offline = true;
      counts.offline++;
      client.echo.connector.pusher.disconnect();
      setTimeout(() => {
        client.echo.connector.pusher.connect();
        client.onlineSince = performance.now();
        client.offline = false;
      }, between(1_000, 6_000));
    }
  }
}

// Someone closes a document and opens another one in the same tab. What
// they wrote in the one they left has to be in the database: `close` sends
// what is still unsaved.
async function replace(until) {
  while (performance.now() < until) {
    await sleep(between(4_000, 9_000));
    if (performance.now() >= until) break;
    const leaving = pick(clients.filter((client) => !client.offline && !client.closed && live(client)));
    if (!leaving) continue;
    leaving.closed = true;
    // What it had written itself, as its own clock in its state vector.
    const clock = Y.decodeStateVector(Y.encodeStateVector(leaving.doc)).get(leaving.doc.clientID) ?? 0;
    departed.push({ label: leaving.label, post: leaving.post, id: leaving.doc.clientID, clock });
    const next = pick(POSTS.filter((post) => post !== leaving.post));
    leaving.opened.close();
    counts.replaced++;
    await sleep(between(200, 1_000));
    open(leaving, next);
  }
}

// The server writes into the documents too (`posts::review`).
async function review(until) {
  const tab = await new Tab().signIn("ada@example.com");
  while (performance.now() < until) {
    await sleep(between(3_000, 7_000));
    if (performance.now() >= until) break;
    const post = pick(POSTS);
    const response = await tab.fetch(`/posts/${post}/review`, { method: "POST", headers: { accept: "application/json" } });
    if (response.ok && (await response.json()).changed) counts.reviews[post] = (counts.reviews[post] ?? 0) + 1;
    else http.refused[response.status] = (http.refused[response.status] ?? 0) + 1;
  }
}

// --- reading the outcome ---------------------------------------------------------
const ps = (name, column) => {
  try {
    return Number(execFileSync("ps", ["-o", `${column}=`, "-p", String(pidOf(name))], { encoding: "utf8" }).trim());
  } catch {
    return NaN;
  }
};
const rss = (name) => ps(name, "rss") / 1024;
const HEX = { sqlite: (column) => `hex(${column})`, postgres: (column) => `encode(${column}, 'hex')` }[BACKEND] ?? ((column) => `HEX(${column})`);
const unhex = (hex) => (hex ? Uint8Array.from(Buffer.from(hex, "hex")) : null);

// The document as the database holds it: the snapshot and every row of the
// tail, applied to a fresh Y.Doc. Nothing here goes through the app.
function stored(post) {
  const doc = new Y.Doc();
  const [row] = sql(`SELECT ${HEX("state")} AS state FROM y_documents WHERE id = ${documentId(post)}`);
  const tail = sql(`SELECT ${HEX("payload")} AS payload FROM ${tailOf(documentId(post))} ORDER BY id`);
  if (row?.state) Y.applyUpdate(doc, unhex(row.state));
  for (const { payload } of tail) Y.applyUpdate(doc, unhex(payload));
  const snapshot = row?.state ? row.state.length / 2 : 0;
  const sizes = tail.map(({ payload }) => payload.length / 2);
  const tailBytes = sizes.reduce((sum, size) => sum + size, 0);
  // The tail as it was before each client's last change arrived.
  const settled = sizes.slice(0, Math.max(0, sizes.length - CLIENTS));
  return {
    doc, tail: tail.length, tailBytes, snapshot, bytes: snapshot + tailBytes, rebuilt: Y.encodeStateAsUpdate(doc).length,
    overdue: due(settled.length, settled.reduce((sum, size) => sum + size, 0), snapshot),
  };
}
// The app's rule for when a tail is folded (`DatabaseStore::due`): once it
// has COMPACT_EVERY rows and has grown to COMPACT_PERCENT of the snapshot,
// or has COMPACT_AT_MOST rows whatever their size.
const COMPACT_PERCENT = Number(process.env.YRBY_COMPACT_PERCENT ?? 10);
const COMPACT_AT_MOST = Number(process.env.YRBY_COMPACT_AT_MOST || 1024);
function due(rows, bytes, snapshot) {
  if (rows < COMPACT_EVERY) return false;
  return COMPACT_PERCENT === 0 || rows >= COMPACT_AT_MOST || bytes * 100 >= snapshot * COMPACT_PERCENT;
}
const vector = (doc) => Y.decodeStateVector(Y.encodeStateVector(doc));
const sameVector = (a, b) => a.size === b.size && [...a].every(([id, clock]) => b.get(id) === clock);

const percentile = (values, p) => {
  const sorted = [...values].sort((a, b) => a - b);
  return sorted.length ? sorted[Math.min(sorted.length - 1, Math.floor(p * sorted.length))] : NaN;
};
const spread = (values) =>
  `p50 ${percentile(values, 0.5).toFixed(1)}ms  p95 ${percentile(values, 0.95).toFixed(1)}ms  p99 ${percentile(values, 0.99).toFixed(1)}ms  max ${percentile(values, 1).toFixed(1)}ms  (${values.length} samples)`;

// --- run ---------------------------------------------------------------------
await startApp();
for (let i = 0; i < EXTRA_POSTS; i++) {
  exec(`INSERT INTO posts (team_id, title, created_at, updated_at) VALUES (1, 'Soak ${i + 1}', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)`);
  POSTS.push(4 + i);
}
// Every client lives in this one process. When it falls behind, the times
// below measure this script and not the app, so watch how late its own
// event loop runs.
const lag = monitorEventLoopDelay({ resolution: 10 });
lag.enable();
// A reading includes the monitor's own 10 ms interval.
const late = (histogram, p) => Math.max(0, histogram.percentile(p) / 1e6 - 10);

await run(`${CLIENTS} clients soaked ${POSTS.length} documents for ${SECONDS}s (${BACKEND}${INSERT_ONLY_LOG ? " with the insert-only log" : ""}, Reverb)`, async () => {
  console.log(`soak: ${CLIENTS} clients, ${SECONDS}s, ${RATE} changes/s each, seed ${SEED}, compaction every ${COMPACT_EVERY}`);
  for (let i = 0; i < CLIENTS; i++) await join(POSTS[i % POSTS.length]);
  await waitFor("every client opens its document", () => clients.every(live), 30_000);
  if (PRELOAD) {
    for (const post of POSTS) {
      const writer = clients.find((client) => client.post === post);
      for (let written = 0; written < PRELOAD; written += 10_000) {
        writer.doc.getText("content").insert(0, words(Math.min(10_000, PRELOAD - written)));
        while (writer.session.hasPending) await sleep(5);
      }
    }
    await waitFor(`every document starts with ${PRELOAD} characters`, () => clients.every((client) => text(client).length === PRELOAD), 60_000);
  }

  if (HOLD && holdTransaction()) console.log("holding a transaction open for the whole run");
  const started = performance.now();
  const until = started + SECONDS * 1000;
  const sampler = setInterval(() => {
    memory.app.push(rss("app"));
    memory.reverb.push(rss("reverb"));
  }, 2_000);
  // Every 15 seconds: how the last 15 went, and how big things have got.
  let seen = 0;
  const progress = setInterval(() => {
    const elapsed = Math.round((performance.now() - started) / 1000);
    const recent = http.ms.slice(seen);
    seen = http.ms.length;
    const sizes = POSTS.map((post) => {
      const one = clients.find((client) => client.post === post && !client.offline);
      return one ? `${(text(one).length / 1000).toFixed(0)}k` : "?";
    }).slice(0, 4);
    console.log(`  ${String(elapsed).padStart(4)}s  ${(recent.length / 15).toFixed(0)} req/s  p50 ${percentile(recent, 0.5).toFixed(0)}ms  p95 ${percentile(recent, 0.95).toFixed(0)}ms  ` +
      `docs ${sizes.join(" ")} chars  app ${rss("app").toFixed(0)} MB ${ps("app", "%cpu").toFixed(0)}% cpu  reverb ${rss("reverb").toFixed(0)} MB  ` +
      `this script late by ${late(lag, 99).toFixed(0)}ms  refused ${JSON.stringify(http.refused)}`);
    lag.reset();
  }, 15_000);
  const whole = monitorEventLoopDelay({ resolution: 10 });
  whole.enable();

  await Promise.all([...clients.map((client) => type(client, until)), replace(until), ...(READS ? [] : [review(until)])]);
  await waitFor("every tab has a document open", () => clients.every((client) => !client.closed), 10_000);
  clearInterval(progress);
  whole.disable();
  const typed = (performance.now() - started) / 1000;

  // Everyone back online, and wait for it all to settle.
  for (const client of clients) {
    if (client.offline) client.echo.connector.pusher.connect();
    client.offline = false;
  }
  const agree = (post) => {
    const here = clients.filter((client) => client.post === post);
    return here.every((client) => text(client) === text(here[0]));
  };
  await waitFor("every client is online again", () => clients.every(live), 30_000);
  await waitFor("every change has been acknowledged", () => clients.every((client) => !client.session.hasPending), 60_000);
  await waitFor("every client of a document has the same text", () => POSTS.every(agree), 60_000);
  await sleep(2_000);
  clearInterval(sampler);

  const sizes = [];
  for (const post of POSTS) {
    const here = clients.filter((client) => client.post === post);
    const first = here[0];
    check(`post ${post}: its ${here.length} clients still agree after settling (${text(first).length} characters)`, agree(post));
    check(`post ${post}: and hold the same changes, by state vector`, here.every((client) => sameVector(vector(client.doc), vector(first.doc))));

    // Before anyone new syncs, which could put back something the server lost.
    const database = stored(post);
    check(`post ${post}: the database holds exactly that text`, database.doc.getText("content").toString() === text(first));
    check(`post ${post}: and exactly those changes`, sameVector(vector(database.doc), vector(first.doc)));
    const notes = counts.reviews[post] ?? 0;
    check(`post ${post}: every client has the ${notes} notes the server added`, here.every((client) => client.doc.getXmlFragment("default").length === notes));
    // Each client's last change may have landed while another compacted, so those are left out.
    check(`post ${post}: the tail is being folded into the snapshot (${database.tail} rows of ${(database.tailBytes / 1024).toFixed(1)} KB, ${(database.snapshot / 1024).toFixed(0)} KB snapshot)`,
      READS || (database.snapshot > 0 && !database.overdue));
    sizes.push(`post ${post}: ${text(first).length} characters showing, ${(database.bytes / 1024).toFixed(0)} KB stored, ${(database.rebuilt / 1024).toFixed(0)} KB if the document were rebuilt and encoded again`);

    const mine = departed.filter((client) => client.post === post);
    const kept = mine.filter((client) => (vector(database.doc).get(client.id) ?? 0) >= client.clock);
    check(`post ${post}: everything written by the ${mine.length} who closed it is in the database`, kept.length === mine.length);
    if (kept.length !== mine.length) {
      for (const client of mine.filter((one) => !kept.includes(one))) {
        console.log(`    ${client.label} wrote up to ${client.clock}, the database has ${vector(database.doc).get(client.id) ?? 0}`);
      }
    }
  }

  for (const post of POSTS) {
    const late = await join(post);
    await waitFor(`post ${post}: someone who joins now gets the same text`, () =>
      late.session.provider.status === "synced" && text(late) === text(clients.find((client) => client.post === post && client !== late)), 30_000);
  }

  const refused = Object.entries(http.refused);
  check(`no request was refused or failed (${http.requests} requests${refused.length ? `, ${JSON.stringify(http.refused)}` : ""}${http.failed ? `, ${http.failed} failed` : ""})`,
    refused.length === 0 && http.failed === 0);
  check(`no client was told it had lost access${refusals.length ? `: ${refusals.slice(0, 5).join(", ")}` : ""}`, refusals.length === 0);
  const trouble = `${logOf("app")}\n${logOf("reverb")}`.split("\n").filter((line) => /panicked|\bERROR\b|\s5\d\d\s+\//.test(line));
  check(`the app and Reverb logged no errors${trouble.length ? `: ${trouble.slice(0, 3).join(" | ")}` : ""}`, trouble.length === 0);

  // With RUST_LOG=info,yrby_laravel=debug the app says when it compacts.
  const compactions = [...logOf("app").matchAll(/\[yrby\] compacting.*?rows[=:]\s*(\d+)|rows[=:]\s*(\d+).*?\[yrby\] compacting/g)].map((match) => Number(match[1] ?? match[2]));
  // Each one rewrites its whole snapshot, so this is what the changes cost to store.
  const rewritten = [...logOf("app").matchAll(/\[yrby\] compacting.*?bytes[=:]\s*(\d+)/g)].reduce((sum, match) => sum + Number(match[1]), 0);
  const failedCompactions = logOf("app").split("\n").filter((line) => line.includes("compaction failed")).length;
  check(`no compaction failed${failedCompactions ? ` (${failedCompactions} did)` : ""}`, failedCompactions === 0);

  const changes = counts.inserts + counts.deletes + counts.pastes + counts.reads;
  const steady = (samples) => samples.slice(Math.floor(samples.length / 2));

  console.log(`\nSOAK ${BACKEND}: ${changes} changes in ${typed.toFixed(0)}s (${(changes / typed).toFixed(0)}/s), ${http.requests} requests (${(http.requests / typed).toFixed(0)}/s)`);
  console.log(`  ${counts.inserts} inserts, ${counts.deletes} deletes, ${counts.pastes} pastes, ${counts.offline} drops offline, ${counts.replaced} documents closed and another opened, ${Object.values(counts.reviews).reduce((a, b) => a + b, 0)} server edits`);
  if (compactions.length) {
    const rows = compactions.reduce((sum, n) => sum + n, 0);
    console.log(`  ${compactions.length} compactions, ${(rows / compactions.length).toFixed(1)} rows each on average (threshold ${COMPACT_EVERY}), ${compactions.filter((n) => n < COMPACT_EVERY).length} of them under the threshold` +
      (rewritten ? `, ${(rewritten / 1024 / 1024).toFixed(0)} MB of snapshots rewritten (${(rewritten / 1024 / changes).toFixed(1)} KB per change)` : ""));
  }
  if (failedCompactions) console.log(`  ${failedCompactions} compactions failed and were left for a later change`);
  for (const line of sizes) console.log(`  ${line}`);
  if (BACKEND === "postgres") {
    // What the tables take on disk, dead rows included, before autovacuum gets to them.
    // The insert-only log is two partitions, and the table over them holds nothing itself.
    const updates = INSERT_ONLY_LOG
      ? "pg_total_relation_size('y_document_updates_0') + pg_total_relation_size('y_document_updates_1')"
      : "pg_total_relation_size('y_document_updates')";
    const [disk] = sql(`SELECT pg_total_relation_size('y_documents') AS documents, ${updates} AS updates`);
    // Dead rows as the statistics collector last counted them, so slightly behind.
    const [dead] = sql("SELECT coalesce(sum(n_dead_tup), 0) AS rows FROM pg_stat_user_tables WHERE relname IN ('y_document_updates', 'y_document_updates_0', 'y_document_updates_1')");
    console.log(`  on disk: y_documents ${(disk.documents / 1024 / 1024).toFixed(1)} MB, y_document_updates ${(disk.updates / 1024 / 1024).toFixed(1)} MB with ${dead.rows} dead rows`);
    if (INSERT_ONLY_LOG) {
      const [log] = sql("SELECT (SELECT count(*) FROM y_document_updates) AS rows, (SELECT slot FROM y_document_updates_slot) AS slot");
      // With RUST_LOG=info,yrby_laravel=debug the app says when it rotates.
      const rotations = logOf("app").split("\n").filter((line) => line.includes("[yrby] rotated the log")).length;
      console.log(`  insert-only log: ${log.rows} rows in it, folded or not, writing to partition ${log.slot}${rotations ? `, ${rotations} rotations` : ""}`);
    }
  }
  console.log(`  a request:              ${spread(http.ms)}`);
  console.log(`  seen by someone else:   ${spread(latency.relay)}`);
  console.log(`  acknowledged (stored):  ${spread(latency.ack)}`);
  const behind = late(whole, 99);
  console.log(`  this script's own event loop: ${late(whole, 50).toFixed(0)}ms late at the median, ${behind.toFixed(0)}ms at the 99th percentile${behind > 40 ? ". It was the bottleneck: the times above are the test's, not the app's" : ""}`);
  for (const name of ["app", "reverb"]) {
    const samples = memory[name].filter(Number.isFinite);
    if (!samples.length) continue;
    console.log(`  ${name.padEnd(6)} memory: ${samples[0].toFixed(0)} MB at the start, ${Math.max(...samples).toFixed(0)} MB at most, ${samples.at(-1).toFixed(0)} MB at the end (second half: ${Math.min(...steady(samples)).toFixed(0)} to ${Math.max(...steady(samples)).toFixed(0)} MB)`);
  }
  for (const client of clients) client.opened.close();
});
