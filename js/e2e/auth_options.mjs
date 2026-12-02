// SPIKE: compare three ways to authorize a document's sync requests, from
// real browser pages, and see how short-lived a grant or signed URL can be.
//
//   MODE=grant|signed|session GRANT_TTL=5 DURATION=20 node e2e/auth_options.mjs
//
// Two people open the same post. One types a character every 100 ms for
// DURATION seconds while the grant (or signed URL) keeps expiring, and the
// script reports how long each keystroke took to be saved.
import { chromium } from "playwright";
import { APP, BACKEND, exec, startApp } from "./app.mjs";
import { check, run, waitFor } from "./harness.mjs";

const MODE = process.env.MODE ?? "grant";
const TTL = Number(process.env.GRANT_TTL ?? 3600);
const DURATION = Number(process.env.DURATION ?? 20) * 1000;
// REVOKE_AT=5 takes the typist off the post's team that many seconds in, to
// see how long their changes keep being accepted.
const REVOKE_AT = process.env.REVOKE_AT ? Number(process.env.REVOKE_AT) * 1000 : null;

await startApp({ page: true });
const browser = await chromium.launch({ executablePath: process.env.BROWSER_PATH || undefined });

async function person(email, counts) {
  const context = await browser.newContext();
  const page = await context.newPage();
  page.on("response", (response) => {
    const path = new URL(response.url()).pathname;
    if (/\/(grant|signed)$/.test(path)) counts.grants++;
    if ([401, 403, 419].includes(response.status())) counts.refused++;
    if (/\/(yrby\/|sync$)/.test(path) || path.endsWith("/sync")) counts.syncs++;
  });
  await page.goto(`${APP}/posts/1?mode=${MODE}`);
  await page.fill("#email", email);
  await page.fill("#password", "password");
  await page.click("button[type=submit]");
  await page.waitForLoadState("load");
  // Signing in lands on the post without the query string, so go again.
  await page.goto(`${APP}/posts/1?mode=${MODE}`);
  return page;
}
const synced = (page) => async () => (await page.textContent("#status")) === "synced";
const pct = (xs, p) => [...xs].sort((a, b) => a - b)[Math.min(xs.length - 1, Math.floor(p * xs.length))];

await run(`auth option ${MODE}, ttl ${TTL}s (${BACKEND})`, async () => {
  const counts = { grants: 0, refused: 0, syncs: 0 };
  const other = { grants: 0, refused: 0, syncs: 0 };
  const ada = await person("ada@example.com", counts);
  const grace = await person("grace@example.com", other);
  await waitFor("both open the document", async () => (await synced(ada)()) && (await synced(grace)()));

  await ada.locator("#editor .tiptap").click();
  await ada.keyboard.type("hello");
  await waitFor("typing reaches the other person", async () =>
    (await grace.evaluate(() => window.yrby.editor.getText())) === "hello");

  // Count from here: the page load and first sync aren't what's being measured.
  Object.assign(counts, { grants: 0, refused: 0, syncs: 0 });
  let revokedAt = null;
  const typingStarted = Date.now();
  if (REVOKE_AT !== null) {
    setTimeout(() => {
      exec("UPDATE users SET team_id = 2 WHERE email = 'ada@example.com'");
      revokedAt = Date.now() - typingStarted;
    }, REVOKE_AT);
  }
  const samples = await ada.evaluate(async ([duration, gap, patience]) => {
    const { session } = window.yrby;
    const text = session.doc.getText("probe");
    const saved = () => new Promise((resolve) => {
      if (!session.hasPending) return resolve(true);
      const giveUp = setTimeout(() => { off(); resolve(false); }, patience);
      const off = session.provider.onStatusChange(() => {
        if (!session.hasPending) { clearTimeout(giveUp); off(); resolve(true); }
      });
    });
    const out = [];
    const start = performance.now();
    while (performance.now() - start < duration) {
      const t0 = performance.now();
      text.insert(text.length, "x");
      const ok = await saved();
      out.push({ at: t0 - start, ms: performance.now() - t0, ok });
      if (!ok) break;
      await new Promise((resolve) => setTimeout(resolve, gap));
    }
    return { out, length: text.length, state: session.state };
  }, [DURATION, 100, REVOKE_AT === null ? 15_000 : 4_000]);

  if (REVOKE_AT !== null) {
    const lastSaved = samples.out.filter((sample) => sample.ok).at(-1);
    const stopped = samples.out.some((sample) => !sample.ok);
    console.log(`REVOKE mode=${MODE} ttl=${TTL}s revoked at ${(revokedAt / 1000).toFixed(1)}s; ` +
      (stopped
        ? `last change accepted at ${(lastSaved.at / 1000).toFixed(1)}s, so ${((lastSaved.at - revokedAt) / 1000).toFixed(1)}s after; session ${samples.state}`
        : `changes were still being accepted when typing stopped at ${(DURATION / 1000).toFixed(0)}s`));
    await browser.close();
    return;
  }

  const ms = samples.out.map((sample) => sample.ms);
  const slow = samples.out.filter((sample) => sample.ms > 50);
  check(`every keystroke was saved (${samples.out.length} typed, session ${samples.state})`,
    samples.out.every((sample) => sample.ok) && samples.state === "open");
  await waitFor("the other person has every keystroke", async () =>
    (await grace.evaluate(() => window.yrby.session.doc.getText("probe").length)) === samples.length, 20_000);

  console.log(`RESULT mode=${MODE} ttl=${TTL}s keystrokes=${ms.length} ` +
    `p50=${pct(ms, 0.5).toFixed(1)}ms p95=${pct(ms, 0.95).toFixed(1)}ms p99=${pct(ms, 0.99).toFixed(1)}ms max=${Math.max(...ms).toFixed(0)}ms ` +
    `over50ms=${slow.length} newGrants=${counts.grants} refused=${counts.refused}`);
  if (slow.length) console.log(`SLOW ${slow.slice(0, 12).map((s) => `${(s.at / 1000).toFixed(1)}s:${s.ms.toFixed(0)}ms`).join(" ")}`);
  await browser.close();
});
