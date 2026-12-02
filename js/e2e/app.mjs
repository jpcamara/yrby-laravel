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
export const BACKEND = process.env.E2E_DB === "postgres" ? "postgres" : "sqlite";
export const COMPACT_EVERY = 16;
const scratch = mkdtempSync(path.join(tmpdir(), "yrby-laravel-"));
const SQLITE = path.join(scratch, "e2e.sqlite");
const PG_URL = process.env.PG_URL || "postgres://yrby@127.0.0.1:55433";
const PG_DATABASE = `yrby_laravel_e2e_${process.pid}`;
const DATABASE_URL = BACKEND === "postgres" ? `${PG_URL}/${PG_DATABASE}` : `sqlite://${SQLITE}?mode=rwc`;
// The scripts end with process.exit, so clean up there.
process.on("exit", () => {
  rmSync(scratch, { recursive: true, force: true });
  if (BACKEND === "postgres") psql("postgres", `DROP DATABASE IF EXISTS ${PG_DATABASE} WITH (FORCE)`);
});

const env = {
  APP_ENV: "local",
  APP_DEBUG: "true",
  APP_KEY: `base64:${randomBytes(32).toString("base64")}`,
  APP_URL: APP,
  LOG_CHANNEL: "stderr",
  BCRYPT_ROUNDS: "4",
  YRBY_SECRET: randomBytes(32).toString("hex"),
  YRBY_COMPACT_EVERY: String(COMPACT_EVERY),
  DB_CONNECTION: BACKEND,
  DATABASE_URL,
  CACHE_STORE: "memory",
  SESSION_DRIVER: "memory",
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

function psql(database, query) {
  return execFileSync("psql", [`${PG_URL}/${database}`, "-At", "-c", query], { encoding: "utf8" });
}
/** Rows from the app's database, read directly. */
export const sql = (query) => {
  if (BACKEND === "postgres") return JSON.parse(psql(PG_DATABASE, `SELECT coalesce(json_agg(t), '[]') FROM (${query}) t`));
  const out = execFileSync("sqlite3", ["-json", SQLITE, query], { encoding: "utf8" }).trim();
  return out ? JSON.parse(out) : [];
};
export const documentId = (post) => `(SELECT id FROM y_documents WHERE key = 'posts/${post}/body')`;

/** Build the demo (and its page's JavaScript when `page` is set), then migrate, seed and start it. */
export async function startApp({ page = false } = {}) {
  console.log("building examples/demo...");
  execFileSync("cargo", ["build", "-q"], { cwd: app, stdio: "inherit", env: { ...process.env, CARGO_TARGET_DIR: TARGET } });
  if (page) {
    execFileSync("npm", ["install", "--silent"], { cwd: app, stdio: "inherit" });
    execFileSync("npm", ["run", "-s", "build"], { cwd: app, stdio: "inherit" });
  }
  const binary = path.join(TARGET, "debug", "yrby-laravel-demo");
  const run = (...args) => execFileSync(binary, args, { cwd: app, env: { ...process.env, ...env }, stdio: verbose ? "inherit" : "ignore" });
  if (BACKEND === "postgres") psql("postgres", `CREATE DATABASE ${PG_DATABASE}`);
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

  /** The app's grant for a post, or the refusal's status. */
  async grant(post) {
    const response = await this.fetch(`/posts/${post}/grant`, { headers: { accept: "application/json" } });
    return response.ok ? (await response.json()).grant : { refused: response.status };
  }
}
