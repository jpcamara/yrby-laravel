// SPIKE: can a Laravel Rust app serve a WebSocket of its own, with no Reverb
// in between? The demo's `GET /posts/{post}/socket` takes axum's
// WebSocketUpgrade in an ordinary handler. A signed-in browser page opens it.
import { chromium } from "playwright";
import { APP, BACKEND, startApp } from "./app.mjs";
import { check, run, waitFor } from "./harness.mjs";

await startApp({ page: true });
const browser = await chromium.launch({ executablePath: process.env.BROWSER_PATH || undefined });
const WS = APP.replace("http", "ws");

async function signedIn(email) {
  const page = await (await browser.newContext()).newPage();
  await page.goto(`${APP}/login`);
  await page.fill("#email", email);
  await page.fill("#password", "password");
  await page.click("button[type=submit]");
  await page.waitForLoadState("load");
  return page;
}
// Open the socket from the page, send each message, and collect the replies.
const talk = (page, url, messages) => page.evaluate(({ url, messages }) => new Promise((resolve) => {
  const got = [];
  const socket = new WebSocket(url);
  const done = (how) => resolve({ how, got });
  socket.onmessage = (event) => {
    got.push(event.data);
    if (got.length === messages.length + 1) { socket.close(); done("answered"); }
    else if (got.length === 1) messages.forEach((message) => socket.send(message));
  };
  socket.onerror = () => done("refused");
  socket.onclose = (event) => done(`closed ${event.code}`);
  setTimeout(() => done("timed out"), 8000);
}), { url, messages });

await run(`a Laravel Rust app serves its own WebSocket (${BACKEND})`, async () => {
  const ada = await signedIn("ada@example.com");
  await ada.goto(`${APP}/posts/1`);
  await waitFor("Ada's editor opens the document", async () => (await ada.textContent("#status")) === "synced");

  const { how, got } = await talk(ada, `${WS}/posts/1/socket`, ["hi", "title", "state", "edit", "state"]);
  console.log("   replies:", JSON.stringify(got));
  check(`the socket opens for a signed-in team member and answers (${how})`, how === "answered");
  check("the handler knew who she is from the session cookie", got[0] === "hello Ada");
  check("a frame sent by the browser reaches the app", got[1] === "echo: hi");
  check("the socket's task can query the database", got[2] === "title: Team notes");
  check("and read a document through yrby", /^state: \d+ bytes$/.test(got[3] ?? ""));
  check("and edit one", /^edit: [1-9]\d* bytes$/.test(got[4] ?? ""));
  await waitFor("that edit reaches Ada's editor (through Reverb, as before)",
    async () => (await ada.evaluate(() => window.yrby.editor.getText())).includes("From the socket."));

  const mallory = await signedIn("mallory@example.com");
  const other = await talk(mallory, `${WS}/posts/1/socket`, ["hi"]);
  check(`someone on another team is refused the socket (${other.how})`, other.how === "refused" && other.got.length === 0);

  const guest = await (await browser.newContext()).newPage();
  await guest.goto(`${APP}/login`);
  const anonymous = await talk(guest, `${WS}/posts/1/socket`, ["hi"]);
  check(`and so is a guest (${anonymous.how})`, anonymous.how === "refused" && anonymous.got.length === 0);
  await browser.close();
});
