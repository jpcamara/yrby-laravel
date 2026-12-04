// Builds and runs examples/demo for the end-to-end scripts: the app, its own
// Reverb, and a fresh database with the demo's seed data (Ada and Grace on
// team 1 with posts 1 and 3, Mallory on team 2 with post 2).
import { execFileSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import path from "node:path";
import { healthy, sleep, start, verbose } from "./harness.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const app = path.resolve(here, "../../examples/demo");
const TARGET = process.env.CARGO_TARGET_DIR || path.join(app, "target");
const HTTP_PORT = Number(process.env.HTTP_PORT || 5171);
export const WS_PORT = Number(process.env.WS_PORT || 8171);
export const APP = `http://127.0.0.1:${HTTP_PORT}`;
export const REVERB_KEY = "yrby-e2e-key";
export const BACKEND = ["postgres", "mysql", "mariadb"].includes(process.env.E2E_DB) ? process.env.E2E_DB : "sqlite";
const MYSQL = BACKEND === "mysql" || BACKEND === "mariadb";
// Low, so the short suites reach a compaction. YRBY_COMPACT_EVERY sets another, such as the package's default of 64.
export const COMPACT_EVERY = Number(process.env.YRBY_COMPACT_EVERY || 16);
// E2E_INSERT_ONLY_LOG=1 runs on Postgres with the tail as an insert-only log
// (yrby_laravel::insert_only_log): the demo's last migration installs it when
// it sees the variable. YRBY_ROTATE_LOG_EVERY, which the app reads, sets how
// often the log rotates (every 4096 changes unless it says otherwise).
const WANTS_LOG = !!process.env.E2E_INSERT_ONLY_LOG && process.env.E2E_INSERT_ONLY_LOG !== "0";
export const INSERT_ONLY_LOG = WANTS_LOG && BACKEND === "postgres";
if (WANTS_LOG && !INSERT_ONLY_LOG) console.log(`E2E_INSERT_ONLY_LOG is for Postgres, so it is ignored on ${BACKEND}`);
const scratch = mkdtempSync(path.join(tmpdir(), "yrby-laravel-"));
const SQLITE = path.join(scratch, "e2e.sqlite");
const PG_URL = process.env.PG_URL || "postgres://yrby@127.0.0.1:55433";
// MYSQL_URL names a MySQL or MariaDB server, such as mysql://root@127.0.0.1:3306.
const MYSQL_URL = new URL(process.env.MYSQL_URL || "mysql://root@127.0.0.1:3306");
const DATABASE = `yrby_laravel_e2e_${process.pid}`;
const DATABASE_URL = {
  // E2E_SQLITE adds settings to the URL, such as journal_mode=wal&synchronous=normal.
  sqlite: `sqlite://${SQLITE}?mode=rwc${process.env.E2E_SQLITE ? `&${process.env.E2E_SQLITE}` : ""}`,
  postgres: `${PG_URL}/${DATABASE}`,
  mysql: `${MYSQL_URL.href.replace(/\/$/, "")}/${DATABASE}`,
  mariadb: `${MYSQL_URL.href.replace(/^mysql:/, "mariadb:").replace(/\/$/, "")}/${DATABASE}`,
}[BACKEND];
// The scripts end with process.exit, so clean up there.
process.on("exit", () => {
  rmSync(scratch, { recursive: true, force: true });
  if (BACKEND === "postgres") psql("postgres", `DROP DATABASE IF EXISTS ${DATABASE} WITH (FORCE)`);
  if (MYSQL) mysql("", `DROP DATABASE IF EXISTS ${DATABASE}`);
});

const env = {
  APP_ENV: "local",
  APP_DEBUG: "true",
  APP_KEY: `base64:${randomBytes(32).toString("base64")}`,
  APP_URL: APP,
  LOG_CHANNEL: "stderr",
  BCRYPT_ROUNDS: "4",
  YRBY_COMPACT_EVERY: String(COMPACT_EVERY),
  E2E_INSERT_ONLY_LOG: INSERT_ONLY_LOG ? "1" : "",
  DB_CONNECTION: BACKEND,
  DATABASE_URL,
  CACHE_STORE: "memory",
  // Sessions in the database, as the demo's .env.example has them: every
  // change reads the session, so the tests should pay what an app pays.
  SESSION_DRIVER: process.env.SESSION_DRIVER ?? "database",
  QUEUE_CONNECTION: "sync",
  BROADCAST_CONNECTION: "reverb",
  REVERB_APP_ID: "1",
  REVERB_APP_KEY: REVERB_KEY,
  REVERB_APP_SECRET: randomBytes(16).toString("hex"),
  REVERB_HOST: "127.0.0.1",
  REVERB_PORT: String(WS_PORT),
  REVERB_SCHEME: "http",
  REVERB_SERVER_HOST: "127.0.0.1",
  REVERB_SERVER_PORT: String(WS_PORT),
  SERVER_HOST: "127.0.0.1",
  SERVER_PORT: String(HTTP_PORT),
};

// Room for a large document read back as hex.
const BIG = 512 * 1024 * 1024;

function psql(database, query) {
  return execFileSync("psql", [`${PG_URL}/${database}`, "-At", "-c", query], { encoding: "utf8", maxBuffer: BIG });
}
// The mysql client, against either server. Its batch output is tab-separated
// with a header row.
function mysql(database, query) {
  const args = ["-h", MYSQL_URL.hostname, "-P", MYSQL_URL.port || "3306", "-u", decodeURIComponent(MYSQL_URL.username || "root")];
  if (MYSQL_URL.password) args.push(`-p${decodeURIComponent(MYSQL_URL.password)}`);
  if (database) args.push(database);
  return execFileSync("mysql", [...args, "--batch", "-e", query], { encoding: "utf8", maxBuffer: BIG });
}
function mysqlRows(query) {
  const [header, ...lines] = mysql(DATABASE, query).trim().split("\n");
  if (!header) return [];
  const names = header.split("\t");
  return lines.map((line) => Object.fromEntries(line.split("\t").map((value, i) => [names[i], value])));
}
/** Rows from the app's database, read directly. Numbers may come back as strings. */
export const sql = (query) => {
  if (MYSQL) return mysqlRows(query);
  if (BACKEND === "postgres") return JSON.parse(psql(DATABASE, `SELECT coalesce(json_agg(t), '[]') FROM (${query}) t`));
  // The app writes to the same file on every request (its sessions live
  // there too), so wait for the lock, as `exec` does.
  const out = execFileSync("sqlite3", ["-json", "-cmd", ".timeout 5000", SQLITE, query], { encoding: "utf8", maxBuffer: BIG }).trim();
  return out ? JSON.parse(out) : [];
};
/** Run a statement that changes the app's database. */
export const exec = (statement) => {
  if (MYSQL) mysql(DATABASE, statement);
  else if (BACKEND === "postgres") psql(DATABASE, statement);
  // The app is writing to the same file, so wait for the lock.
  else execFileSync("sqlite3", ["-cmd", ".timeout 5000", SQLITE, statement]);
};
// `key` is a reserved word in MySQL, so it is quoted the way each database wants.
const KEY = MYSQL ? "`key`" : '"key"';
/**
 * Hold a REPEATABLE READ transaction open on the app's database until the
 * script ends, the way a long report or a stuck session would. While it is
 * open, PostgreSQL can't remove a row deleted after it began.
 */
export function holdTransaction() {
  if (BACKEND !== "postgres") return false;
  start("hold", "psql", [`${PG_URL}/${DATABASE}`, "-c",
    "BEGIN ISOLATION LEVEL REPEATABLE READ; SELECT count(*) FROM y_documents; SELECT pg_sleep(86400);"]);
  return true;
}

export const documentId = (post) => `(SELECT id FROM y_documents WHERE ${KEY} = 'post/${post}/body')`;
/**
 * A document's tail, to select from: its update rows. With the insert-only
 * log those are the rows no snapshot has folded. The folded ones stay in the
 * table until a rotation, and nothing reads them.
 */
export const tailOf = (document) => INSERT_ONLY_LOG
  ? `(SELECT u.id, u.payload FROM y_document_updates u JOIN y_documents d ON d.id = u.document_id
       WHERE u.document_id = ${document} AND (d.folded IS NULL OR NOT pg_visible_in_snapshot(u.txid, d.folded))) tail`
  : `(SELECT id, payload FROM y_document_updates WHERE document_id = ${document}) tail`;

/** Build the demo (and its page's JavaScript when `page` is set), then migrate, seed and start it. */
export async function startApp({ page = false } = {}) {
  console.log("building examples/demo...");
  // E2E_RELEASE=1 builds with optimizations, for timing and load.
  const release = !!process.env.E2E_RELEASE;
  execFileSync("cargo", ["build", "-q", ...(release ? ["--release"] : [])], { cwd: app, stdio: "inherit", env: { ...process.env, CARGO_TARGET_DIR: TARGET } });
  if (page) {
    execFileSync("npm", ["install", "--silent"], { cwd: app, stdio: "inherit" });
    execFileSync("npm", ["run", "-s", "build"], { cwd: app, stdio: "inherit" });
  }
  const binary = path.join(TARGET, release ? "release" : "debug", "yrby-laravel-demo");
  const run = (...args) => execFileSync(binary, args, { cwd: app, env: { ...process.env, ...env }, stdio: verbose ? "inherit" : "ignore" });
  if (BACKEND === "postgres") psql("postgres", `CREATE DATABASE ${DATABASE}`);
  if (MYSQL) mysql("", `CREATE DATABASE ${DATABASE}`);
  run("migrate");
  run("db:seed");
  start("reverb", binary, ["reverb:start"], { cwd: app, env });
  start("app", binary, [], { cwd: app, env });
  await healthy(`${APP}/up`);
  await sleep(500);
}

/**
 * A browser tab's worth of state for a Node client: its cookies, and the CSRF
 * token Laravel hands out in the XSRF-TOKEN cookie.
 */
export class Tab {
  #cookies = new Map();

  get cookie() { return [...this.#cookies].map(([name, value]) => `${name}=${value}`).join("; "); }
  get xsrf() { return decodeURIComponent(this.#cookies.get("XSRF-TOKEN") ?? ""); }

  async fetch(pathname, { headers = {}, ...options } = {}) {
    const response = await fetch(`${APP}${pathname}`, {
      redirect: "manual",
      ...options,
      headers: { cookie: this.cookie, "x-xsrf-token": this.xsrf, ...headers },
    });
    for (const cookie of response.headers.getSetCookie()) {
      const [pair] = cookie.split(";");
      this.#cookies.set(pair.slice(0, pair.indexOf("=")), pair.slice(pair.indexOf("=") + 1));
    }
    return response;
  }

  /** Sign in through the login form's route. */
  async signIn(email, password = "password") {
    await this.fetch("/login");
    const response = await this.fetch("/login", {
      method: "POST",
      headers: { "content-type": "application/x-www-form-urlencoded" },
      body: new URLSearchParams({ email, password }),
    });
    if (response.status !== 302 || response.headers.get("location")?.endsWith("/login")) {
      throw new Error(`sign-in as ${email} failed: ${response.status} -> ${response.headers.get("location")}`);
    }
    return this;
  }

  /** The status of asking the post's route to let a socket join its channel, as the browser package does. */
  async join(post) {
    const response = await this.fetch(`/yrby/post/${post}/body`, {
      method: "POST",
      headers: { "content-type": "application/json", accept: "application/json" },
      body: JSON.stringify({ op: "subscribe", socket_id: "1.2" }),
    });
    return response.status;
  }

  /** The status of asking Laravel's own channel endpoint for the post's channel. The app registers none. */
  async joinThroughLaravel(post) {
    const response = await this.fetch("/broadcasting/auth", {
      method: "POST",
      headers: { "content-type": "application/json", accept: "application/json" },
      body: JSON.stringify({ socket_id: "1.2", channel_name: `private-yrby.post.${post}.body` }),
    });
    return response.status;
  }

  /** The status of asking to open a post's document, as the editor page does first. */
  async open(post, headers = {}) {
    const response = await this.fetch(`/yrby/post/${post}/body`, {
      method: "POST",
      headers: { "content-type": "application/json", accept: "application/json", ...headers },
      body: JSON.stringify({ op: "open" }),
    });
    return response.status;
  }
}
