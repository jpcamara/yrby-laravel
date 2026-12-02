// End-to-end, in real browser pages: people sign in to examples/demo through
// its login form and edit a post together in the Tiptap editor on its page.
//
// This covers what a Node client can't: the browser sending the session
// cookie, Echo finding the CSRF token for its channel authorization, and an
// editor bound to the document. Needs what e2e/sync.mjs needs, plus a
// Chromium (`npx playwright install chromium`, or BROWSER_PATH for one you
// already have). Run from js/ after `npm run build`:
//
//   npm run e2e:browser
//   E2E_DB=postgres npm run e2e:browser
import { chromium } from "playwright";
import { APP, BACKEND, documentId, sql, startApp } from "./app.mjs";
import { check, run, sleep, waitFor } from "./harness.mjs";

// GRANT_TTL=2 gives the demo two-second grants, and the test then also checks
// that a page whose grant has expired gets a new one and keeps saving.
const GRANT_TTL = Number(process.env.GRANT_TTL ?? 3600);

await startApp({ page: true });
const browser = await chromium.launch({ executablePath: process.env.BROWSER_PATH || undefined });
const errors = [];

// A person: their own browser context, so their own cookies.
async function person(name) {
  const context = await browser.newContext();
  const page = await context.newPage();
  page.on("pageerror", (error) => errors.push(`${name}: ${error.message}`));
  return page;
}
async function signIn(page, email) {
  await page.fill("#email", email);
  await page.fill("#password", "password");
  await page.click("button[type=submit]");
  await page.waitForLoadState("load");
}
const editorText = (page) => page.evaluate(() => window.yrby?.editor.getText() ?? null);
const status = (page) => page.textContent("#status");
const synced = (page) => async () => (await status(page)) === "synced";
const typeInto = async (page, text) => {
  await page.locator("#editor .tiptap").click();
  await page.keyboard.press("Control+End");
  await page.keyboard.type(text);
};

await run(`people edit a post together in the browser (${BACKEND}, Reverb)`, async () => {
  const ada = await person("Ada");
  await ada.goto(`${APP}/posts/1`);
  check("a guest is sent to the login page", new URL(ada.url()).pathname === "/login");
  await signIn(ada, "ada@example.com");
  check("after signing in, Ada lands on the post she asked for", new URL(ada.url()).pathname === "/posts/1");
  await waitFor("Ada's editor opens the document", synced(ada));

  const grace = await person("Grace");
  await grace.goto(`${APP}/posts/1`);
  await signIn(grace, "grace@example.com");
  await waitFor("Grace's editor opens the document", synced(grace));

  await waitFor("Ada sees that Grace is here", async () => (await ada.textContent("#people")) === "Grace");
  await waitFor("Grace sees that Ada is here", async () => (await grace.textContent("#people")) === "Ada");

  await typeInto(ada, "Hello from Ada.");
  await waitFor("Grace sees Ada's typing", async () => (await editorText(grace)) === "Hello from Ada.");
  await typeInto(grace, " And from Grace.");
  await waitFor("Ada sees Grace's typing", async () => (await editorText(ada)) === "Hello from Ada. And from Grace.");
  await waitFor("Ada sees Grace's caret, labelled with her name", async () =>
    (await ada.locator("#editor .collaboration-carets__label").allTextContents()).includes("Grace"));

  // SCREENSHOT=path saves Ada's page here, with Grace's caret in it.
  if (process.env.SCREENSHOT) {
    await ada.setViewportSize({ width: 760, height: 420 });
    await ada.screenshot({ path: process.env.SCREENSHOT });
  }

  let expected = "Hello from Ada. And from Grace.";
  if (GRANT_TTL < 60) {
    let renewals = 0;
    ada.on("response", (response) => { if (new URL(response.url()).pathname.endsWith("/grant")) renewals++; });
    await sleep((GRANT_TTL + 2) * 1000); // Ada's grant is now dead
    await typeInto(ada, " Later.");
    await waitFor("after her grant expires, Ada's page gets a new one and Grace sees what she types", async () =>
      (await editorText(grace)) === `${expected} Later.`);
    expected += " Later.";
    await waitFor("and it is saved", async () => (await status(ada)) === "synced");
    check(`the page asked for a new grant (${renewals})`, renewals >= 1);
  }

  await waitFor("everything is saved", async () => (await status(ada)) === "synced" && (await status(grace)) === "synced");
  // Rows waiting in the tail, or a snapshot they were folded into: right
  // after a compaction the tail is empty.
  const [{ n: tail }] = sql(`SELECT count(*) AS n FROM y_document_updates WHERE document_id = ${documentId(1)}`);
  const [{ n: snapshot }] = sql(`SELECT count(*) AS n FROM y_documents WHERE id = ${documentId(1)} AND state IS NOT NULL`);
  check(`the changes are in the database (${tail} rows in the tail, ${snapshot} snapshot)`, Number(tail) + Number(snapshot) > 0);

  const home = await person("Ada's other tab");
  await home.goto(`${APP}/login`);
  await signIn(home, "ada@example.com");
  const drafts = await home.locator("li", { hasText: "has a draft" }).allTextContents();
  check(`the posts page knows which post has been written in (${drafts.length})`,
    drafts.length === 1 && drafts[0].includes("Team notes"));

  await ada.reload();
  await waitFor("after a reload, the document comes back from the database",
    async () => (await editorText(ada)) === expected);

  // Mallory is on another team: the app refuses her the page and the grant.
  const mallory = await person("Mallory");
  await mallory.goto(`${APP}/login`);
  await signIn(mallory, "mallory@example.com");
  const page = await mallory.goto(`${APP}/posts/1`);
  check(`Mallory can't open the other team's post (${page.status()})`, page.status() === 403);
  const grant = await mallory.goto(`${APP}/posts/1/grant`);
  check(`and gets no grant for it (${grant.status()})`, grant.status() === 403);
  await mallory.goto(`${APP}/posts/2`);
  await waitFor("Mallory's own post opens, empty", async () =>
    (await status(mallory)) === "synced" && (await editorText(mallory)) === "");

  await ada.click("form[action='/logout'] button");
  await ada.waitForLoadState("load");
  await ada.goto(`${APP}/posts/1`);
  check("after signing out, Ada is sent to the login page again", new URL(ada.url()).pathname === "/login");

  check(`no page threw an error${errors.length ? `: ${errors.join("; ")}` : ""}`, errors.length === 0);
  await browser.close();
});
