import { chromium, devices } from "playwright-core";
import { spawn } from "node:child_process";
import { setTimeout as sleep } from "node:timers/promises";
import { invalidManualJoinThenRetry, rejoinRecovery } from "./join-recovery.mjs";
import { tableUpdates } from "./table-updates.mjs";
import {
  assertCreateSurfacesFailure,
  returningUserAfterRejoinError,
  returningUserCreate,
  returningUserInvitePath,
} from "./returning-user-create.mjs";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const baseUrl = process.env.BONES_E2E_URL || "http://127.0.0.1:18080";
const manageServer = !process.env.BONES_E2E_URL;

async function waitForHealth(url, ms = 120_000) {
  const deadline = Date.now() + ms;
  while (Date.now() < deadline) {
    try {
      if ((await fetch(`${url}/healthz`)).ok) return;
    } catch {
      /* retry */
    }
    await sleep(250);
  }
  throw new Error(`server not healthy at ${url}`);
}

async function runFreshCreate(browser, label, viewport) {
  const consoleErrors = [];
  const context = await browser.newContext({ viewport, locale: "en-US" });
  const page = await context.newPage();
  page.on("console", (msg) => {
    if (msg.type() === "error") consoleErrors.push(msg.text());
  });
  page.on("pageerror", (err) => consoleErrors.push(String(err)));
  await page.goto(baseUrl, { waitUntil: "networkidle" });
  await page.fill("#player-name", "Fresh");
  await page.click('button[name="intent"][value="create"]');
  await page.waitForSelector("#screen-game:not(.hidden)", { timeout: 15_000 });
  await page.waitForSelector("#lobby-bots:not(.hidden)", { timeout: 10_000 });
  await page.click("#add-bot");
  await page.waitForSelector("[data-bot-id]", { timeout: 10_000 });
  await page.click('[data-type="start_game"]:not([disabled])');
  await page.waitForSelector("#screen-game.in-play", { timeout: 15_000 });
  await context.close();
  if (consoleErrors.length) {
    throw new Error(`${label} console errors:\n${consoleErrors.join("\n")}`);
  }
}

let serverProc;
if (manageServer) {
  serverProc = spawn("cargo", ["run", "--release", "--quiet"], {
    env: { ...process.env, BONES_ADDR: "127.0.0.1:18080", VALKEY_URL: "" },
    stdio: ["ignore", "pipe", "pipe"],
  });
  await waitForHealth(baseUrl);
}

const browser = await chromium.launch();
try {
  await runFreshCreate(browser, "desktop-fresh", { width: 1280, height: 800 });
  const mobile = devices["iPhone 13"];
  await runFreshCreate(browser, "mobile-fresh", {
    width: 375,
    height: mobile.viewport.height,
    isMobile: true,
    hasTouch: true,
  });
  await returningUserCreate(browser, baseUrl, { width: 1280, height: 800 }, "desktop-returning");
  await returningUserCreate(
    browser,
    baseUrl,
    {
      width: 375,
      height: mobile.viewport.height,
      isMobile: true,
      hasTouch: true,
    },
    "mobile-returning",
  );
  await returningUserInvitePath(browser, baseUrl);
  await returningUserAfterRejoinError(browser, baseUrl);
  await assertCreateSurfacesFailure(browser, baseUrl);
  await invalidManualJoinThenRetry(browser, baseUrl);
  await rejoinRecovery(browser, baseUrl);
  await tableUpdates(browser, baseUrl);
} finally {
  await browser.close();
}

execFileSync(
  process.execPath,
  [join(dirname(fileURLToPath(import.meta.url)), "reconnect-in-game.mjs")],
  { env: { ...process.env, BONES_E2E_URL: baseUrl }, stdio: "inherit" },
);

if (serverProc) {
  serverProc.kill("SIGTERM");
  await new Promise((resolve) => serverProc.on("exit", resolve));
}
console.log("e2e smoke ok");