/**
 * Mid-game WebSocket drop: client must reclaim seat and Roll must work again
 * without a full page refresh.
 */
import { setTimeout as sleep } from "node:timers/promises";

/**
 * @param {import('playwright-core').Browser} browser
 * @param {string} baseUrl
 */
export async function reconnectInPlayRoll(browser, baseUrl) {
  const context = await browser.newContext({
    viewport: { width: 1280, height: 800 },
    locale: "en-US",
  });
  /** @type {import('playwright-core').WebSocketRoute | null} */
  let activeRoute = null;
  await context.routeWebSocket(/\/ws$/, (route) => {
    const server = route.connectToServer();
    activeRoute = route;
    route.onMessage((message) => server.send(message));
    server.onMessage((message) => route.send(message));
  });

  const wsSent = [];
  const page = await context.newPage();
  page.on("websocket", (sock) => {
    sock.on("framesent", (f) => {
      try {
        wsSent.push(JSON.parse(f.payload));
      } catch {
        /* ignore */
      }
    });
  });

  await page.goto(baseUrl, { waitUntil: "networkidle" });
  await page.fill("#player-name", "Reconnector");
  await page.click('button[name="intent"][value="create"]');
  await page.waitForSelector("#screen-game:not(.hidden)", { timeout: 15_000 });
  await page.click("#add-bot");
  await page.waitForSelector("[data-bot-id]", { timeout: 10_000 });
  await page.click('[data-type="start_game"]:not([disabled])');
  await page.waitForSelector("#screen-game.in-play", { timeout: 15_000 });

  await page.waitForFunction(
    () => {
      const roll = document.querySelector('[data-type="roll"]');
      return roll instanceof HTMLButtonElement && !roll.disabled;
    },
    null,
    { timeout: 30_000 },
  );

  const joinsBefore = wsSent.filter((m) => m.type === "join_game").length;
  const seatKey = await page.evaluate(() => localStorage.getItem("bones-seat"));

  if (!activeRoute) throw new Error("no websocket route");
  await activeRoute.close({ code: 1001, reason: "test drop" });
  activeRoute = null;

  const deadline = Date.now() + 20_000;
  while (Date.now() < deadline) {
    const joins = wsSent.filter((m) => m.type === "join_game").length;
    if (joins > joinsBefore) break;
    await page.evaluate(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await sleep(400);
  }

  const joinsAfter = wsSent.filter((m) => m.type === "join_game").length;
  if (joinsAfter <= joinsBefore) {
    throw new Error(`expected join_game after disconnect (before=${joinsBefore} after=${joinsAfter})`);
  }

  const lastJoin = [...wsSent].reverse().find((m) => m.type === "join_game");
  if (lastJoin?.seat_key !== seatKey) {
    throw new Error("rejoin must use the same seat_key");
  }

  await page.waitForFunction(
    () => {
      const roll = document.querySelector('[data-type="roll"]');
      return roll instanceof HTMLButtonElement && !roll.disabled;
    },
    null,
    { timeout: 15_000 },
  );

  const diceCountBefore = await page.locator("#dice .die").count();
  await page.click('[data-type="roll"]');

  await page.waitForFunction(
    (before) => {
      const count = document.querySelectorAll("#dice .die").length;
      const bust = document.querySelector("#dice .die.bust");
      const keep = document.querySelector('[data-type="bank"]');
      return count !== before || bust || (keep instanceof HTMLButtonElement && !keep.disabled);
    },
    diceCountBefore,
    { timeout: 15_000 },
  );

  await context.close();
}

const runCli =
  process.argv[1] && import.meta.url === new URL(process.argv[1], "file:").href;
if (runCli) {
  const { chromium } = await import("playwright-core");
  const { spawn } = await import("node:child_process");
  const baseUrl = process.env.BONES_E2E_URL || "http://127.0.0.1:18080";
  const manageServer = !process.env.BONES_E2E_URL;
  let serverProc;
  if (manageServer) {
    serverProc = spawn("cargo", ["run", "--release", "--quiet"], {
      env: { ...process.env, BONES_ADDR: "127.0.0.1:18080", VALKEY_URL: "" },
      stdio: ["ignore", "pipe", "pipe"],
    });
    const deadline = Date.now() + 120_000;
    while (Date.now() < deadline) {
      try {
        if ((await fetch(`${baseUrl}/healthz`)).ok) break;
      } catch {
        /* retry */
      }
      await sleep(250);
    }
  }
  const browser = await chromium.launch();
  try {
    await reconnectInPlayRoll(browser, baseUrl);
    console.log("reconnect-in-play ok");
  } finally {
    await browser.close();
    if (serverProc) {
      serverProc.kill("SIGTERM");
      await new Promise((resolve) => serverProc.on("exit", resolve));
    }
  }
}