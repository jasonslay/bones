/**
 * Create during auto-rejoin race: broken client drops socket but reuses in-flight connect().
 * FIXED=1 uses the real shipped /app.js (must reach lobby).
 */
import { chromium } from "playwright-core";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const base = process.argv[2] || "http://127.0.0.1:8080";
const useFixed = process.env.FIXED === "1";
const dir = dirname(fileURLToPath(import.meta.url));
const appSource = readFileSync(join(dir, "../web/app.js"), "utf8");
const broken = appSource
  .replace(/connectEpoch \+= 1;\s*\n\s*connecting = null;/, "")
  .replace(
    "  if (connecting && connectingEpoch === connectEpoch) return connecting;",
    "  if (connecting) return connecting;",
  );

const browser = await chromium.launch();
const context = await browser.newContext();
await context.addInitScript(() => {
  localStorage.setItem("bones-room", "ZZZZZ");
  localStorage.setItem("bones-name", "Jason");
  localStorage.setItem("bones-seat", "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa");
});
if (!useFixed) {
  const origin = new URL(base).origin;
  await context.addInitScript((src, origin) => {
    const s = document.createElement("script");
    s.type = "module";
    s.textContent = src.replaceAll('from "/', `from "${origin}/`);
    document.head.appendChild(s);
  }, broken, origin);
  await context.route("**/app.js**", (route) => route.abort());
}

const page = await context.newPage();
const wsFrames = [];
page.on("websocket", (ws) => {
  ws.on("framesent", (f) => wsFrames.push(f.payload));
});

await page.goto(base, { waitUntil: "domcontentloaded" });
await page.waitForTimeout(420);
await page.fill("#player-name", "Jason");
await page.click('button[name="intent"][value="create"]');
await page.waitForTimeout(4000);

const onHome = await page.locator("#screen-home").evaluate((el) => !el.classList.contains("hidden"));
const gotCreated = wsFrames.some((d) => d.includes("game_created"));
const result = {
  fixed: useFixed,
  onHome,
  gotCreate: wsFrames.some((d) => d.includes("create_game")),
  gotCreated,
  err: await page.locator("#home-error").textContent().catch(() => ""),
};
console.log(result);
await browser.close();
const stuck = onHome && !gotCreated;
process.exit(useFixed ? (stuck ? 1 : 0) : stuck ? 0 : 1);