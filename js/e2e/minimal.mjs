// End-to-end, in real browser pages, for examples/minimal: two windows open
// the one page the app has and edit its post's body together. Nobody signs in.
//
// Run from js/ after `npm run build`:
//
//   npm run e2e:minimal
import { execFileSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import path from "node:path";
import { chromium } from "playwright";
import { check, healthy, run, sleep, start, verbose, waitFor } from "./harness.mjs";

const app = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../examples/minimal");
const TARGET = process.env.CARGO_TARGET_DIR || path.join(app, "target");
const HTTP_PORT = Number(process.env.HTTP_PORT || 5172);
const WS_PORT = Number(process.env.WS_PORT || 8172);
const APP = `http://127.0.0.1:${HTTP_PORT}`;
const scratch = mkdtempSync(path.join(tmpdir(), "yrby-laravel-minimal-"));
const SQLITE = path.join(scratch, "minimal.sqlite");
process.on("exit", () => rmSync(scratch, { recursive: true, force: true }));

// What the app's .env.example sets, on ports of the test's own.
const env = {
  APP_ENV: "local",
  APP_KEY: `base64:${randomBytes(32).toString("base64")}`,
  APP_URL: APP,
  LOG_CHANNEL: "stderr",
  DB_CONNECTION: "sqlite",
  DATABASE_URL: `sqlite://${SQLITE}?mode=rwc`,
  BROADCAST_CONNECTION: "reverb",
  REVERB_APP_ID: "1",
  REVERB_APP_KEY: "yrby-minimal-key",
  REVERB_APP_SECRET: randomBytes(16).toString("hex"),
  REVERB_HOST: "127.0.0.1",
  REVERB_PORT: String(WS_PORT),
  REVERB_SCHEME: "http",
  REVERB_SERVER_HOST: "127.0.0.1",
  REVERB_SERVER_PORT: String(WS_PORT),
  SERVER_HOST: "127.0.0.1",
  SERVER_PORT: String(HTTP_PORT),
};

console.log("building examples/minimal...");
execFileSync("cargo", ["build", "-q"], { cwd: app, stdio: "inherit", env: { ...process.env, CARGO_TARGET_DIR: TARGET } });
execFileSync("npm", ["install", "--silent"], { cwd: app, stdio: "inherit" });
execFileSync("npm", ["run", "-s", "build"], { cwd: app, stdio: "inherit" });
const binary = path.join(TARGET, "debug", "yrby-laravel-minimal");
execFileSync(binary, ["migrate"], { cwd: app, env: { ...process.env, ...env }, stdio: verbose ? "inherit" : "ignore" });
start("reverb", binary, ["reverb:start"], { cwd: app, env });
start("app", binary, [], { cwd: app, env });

const browser = await chromium.launch({ executablePath: process.env.BROWSER_PATH || undefined });
const errors = [];
// A window with its own cookies, as a second person's browser has.
async function open(name) {
  const page = await (await browser.newContext()).newPage();
  page.on("pageerror", (error) => errors.push(`${name}: ${error.message}`));
  await page.goto(APP);
  return page;
}
const text = (page) => page.evaluate(() => window.yrby?.editor.getText() ?? null);
const synced = (page) => async () => (await page.evaluate(() => window.yrby?.provider.status ?? null)) === "synced";
const typeInto = async (page, words) => {
  await page.locator("#editor .tiptap").click();
  await page.keyboard.press("Control+End");
  await page.keyboard.type(words);
};
const sqlite = (query) => execFileSync("sqlite3", ["-cmd", ".timeout 5000", SQLITE, query], { encoding: "utf8" }).trim();

await run("two windows edit the minimal app's post together (sqlite, Reverb)", async () => {
  // The app has no routes but its own two, so wait on the page itself.
  await healthy(APP);
  await sleep(500);

  const first = await open("the first window");
  const second = await open("the second window");
  await waitFor("the first window opens the document", synced(first));
  await waitFor("the second window opens the document", synced(second));

  await typeInto(first, "Hello from one window.");
  await waitFor("the second window sees what the first types", async () => (await text(second)) === "Hello from one window.");
  await typeInto(second, " And from the other.");
  const both = "Hello from one window. And from the other.";
  await waitFor("the first window sees what the second types", async () => (await text(first)) === both);
  await waitFor("the first window shows the second's caret, with a name on it", async () =>
    (await first.locator("#editor .collaboration-carets__label").count()) === 1);

  await waitFor("everything is saved", async () => (await synced(first)()) && (await synced(second)()));
  const rows = sqlite(`SELECT "key" || ' ' || record_type || ' ' || record_id || ' ' || name FROM y_documents`);
  check(`the body is one document, bound to the post (${rows})`, rows === "post/1/body post 1 body");
  check("and the app has the one post", sqlite("SELECT count(*) FROM posts") === "1");

  const third = await open("a window opened later");
  await waitFor("a window opened later loads it from the database", async () => (await text(third)) === both);

  // The element gives its document back when it leaves the page, and tells
  // the editor to go first.
  await third.evaluate(() => document.querySelector("yrby-document").remove());
  await waitFor("taking the element out of the page removes its editor", () =>
    third.evaluate(() => window.yrby.editor.isDestroyed));

  check(`no page threw an error${errors.length ? `: ${errors.join("; ")}` : ""}`, errors.length === 0);
  await browser.close();
});
