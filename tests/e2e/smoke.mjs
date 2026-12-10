import { chromium, devices } from "playwright-core";
import { spawn } from "node:child_process";
import { setTimeout as sleep } from "node:timers/promises";

const baseUrl = process.env.BONES_E2E_URL || "http://127.0.0.1:18080";
const manageServer = !process.env.BONES_E2E_URL;

async function waitForHealth(url, ms = 60_000) {
  const deadline = Date.now() + ms;
  while (Date.now() < deadline) {
    try {
      const r = await fetch(`${url}/healthz`);
      if (r.ok) return;
    } catch {
      /* retry */
    }
    await sleep(250);
  }
  throw new Error(`server not healthy at ${url}`);
}

async function runFlow(browser, label, viewport) {
  const consoleErrors = [];
  const context = await browser.newContext({
    viewport,
    locale: "en-US",
  });
  const page = await context.newPage();
  page.on("console", (msg) => {
    if (msg.type() === "error") consoleErrors.push(msg.text());
  });
  page.on("pageerror", (err) => consoleErrors.push(String(err)));

  await page.goto(baseUrl, { waitUntil: "networkidle" });
  await page.fill("#player-name", "E2E");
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
  serverProc = spawn(
    "cargo",
    ["run", "--release", "--quiet"],
    {
      env: { ...process.env, BONES_ADDR: "127.0.0.1:18080", VALKEY_URL: "" },
      stdio: ["ignore", "pipe", "pipe"],
    },
  );
  serverProc.stdout?.on("data", () => {});
  serverProc.stderr?.on("data", () => {});
  await waitForHealth(baseUrl);
}

const browser = await chromium.launch();
try {
  await runFlow(browser, "desktop", { width: 1280, height: 800 });
  const mobile = devices["iPhone 13"];
  await runFlow(browser, "mobile", {
    width: 375,
    height: mobile.viewport.height,
    userAgent: mobile.userAgent,
    isMobile: true,
    hasTouch: true,
  });
  console.log("e2e smoke ok");
} finally {
  await browser.close();
  if (serverProc) {
    serverProc.kill("SIGTERM");
    await new Promise((resolve) => serverProc.on("exit", resolve));
  }
}