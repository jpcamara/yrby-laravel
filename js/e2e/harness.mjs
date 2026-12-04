// Plumbing for the end-to-end script: checks, child processes, and timing.
import { spawn } from "node:child_process";

export const verbose = !!process.env.VERBOSE;
export const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

let failures = 0;
export const check = (label, ok) => {
  console.log(`${ok ? "ok" : "FAIL"}: ${label}`);
  if (!ok) failures++;
};
export async function waitFor(label, predicate, timeout = 10_000) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    if (await predicate()) return check(label, true);
    await sleep(50);
  }
  check(`${label} (timed out after ${timeout}ms)`, false);
}

// --- processes ---------------------------------------------------------------
const processes = new Map();
export function start(name, command, args, { env = {}, cwd } = {}) {
  const child = spawn(command, args, { cwd, env: { ...process.env, ...env }, stdio: ["ignore", "pipe", "pipe"] });
  const log = [];
  const keep = (chunk) => {
    log.push(chunk.toString());
    if (verbose) process.stdout.write(`[${name}] ${chunk}`);
  };
  child.stdout.on("data", keep);
  child.stderr.on("data", keep);
  processes.set(name, { child, log });
  return child;
}
/** A started process's id, and everything it has printed so far. */
export const pidOf = (name) => processes.get(name)?.child.pid;
export const logOf = (name) => processes.get(name)?.log.join("") ?? "";
// SIGTERM, then wait. Resolves to how the process ended and how long it took.
export async function stop(name) {
  const entry = processes.get(name);
  if (!entry) return null;
  processes.delete(name);
  if (entry.child.exitCode !== null) return { code: entry.child.exitCode, signal: null, ms: 0 };
  const started = Date.now();
  const exited = new Promise((resolve) => entry.child.once("exit", (code, signal) => resolve({ code, signal })));
  entry.child.kill("SIGTERM");
  return { ...(await exited), ms: Date.now() - started };
}
export async function healthy(url, timeout = 30_000) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    try { if ((await fetch(url)).ok) return; } catch {}
    await sleep(100);
  }
  throw new Error(`${url} never became healthy`);
}

export const type = (view, text) => {
  const content = view.session.doc.getText("content");
  content.insert(content.length, text);
};

// Run the scenarios, then tear everything down and exit with the verdict.
export async function run(summary, scenarios) {
  try {
    await scenarios();
  } catch (error) {
    failures++;
    console.error("\nerror:", error);
    for (const [name, { log }] of processes) console.error(`--- ${name} ---\n${log.join("").slice(-3000)}`);
  } finally {
    for (const name of [...processes.keys()]) await stop(name);
  }
  console.log("");
  if (failures > 0) {
    console.log(`FAILED: ${failures}`);
    process.exit(1);
  }
  console.log(`PASS: ${summary}`);
  process.exit(0);
}

// --- latency -------------------------------------------------------------------
// Type `rounds` single characters into `writer`, one at a time, and time how
// long each takes to show up in `reader` (the relay) and to be acknowledged to
// `writer` (stored). Polls on every turn of the event loop, so the resolution
// is well under a millisecond. Prints percentiles and returns them.
export async function measureLatency(label, writer, reader, { rounds = 200, warmup = 20, gapMs = 20 } = {}) {
  const relay = [];
  const ack = [];
  const turn = () => new Promise((resolve) => setImmediate(resolve));
  for (let i = 0; i < warmup + rounds; i++) {
    const before = reader.text().length;
    const t0 = performance.now();
    type(writer, "x");
    let seen = null;
    let acked = null;
    while (seen === null || acked === null) {
      const now = performance.now();
      if (seen === null && reader.text().length > before) seen = now - t0;
      if (acked === null && !writer.session.hasPending) acked = now - t0;
      if (now - t0 > 10_000) throw new Error(`${label}: keystroke ${i} timed out`);
      await turn();
    }
    if (i >= warmup) {
      relay.push(seen);
      ack.push(acked);
    }
    await sleep(gapMs);
  }
  const pct = (xs, p) => {
    const sorted = [...xs].sort((a, b) => a - b);
    return sorted[Math.min(sorted.length - 1, Math.floor(p * sorted.length))];
  };
  const row = (xs) => ["p50", "p95", "p99", "max"].map((name, i) => `${name} ${pct(xs, [0.5, 0.95, 0.99, 1][i]).toFixed(2)}ms`).join("  ");
  console.log(`LATENCY ${label} (${rounds} keystrokes)`);
  console.log(`  seen by the other client: ${row(relay)}`);
  console.log(`  acknowledged (stored):    ${row(ack)}`);
  return { relay, ack };
}
