/**
 * Returning user flows: saved bones-room triggers auto-rejoin on load, then Create.
 */
import { chromium, devices } from "playwright-core";

const STALE_SEED = {
  "bones-room": "00000",
  "bones-name": "Returning",
  "bones-seat": "cccccccc-cccc-4ccc-8ccc-cccccccccccc",
};

export async function seedReturningUser(context) {
  await context.addInitScript((data) => {
    for (const [key, value] of Object.entries(data)) {
      localStorage.setItem(key, value);
    }
  }, STALE_SEED);
}

export async function returningUserCreate(browser, baseUrl, viewport, label = "returning") {
  const consoleErrors = [];
  const ws = { sent: [], recv: [] };
  const context = await browser.newContext({ viewport, locale: "en-US" });
  await seedReturningUser(context);
  const page = await context.newPage();
  page.on("console", (msg) => {
    if (msg.type() === "error") consoleErrors.push(msg.text());
  });
  page.on("pageerror", (err) => consoleErrors.push(String(err)));
  page.on("websocket", (sock) => {
    sock.on("framesent", (f) => ws.sent.push(f.payload));
    sock.on("framereceived", (f) => ws.recv.push(f.payload));
  });

  await page.goto(baseUrl, { waitUntil: "domcontentloaded" });
  await page.fill("#player-name", "Returning");
  await page.click('button[name="intent"][value="create"]');
  await page.waitForSelector("#screen-game:not(.hidden)", { timeout: 15_000 });
  await page.waitForSelector("#lobby-bots:not(.hidden)", { timeout: 10_000 });

  const sentTypes = ws.sent.map((s) => JSON.parse(s).type);
  const recvTypes = ws.recv.map((s) => JSON.parse(s).type);
  await context.close();

  if (!sentTypes.includes("create_game")) {
    throw new Error(`${label}: create_game never sent (${sentTypes.join(",")})`);
  }
  if (!recvTypes.includes("game_created")) {
    throw new Error(`${label}: game_created never received (${recvTypes.join(",")})`);
  }
  if (consoleErrors.length) {
    throw new Error(`${label} console errors:\n${consoleErrors.join("\n")}`);
  }
}

export async function returningUserInvitePath(browser, baseUrl) {
  const ws = { sent: [], recv: [] };
  const context = await browser.newContext({
    viewport: { width: 375, height: 700 },
    isMobile: true,
    hasTouch: true,
  });
  await seedReturningUser(context);
  const page = await context.newPage();
  page.on("websocket", (sock) => {
    sock.on("framesent", (f) => ws.sent.push(f.payload));
    sock.on("framereceived", (f) => ws.recv.push(f.payload));
  });
  const origin = baseUrl.replace(/\/$/, "");
  await page.goto(`${origin}/g/${STALE_SEED["bones-room"]}`, { waitUntil: "domcontentloaded" });
  await page.fill("#player-name", "Returning");
  await page.click('button[name="intent"][value="create"]');
  await page.waitForSelector("#screen-game:not(.hidden)", { timeout: 15_000 });
  const sentTypes = ws.sent.map((s) => JSON.parse(s).type);
  const recvTypes = ws.recv.map((s) => JSON.parse(s).type);
  await context.close();
  if (!sentTypes.includes("create_game") || !recvTypes.includes("game_created")) {
    throw new Error(`invite-path create failed sent=${sentTypes} recv=${recvTypes}`);
  }
}

/** After auto-rejoin error, client must still be able to create (not stuck). */
export async function returningUserAfterRejoinError(browser, baseUrl) {
  const ws = { sent: [], recv: [] };
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  await seedReturningUser(context);
  const page = await context.newPage();
  page.on("websocket", (sock) => {
    sock.on("framesent", (f) => ws.sent.push(f.payload));
    sock.on("framereceived", (f) => ws.recv.push(f.payload));
  });
  await page.goto(baseUrl, { waitUntil: "networkidle" });
  await page.locator("#home-error", { hasText: /gone|not found/i }).waitFor({ timeout: 12_000 });
  await page.click('button[name="intent"][value="create"]');
  await page.waitForSelector("#screen-game:not(.hidden)", { timeout: 15_000 });
  const recvTypes = ws.recv.map((s) => JSON.parse(s).type);
  await context.close();
  if (!recvTypes.includes("game_created")) {
    throw new Error(`create after rejoin error failed: ${recvTypes.join(",")}`);
  }
}

/** A stalled welcome during Create should surface an error and allow a retry. */
export async function assertCreateSurfacesFailure(browser, baseUrl) {
  const page = await browser.newPage();
  try {
    await seedReturningUser(page.context());
    await page.addInitScript(() => {
      globalThis.__BONES_CREATE_WATCHDOG_MS = 1000;
    });
    let attempts = 0;
    await page.routeWebSocket(/\/ws$/, (route) => {
      // Let auto-rejoin finish; only withhold the first Create welcome.
      if (++attempts !== 2) route.connectToServer();
    });
    await page.goto(baseUrl);
    await page.locator("#home-error", { hasText: /gone|not found/i }).waitFor();
    await page.click('button[name="intent"][value="create"]');
    await page.locator("#home-error", { hasText: "Could not create" }).waitFor({ timeout: 5_000 });
    await page.evaluate(() => delete globalThis.__BONES_CREATE_WATCHDOG_MS);
    await page.click('button[name="intent"][value="create"]');
    await page.waitForSelector("#lobby-bots:not(.hidden)", { timeout: 10_000 });
  } finally {
    await page.close();
  }
}

const runCli = process.argv[1] && import.meta.url === new URL(process.argv[1], "file:").href;
if (runCli) {
  const baseUrl = process.env.BONES_E2E_URL || "http://127.0.0.1:18080";
  const mode = process.argv[2] || "happy";
  const browser = await chromium.launch();
  try {
    if (mode === "surfaces-failure") {
      await assertCreateSurfacesFailure(browser, baseUrl);
    } else {
      await returningUserCreate(browser, baseUrl, { width: 1280, height: 800 }, "desktop");
      const mobile = devices["iPhone 13"];
      await returningUserCreate(
        browser,
        baseUrl,
        { width: 375, height: mobile.viewport.height, isMobile: true, hasTouch: true },
        "mobile",
      );
      await returningUserInvitePath(browser, baseUrl);
      await returningUserAfterRejoinError(browser, baseUrl);
    }
    console.log("returning-user-create ok");
  } finally {
    await browser.close();
  }
}