/**
 * Returning user flows: saved bones-room triggers auto-rejoin on load, then Create.
 */
import { chromium, devices } from "playwright-core";

const STALE_SEED = {
  "bones-room": "ZZZZZ",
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
  await page.goto(`${origin}/g/ZZZZZ`, { waitUntil: "domcontentloaded" });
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
  await page.waitForFunction(
    () => {
      const err = document.querySelector("#home-error")?.textContent || "";
      return (
        /gone|not found|That table/i.test(err) ||
        !document.querySelector("#screen-home")?.classList.contains("hidden")
      );
    },
    null,
    { timeout: 12_000 },
  );
  await page.click('button[name="intent"][value="create"]');
  await page.waitForSelector("#screen-game:not(.hidden)", { timeout: 15_000 });
  const recvTypes = ws.recv.map((s) => JSON.parse(s).type);
  await context.close();
  if (!recvTypes.includes("game_created")) {
    throw new Error(`create after rejoin error failed: ${recvTypes.join(",")}`);
  }
}

/**
 * Returning user + slow WS welcome during Create: hardened client must show an error
 * before the 8s connect timeout (exit 0). Main leaves home blank (exit 1).
 */
export async function assertCreateSurfacesFailure(baseUrl) {
  const browser = await chromium.launch();
  const context = await browser.newContext();
  await seedReturningUser(context);
  await context.addInitScript(() => {
    globalThis.__BONES_CREATE_WATCHDOG_MS = 2500;
  });
  const page = await context.newPage();
  let welcomesHeld = 0;
  await page.routeWebSocket(/\/ws$/, (route) => {
    const server = route.connectToServer();
    server.onMessage((message) => {
      const text =
        typeof message === "string" ? message : Buffer.from(message).toString("utf8");
      try {
        const msg = JSON.parse(text);
        if (msg?.type === "welcome") {
          welcomesHeld += 1;
          if (welcomesHeld >= 2) {
            setTimeout(() => route.send(text), 20_000);
            return;
          }
        }
      } catch {
        /* forward */
      }
      route.send(text);
    });
    route.onMessage((message) => {
      const text =
        typeof message === "string" ? message : Buffer.from(message).toString("utf8");
      server.send(text);
    });
  });
  await page.goto(baseUrl, { waitUntil: "domcontentloaded" });
  await page.waitForTimeout(600);
  await page.fill("#player-name", "Returning");
  await page.click('button[name="intent"][value="create"]');
  try {
    await page.waitForFunction(
      () => {
        const err = (document.querySelector("#home-error")?.textContent || "").trim();
        return err.length > 0;
      },
      null,
      { timeout: 5_000 },
    );
    await browser.close();
    return true;
  } catch {
    const onHome = await page.locator("#screen-home").evaluate((el) => !el.classList.contains("hidden"));
    const err = (await page.locator("#home-error").textContent()).trim();
    await browser.close();
    if (onHome && !err) return false;
    throw new Error(`unexpected state onHome=${onHome} err=${err}`);
  }
}

const runCli = process.argv[1] && import.meta.url === new URL(process.argv[1], "file:").href;
if (runCli) {
  const baseUrl = process.env.BONES_E2E_URL || "http://127.0.0.1:18080";
  const mode = process.argv[2] || "happy";
  const browser = await chromium.launch();
  try {
    if (mode === "surfaces-failure") {
      const ok = await assertCreateSurfacesFailure(baseUrl);
      process.exit(ok ? 0 : 1);
    }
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
    console.log("returning-user-create ok");
  } finally {
    await browser.close();
  }
}