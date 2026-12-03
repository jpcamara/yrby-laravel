// End-to-end, in real browser pages: people sign in to examples/demo through
// its login form and edit a post together in the Tiptap editor on its page.
//
// This covers what a Node client can't: the browser sending the session
// cookie, the page finding Laravel's CSRF token for the document's requests
// and for Echo's channel authorization, and an editor bound to the document. Needs what e2e/sync.mjs needs, plus a
// Chromium (`npx playwright install chromium`, or BROWSER_PATH for one you
// already have). Run from js/ after `npm run build`:
//
//   npm run e2e:browser
//   E2E_DB=postgres npm run e2e:browser
import { chromium } from "playwright";
import { APP, BACKEND, documentId, exec, sql, startApp } from "./app.mjs";
import { check, run, sleep, waitFor } from "./harness.mjs";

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
// The state the page's status line is in. The post's page shows friendlier
// words than these, and keeps the state itself in `data-state`.
const status = (page) => page.evaluate(() => {
  const line = document.querySelector("#status");
  return line?.dataset.state ?? line?.textContent ?? null;
});
// Who the page says is here: one avatar each, with the name as its title.
const people = (page) => page.$$eval("#people span", (avatars) => avatars.map((avatar) => avatar.title).join(", "));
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

  await waitFor("Ada sees that Grace is here", async () => (await people(ada)) === "Grace");
  await waitFor("Grace sees that Ada is here", async () => (await people(grace)) === "Ada");

  await typeInto(ada, "Hello from Ada.");
  await waitFor("Grace sees Ada's typing", async () => (await editorText(grace)) === "Hello from Ada.");
  await typeInto(grace, " And from Grace.");
  await waitFor("Ada sees Grace's typing", async () => (await editorText(ada)) === "Hello from Ada. And from Grace.");
  await waitFor("Ada sees Grace's caret, labelled with her name", async () =>
    (await ada.locator("#editor .collaboration-carets__label").allTextContents()).includes("Grace"));

  // The server writes into the document too (`yrby.edit` in the demo's
  // `posts::review`). Open editors get it like anyone else's change.
  const expected = "Hello from Ada. And from Grace.\n\nReviewed by Ada.";
  await ada.click("#review");
  await waitFor("a change the server made shows up in Ada's editor", async () => (await editorText(ada)) === expected);
  await waitFor("and in Grace's", async () => (await editorText(grace)) === expected);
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

  // The same editor as a React component using useDocument, the way a page
  // is written in an app made with `laravel new`. Ada opens another post
  // there, and Grace opens it in the plain page.
  const react = await ada.context().newPage();
  react.on("pageerror", (error) => errors.push(`Ada's React page: ${error.message}`));
  await react.goto(`${APP}/posts/3/react`);
  await waitFor("the React page opens the document with useDocument", synced(react));
  const plain = await grace.context().newPage();
  await plain.goto(`${APP}/posts/3`);
  await waitFor("Grace opens the same post in the plain page", synced(plain));
  await typeInto(react, "From React.");
  await waitFor("Grace sees what Ada types in the React page", async () => (await editorText(plain)) === "From React.");
  // Remounting the component closes the document and opens it again.
  await react.click("#remount");
  await waitFor("after a remount the React page has the text again",
    async () => (await status(react)) === "synced" && (await editorText(react)) === "From React.");
  await typeInto(plain, " And back.");
  await waitFor("and still receives changes", async () => (await editorText(react)) === "From React. And back.");
  await typeInto(react, " Still here.");
  await waitFor("and still sends them", async () => (await editorText(plain)).includes("Still here."));
  await react.click(".toolbar button:text-is('Bold')");
  await react.keyboard.type(" Bold.");
  await waitFor("the React page's toolbar formats what is typed next", async () =>
    (await plain.evaluate(() => window.yrby.editor.getHTML())).includes("<strong> Bold.</strong>"));
  await react.close();

  // And as a Vue component, with the Vue useDocument. Ada opens the same
  // post there, and Grace still has it in the plain page.
  const vue = await ada.context().newPage();
  vue.on("pageerror", (error) => errors.push(`Ada's Vue page: ${error.message}`));
  await vue.goto(`${APP}/posts/3/vue`);
  const soFar = await editorText(plain);
  await waitFor("the Vue page opens the document with useDocument, and has its text",
    async () => (await status(vue)) === "synced" && (await editorText(vue)) === soFar);
  await typeInto(vue, " From Vue.");
  await waitFor("Grace sees what Ada types in the Vue page", async () => (await editorText(plain)) === `${soFar} From Vue.`);
  await waitFor("and Ada's caret, labelled with her name", async () =>
    (await plain.locator("#editor .collaboration-carets__label").allTextContents()).includes("Ada"));
  // Remounting the component closes the document and opens it again.
  await vue.click("#remount");
  await waitFor("after a remount the Vue page has the text again",
    async () => (await status(vue)) === "synced" && (await editorText(vue)) === `${soFar} From Vue.`);
  await typeInto(plain, " And back again.");
  await waitFor("and still receives changes", async () => (await editorText(vue)) === `${soFar} From Vue. And back again.`);
  await typeInto(vue, " Still here too.");
  await waitFor("and still sends them", async () => (await editorText(plain)).includes("Still here too."));
  await vue.close();

  // The server reads the document too: `posts::read` renders it with
  // `ProseMirror::tiptap()`, with no editor and no JavaScript. Grace adds
  // some formatting, and the page the server renders has the same HTML her
  // editor gives.
  await plain.evaluate(() => window.yrby.editor.chain().focus("end").insertContent(
    "<h2>Plan</h2>" +
    "<p><strong>Bold</strong>, <em>italic</em>, <s>struck</s>, <code>code</code> and " +
    '<a href="https://example.com/a?b=1&amp;c=2">a link</a>.<br>A second line with &lt;angle&gt; brackets.</p>' +
    "<ul><li><p>one</p><ul><li><p>nested</p></li></ul></li><li><p>two</p></li></ul>" +
    "<ol><li><p>first</p></li></ol>" +
    "<blockquote><p>Quoted.</p></blockquote>" +
    '<pre><code class="language-rust">let x = 1 &lt; 2;</code></pre>' +
    "<hr><p>The end, <mark>marked</mark> and <u>underlined</u>.</p>" +
    '<ul data-type="taskList"><li data-type="taskItem" data-checked="true"><p>done</p></li>' +
    '<li data-type="taskItem" data-checked="false"><p>to do</p></li></ul>').run());
  await waitFor("Grace's formatting is saved", synced(plain));
  const read = await plain.evaluate(async () => (await fetch("/posts/3/read")).text());
  const between = (html, open, close) => html.slice(html.indexOf(open) + open.length, html.indexOf(close, html.indexOf(open)));
  const rendered = between(read, '<article id="body" class="card prose">', "</article>");
  const fromEditor = await plain.evaluate(() => window.yrby.editor.getHTML());
  check("the server renders the same HTML the editor gives, task list and highlight included",
    rendered === fromEditor && rendered.includes("<h2>Plan</h2>") && rendered.includes('data-type="taskList"') && rendered.includes("<mark>marked</mark>"));
  if (rendered !== fromEditor) console.log(`  server: ${rendered}\n  editor: ${fromEditor}`);
  const text = between(read, '<pre id="text">', "</pre>");
  check("and reads it as plain text, a line per block",
    text.includes("Plan\nBold, italic, struck, code and a link.\nA second line with &lt;angle&gt; brackets.\none\nnested\ntwo\nfirst\nQuoted."));
  await plain.close();

  // Grace is taken off the team while her page is open. Every change goes
  // through the policy, so her next one is refused.
  exec("UPDATE users SET team_id = 2 WHERE email = 'grace@example.com'");
  await typeInto(grace, " Sneaky.");
  await waitFor("after Grace is taken off the team, her page says she has no access",
    async () => (await status(grace)) === "no access (403)");
  check("and her editor is read-only", (await grace.evaluate(() => window.yrby.editor.isEditable)) === false);
  await sleep(500);
  check("Ada never received what Grace typed after that", (await editorText(ada)) === expected);

  await ada.reload();
  await waitFor("after a reload, the document comes back from the database, without it",
    async () => (await editorText(ada)) === expected);

  // Mallory is on another team: the app refuses her the page and the document.
  const mallory = await person("Mallory");
  await mallory.goto(`${APP}/login`);
  await signIn(mallory, "mallory@example.com");
  const page = await mallory.goto(`${APP}/posts/1`);
  check(`Mallory can't open the other team's post (${page.status()})`, page.status() === 403);
  await mallory.goto(`${APP}/posts/2`);
  await waitFor("Mallory's own post opens, empty", async () =>
    (await status(mallory)) === "synced" && (await editorText(mallory)) === "");
  // From her own page, with her own session and CSRF token, she asks for the
  // other team's document directly.
  const refused = await mallory.evaluate(async () => {
    const token = decodeURIComponent(document.cookie.split("; ").find((pair) => pair.startsWith("XSRF-TOKEN=")).slice("XSRF-TOKEN=".length));
    const response = await fetch("/yrby/post/1/body", {
      method: "POST",
      headers: { "content-type": "application/json", accept: "application/json", "x-xsrf-token": token },
      body: JSON.stringify({ op: "open" }),
    });
    return response.status;
  });
  check(`and can't open its document (${refused})`, refused === 403);

  await ada.click("form[action='/logout'] button");
  await ada.waitForLoadState("load");
  await ada.goto(`${APP}/posts/1`);
  check("after signing out, Ada is sent to the login page again", new URL(ada.url()).pathname === "/login");

  check(`no page threw an error${errors.length ? `: ${errors.join("; ")}` : ""}`, errors.length === 0);
  await browser.close();
});
