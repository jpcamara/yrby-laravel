// End-to-end, in real browser pages, for examples/live: the app behind
// yrby.dev/laravel. The app runs the way it does there, behind a proxy that
// serves it and Reverb under paths of one origin and strips them:
//
//   /laravel, /laravel/* -> the app
//   /laravel/reverb/*    -> Reverb, WebSocket included
//
// Run from js/ after `npm run build`:
//
//   npm run e2e:live
import { execFileSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import http from "node:http";
import net from "node:net";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import path from "node:path";
import { chromium } from "playwright";
import { check, healthy, run, start, verbose, waitFor } from "./harness.mjs";

const app = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../examples/live");
const TARGET = process.env.CARGO_TARGET_DIR || path.join(app, "target");
const PORT = Number(process.env.HTTP_PORT || 5173);
const APP_PORT = PORT + 1000;
const WS_PORT = PORT + 2000;
const SITE = `http://127.0.0.1:${PORT}`;
const scratch = mkdtempSync(path.join(tmpdir(), "yrby-laravel-live-"));
const SQLITE = path.join(scratch, "live.sqlite");
process.on("exit", () => rmSync(scratch, { recursive: true, force: true }));

const env = {
  APP_ENV: "local",
  APP_KEY: `base64:${randomBytes(32).toString("base64")}`,
  APP_URL: SITE,
  LOG_CHANNEL: "stderr",
  DB_CONNECTION: "sqlite",
  DATABASE_URL: `sqlite://${SQLITE}?mode=rwc`,
  BROADCAST_CONNECTION: "reverb",
  REVERB_APP_ID: "1",
  REVERB_APP_KEY: "yrby-live-key",
  REVERB_APP_SECRET: randomBytes(16).toString("hex"),
  // Where the app publishes, straight to Reverb.
  REVERB_HOST: "127.0.0.1",
  REVERB_PORT: String(WS_PORT),
  REVERB_SCHEME: "http",
  REVERB_SERVER_HOST: "127.0.0.1",
  REVERB_SERVER_PORT: String(WS_PORT),
  // Where browsers reach it, through the proxy.
  YRBY_REVERB_URL: `${SITE}/laravel/reverb`,
  LIVE_PREFIX: "/laravel",
  // Look for rooms to delete on every visit to the front page.
  LIVE_SWEEP_EVERY: "0",
  SERVER_HOST: "127.0.0.1",
  SERVER_PORT: String(APP_PORT),
};

// The proxy: what Caddy's `handle_path` does for the two paths. The longer
// one is tried first.
const routes = [["/laravel/reverb", WS_PORT], ["/laravel", APP_PORT]];
const upstream = (url) => {
  for (const [prefix, port] of routes) {
    if (url === prefix || url.startsWith(`${prefix}/`) || url.startsWith(`${prefix}?`)) {
      return { port, path: url.slice(prefix.length) || "/" };
    }
  }
  return null;
};
const proxy = http.createServer((request, response) => {
  const to = upstream(request.url);
  if (!to) return response.writeHead(404).end();
  const forwarded = { ...request.headers, "x-forwarded-for": request.socket.remoteAddress, "x-forwarded-proto": "http" };
  const out = http.request({ host: "127.0.0.1", port: to.port, path: to.path, method: request.method, headers: forwarded }, (answer) => {
    response.writeHead(answer.statusCode, answer.headers);
    answer.pipe(response);
  });
  out.on("error", () => response.writeHead(502).end());
  request.pipe(out);
});
proxy.on("upgrade", (request, socket, head) => {
  const to = upstream(request.url);
  if (!to) return socket.destroy();
  const out = net.connect(to.port, "127.0.0.1", () => {
    const headers = Object.entries(request.headers).map(([name, value]) => `${name}: ${value}`).join("\r\n");
    out.write(`${request.method} ${to.path} HTTP/1.1\r\n${headers}\r\n\r\n`);
    out.write(head);
    socket.pipe(out).pipe(socket);
  });
  out.on("error", () => socket.destroy());
  socket.on("error", () => out.destroy());
});

console.log("building examples/live...");
execFileSync("cargo", ["build", "-q"], { cwd: app, stdio: "inherit", env: { ...process.env, CARGO_TARGET_DIR: TARGET } });
execFileSync("npm", ["install", "--silent"], { cwd: app, stdio: "inherit" });
execFileSync("npm", ["run", "-s", "build"], { cwd: app, stdio: "inherit" });
const binary = path.join(TARGET, "debug", "yrby-laravel-live");
execFileSync(binary, ["migrate"], { cwd: app, env: { ...process.env, ...env }, stdio: verbose ? "inherit" : "ignore" });
start("reverb", binary, ["reverb:start"], { cwd: app, env });
start("app", binary, [], { cwd: app, env });
await new Promise((resolve) => proxy.listen(PORT, "127.0.0.1", resolve));

const browser = await chromium.launch({ executablePath: process.env.BROWSER_PATH || undefined });
const errors = [];
const watch = (name, page) => page.on("pageerror", (error) => errors.push(`${name}: ${error.message}`));
const sqlite = (query) => execFileSync("sqlite3", ["-cmd", ".timeout 5000", SQLITE, query], { encoding: "utf8" }).trim();
const text = (page) => page.evaluate(() => window.yrby?.editor.getText() ?? null);
const saved = (page) => async () => (await page.textContent("#status")) === "saved";
const room = (page) => page.getAttribute("#share", "href");
async function typeInto(page, words) {
  await page.locator("#editor .tiptap").click();
  await page.keyboard.press("ControlOrMeta+End");
  await page.keyboard.type(words);
}

await run("the live demo runs under a path of the site (sqlite, Reverb)", async () => {
  await healthy(`${SITE}/laravel/up`);
  // The page is the app's front page, under the site's path. A visit gets a
  // room of its own with no redirect.
  const context = await browser.newContext();
  const first = await context.newPage();
  watch("the first window", first);
  const landed = await first.goto(`${SITE}/laravel`);
  check(`the page is served at the site's path (${landed.status()} ${new URL(first.url()).pathname})`,
    landed.status() === 200 && new URL(first.url()).pathname === "/laravel");
  const path = await room(first);
  check(`a visit gets a room of its own (${path})`, /^\/laravel\/r\/[A-Za-z0-9_-]{6,24}$/.test(path));
  await waitFor("the page opens the room's document", saved(first));
  check("the page's code sample is highlighted by the app", (await first.locator('pre[lang="rust"] span[style*="color"]').count()) > 1);

  // The room's link, opened in another window, is the same room.
  const second = await (await browser.newContext()).newPage();
  watch("the second window", second);
  await second.goto(SITE + path);
  check("the room's link shows the same room", (await room(second)) === path);
  await waitFor("another window opens the same room", saved(second));

  await typeInto(first, "Hello from one window.");
  await waitFor("the other window sees what the first types", async () => (await text(second)) === "Hello from one window.");
  await typeInto(second, " And back.");
  let both = "Hello from one window. And back.";
  await waitFor("the first sees what the other types", async () => (await text(first)) === both);
  await waitFor("each shows the other's caret, with a name on it", async () =>
    (await first.locator("#editor .collaboration-carets__label").count()) === 1 &&
    (await second.locator("#editor .collaboration-carets__label").count()) === 1);
  await waitFor("and names who else is here", async () => (await first.textContent("#people")) !== "just you");
  // No label is cut off: a button is as wide as what it says.
  check("the toolbar's buttons fit their labels", await first.$$eval("#editor-toolbar button", (buttons) =>
    buttons.every((button) => button.scrollWidth <= button.clientWidth + 1)));
  await first.click("#editor-toolbar [data-command=highlight]");
  await first.keyboard.type(" Marked.");
  await waitFor("the toolbar formats what is typed next, and the other window gets it", async () =>
    (await second.evaluate(() => window.yrby.editor.getHTML())).includes("<mark> Marked.</mark>"));
  await first.click("#editor-toolbar [data-command=highlight]");
  both = await text(first);
  await waitFor("and the same text", async () => (await text(second)) === both);
  await waitFor("everything is saved", async () => (await saved(first)()) && (await saved(second)()));

  const key = `live/${path.split("/").pop()}`;
  check("the room is one document, with a key of its own", sqlite(`SELECT key FROM y_documents`) === key);
  check("the app sets no cookies on the site's origin", (await context.cookies()).length === 0);

  // A reload of the room comes back from the database.
  await second.reload();
  await waitFor("a reload loads the room from the database", async () => (await text(second)) === both);

  // A visit to the front page deletes the rooms nobody has written in for
  // a day, and no others.
  const rooms = () => sqlite("SELECT count(*) FROM y_documents");
  await fetch(`${SITE}/laravel`);
  check("a room written in today is kept", rooms() === "1");
  const before = "strftime('%Y-%m-%d %H:%M:%f', 'now', '-2 days')";
  sqlite(`UPDATE y_documents SET updated_at = ${before}`);
  await fetch(`${SITE}/laravel`);
  check("so is one whose last change is recent, whatever its snapshot's date", rooms() === "1");
  sqlite(`UPDATE y_document_updates SET created_at = ${before}`);
  sqlite(`INSERT INTO y_documents (key, created_at, updated_at) VALUES ('post/1/body', ${before}, ${before})`);
  await fetch(`${SITE}/laravel`);
  const left = sqlite("SELECT group_concat(key) FROM y_documents");
  check(`a room untouched for a day is deleted, with its changes, and nothing else is (${left})`,
    left === "post/1/body" && sqlite("SELECT count(*) FROM y_document_updates") === "0");

  // A room past its size limit is refused.
  sqlite(`INSERT INTO y_documents (key, state, created_at, updated_at) VALUES ('${key}', zeroblob(300000), ${before}, ${before})`);
  const full = await fetch(`${SITE}${path}/body`, { method: "POST", headers: { "content-type": "application/json", accept: "application/json" }, body: JSON.stringify({ op: "open" }) });
  check(`a room past its size limit is refused (${full.status})`, full.status === 403);
  // A name that can't be a room is a 404.
  const bad = await fetch(`${SITE}/laravel/r/no.dots`);
  check(`a name that can't be a room is a 404 (${bad.status})`, bad.status === 404);

  check(`no page threw an error${errors.length ? `: ${errors.join("; ")}` : ""}`, errors.length === 0);
  await browser.close();
  proxy.close();
});
