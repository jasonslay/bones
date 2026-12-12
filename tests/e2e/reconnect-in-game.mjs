/**
 * In-game WebSocket drop: client must reclaim its seat and still send roll.
 */
import { chromium } from "playwright-core";
import { setTimeout as sleep } from "node:timers/promises";

const baseUrl = process.env.BONES_E2E_URL || "http://127.0.0.1:18080";

const browser = await chromium.launch();
try {
  const ws = { sent: [] };
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  await context.addInitScript(() => {
    let key = localStorage.getItem("bones-seat");
    if (!key) {
      key = crypto.randomUUID();
      localStorage.setItem("bones-seat", key);
    }
  });

  /** @type {import('playwright-core').WebSocketRoute | null} */
  let proxied = null;
  await context.routeWebSocket(/\/ws$/, (route) => {
    proxied = route;
    const server = route.connectToServer();
    route.onMessage((message) => server.send(message));
    server.onMessage((message) => route.send(message));
    server.onClose(() => route.close());
    route.onClose(() => server.close());
  });

  const page = await context.newPage();
  page.on("websocket", (sock) => {
    sock.on("framesent", (f) => {
      try {
        ws.sent.push(JSON.parse(f.payload));
      } catch {
        /* ignore */
      }
    });
  });

  await page.goto(baseUrl, { waitUntil: "domcontentloaded" });
  await page.fill("#player-name", "Rejoin");
  await page.click('button[name="intent"][value="create"]');
  await page.waitForSelector("#screen-game:not(.hidden)", { timeout: 15_000 });
  await page.click("#add-bot");
  await page.waitForSelector("[data-bot-id]", { timeout: 10_000 });
  await page.click('[data-type="start_game"]:not([disabled])');
  await page.waitForSelector("#screen-game.in-play", { timeout: 15_000 });

  await page.waitForFunction(
    () => {
      const banner = document.querySelector("#turn-banner");
      return banner && !banner.classList.contains("hidden") && /your turn/i.test(banner.textContent);
    },
    null,
    { timeout: 45_000 },
  );

  const sentBefore = ws.sent.length;
  if (!proxied) throw new Error("websocket proxy not attached");
  proxied.close();
  await sleep(2500);

  await page.waitForFunction(
    () => {
      const btn = document.querySelector('[data-type="roll"]');
      return btn && !btn.disabled;
    },
    null,
    { timeout: 25_000 },
  );

  const joinAfterDrop = ws.sent.slice(sentBefore).some((m) => m.type === "join_game");
  if (!joinAfterDrop) {
    throw new Error("expected join_game after socket drop (seat reclaim)");
  }

  const rollIdxBefore = ws.sent.length;
  await page.click('[data-type="roll"]');
  await sleep(800);

  const rollAfter = ws.sent.slice(rollIdxBefore).some((m) => m.type === "roll");
  if (!rollAfter) {
    throw new Error("roll was not sent after reconnect");
  }

  console.log("reconnect-in-game ok");
} finally {
  await browser.close();
}