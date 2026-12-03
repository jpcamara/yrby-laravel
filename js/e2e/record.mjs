// Records docs/editor.gif, the picture at the top of the README: Ada's page
// of examples/demo while Grace, in another browser, edits the same post.
//
// Needs what e2e/browser.mjs needs, plus ffmpeg. Run from js/ after
// `npm run build`, with the demo's JavaScript built too:
//
//   npm run record
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { chromium } from "playwright";
import { APP, startApp } from "./app.mjs";
import { run, sleep, waitFor } from "./harness.mjs";

const OUT = new URL("../../docs/editor.gif", import.meta.url).pathname;
const WIDTH = 760;
const HEIGHT = 570;

await startApp({ page: true });
const browser = await chromium.launch({ executablePath: process.env.BROWSER_PATH || undefined });

async function signedIn(email, options = {}) {
  const context = await browser.newContext(options);
  const page = await context.newPage();
  await page.goto(`${APP}/posts/1`);
  await page.fill("#email", email);
  await page.fill("#password", "password");
  await page.click("button[type=submit]");
  await page.waitForSelector("#status[data-state=synced]");
  return page;
}
const press = (page, command) => page.click(`#toolbar [data-command=${command}]`);
const write = (page, text, delay) => page.keyboard.type(text, { delay });

await run("recorded docs/editor.gif", async () => {
  // Ada's page is the one in the picture, at twice the size it is shown.
  const ada = await signedIn("ada@example.com", { viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: 2 });
  const grace = await signedIn("grace@example.com", { viewport: { width: WIDTH, height: HEIGHT } });
  await waitFor("each sees the other", async () => (await ada.locator("#people span").count()) === 1);

  // A frame as often as the browser gives one, each with how long it showed.
  const frames = mkdtempSync(join(tmpdir(), "yrby-record-"));
  const shots = [];
  let recording = true;
  const camera = (async () => {
    while (recording) {
      const path = join(frames, `${String(shots.length).padStart(4, "0")}.png`);
      const at = Date.now();
      await ada.screenshot({ path });
      shots.push({ path, at });
      await sleep(Math.max(0, 80 - (Date.now() - at)));
    }
  })();

  await ada.locator("#editor .tiptap").click();
  await sleep(700);
  await press(ada, "heading][data-level=\"1\"");
  await write(ada, "Launch plan", 60);
  await ada.keyboard.press("Enter");
  await write(ada, "We ship the collaborative editor on ", 45);
  await press(ada, "highlight");
  await write(ada, "Friday", 60);
  await press(ada, "highlight");
  await write(ada, ".", 45);

  // Grace starts a task list under it while Ada keeps writing above.
  await grace.evaluate(() => window.yrby.editor.commands.focus("end"));
  await grace.keyboard.press("Enter");
  await press(grace, "taskList");
  const tasks = (async () => {
    await write(grace, "Write the announcement", 55);
    await grace.keyboard.press("Enter");
    await write(grace, "Record a demo", 55);
    await grace.keyboard.press("Enter");
    await write(grace, "Tell the team", 55);
  })();
  await sleep(900);
  await write(ada, " Everyone on the team can ", 50);
  await press(ada, "bold");
  await write(ada, "edit this page", 50);
  await press(ada, "bold");
  await write(ada, " at once.", 50);
  await tasks;
  await sleep(500);
  await grace.locator("#editor ul[data-type=taskList] input[type=checkbox]").first().click();
  await sleep(900);

  // The server writes into the document too.
  await ada.click("#review");
  await ada.waitForFunction(() => window.yrby.editor.getText().includes("Reviewed by Ada."));
  await ada.waitForSelector("#status[data-state=synced]");
  await sleep(2200);
  recording = false;
  await camera;

  // Each frame for as long as it showed, then one palette for the lot.
  const list = shots.map(({ path, at }, index) => {
    const shown = ((shots[index + 1]?.at ?? at + 80) - at) / 1000;
    return `file '${path}'\nduration ${shown.toFixed(3)}`;
  });
  list.push(`file '${shots.at(-1).path}'`);
  writeFileSync(join(frames, "frames.txt"), list.join("\n"));
  mkdirSync(new URL(".", `file://${OUT}`).pathname, { recursive: true });
  execFileSync("ffmpeg", [
    "-y", "-loglevel", "error", "-f", "concat", "-safe", "0", "-i", join(frames, "frames.txt"),
    "-vf", `fps=12,scale=${WIDTH}:-1:flags=lanczos,split[a][b];[a]palettegen=max_colors=96:stats_mode=diff[p];[b][p]paletteuse=dither=none:diff_mode=rectangle`,
    OUT,
  ], { stdio: "inherit" });
  rmSync(frames, { recursive: true, force: true });
  console.log(`ok: ${shots.length} frames over ${((shots.at(-1).at - shots[0].at) / 1000).toFixed(1)}s -> ${OUT}`);
  await browser.close();
});
