import assert from "node:assert/strict";

const join = 'button[name="intent"][value="join"]';
const create = 'button[name="intent"][value="create"]';

async function assertNoRoom(page) {
  assert.equal(new URL(page.url()).pathname, "/");
  assert.equal(await page.evaluate(() => localStorage.getItem("bones-room")), null);
  assert.ok(await page.isVisible("#screen-home"));
}

export async function invalidManualJoinThenRetry(browser, baseUrl) {
  const host = await browser.newPage();
  const guest = await browser.newPage();
  try {
    await host.goto(baseUrl);
    await host.fill("#player-name", "Host");
    await host.click(create);
    await host.waitForSelector("#lobby-bots:not(.hidden)");
    const code = await host.textContent("#room-code");

    await guest.goto(baseUrl);
    await guest.fill("#player-name", "Guest");
    await guest.click(join);
    await guest.fill("#join-code", "00000"); // Zero is never generated.
    await guest.click(join);
    await guest.locator("#home-error", { hasText: "Game not found" }).waitFor({ timeout: 5_000 });
    await assertNoRoom(guest);
    assert.ok(await guest.isVisible("#join-code"));
    assert.equal(await guest.inputValue("#join-code"), "00000");

    await guest.fill("#join-code", code);
    await guest.click(join);
    await guest.locator("#scoreboard .pname", { hasText: "Guest (you)" }).waitFor();
    assert.equal(await guest.textContent("#home-error"), "");
    assert.equal(new URL(guest.url()).pathname, `/g/${code}`);
    assert.equal(await guest.evaluate(() => localStorage.getItem("bones-room")), code);
  } finally {
    await guest.close();
    await host.close();
  }
}

export async function rejoinRecovery(browser, baseUrl) {
  const page = await browser.newPage();
  try {
    await page.clock.install();
    await page.addInitScript(() => {
      localStorage.setItem("bones-name", "Returning");
      localStorage.setItem("bones-room", "00000");
      // Hold the server's real rejection to replay after this socket is obsolete.
      window.WebSocket = class extends WebSocket {
        constructor(...args) {
          super(...args);
          window.currentSocket = this;
          this.addEventListener("message", (event) => {
            if (window.lateError || JSON.parse(event.data).type !== "error") return;
            event.stopImmediatePropagation();
            window.lateError = (socket = this) => {
              socket.dispatchEvent(new MessageEvent("message", { data: event.data }));
            };
          });
        }
      };
    });
    await page.goto(baseUrl);
    await page.waitForFunction(() => !!window.lateError);
    await page.clock.fastForward(9_000);
    await page.locator("#home-error", { hasText: "That table is gone" }).waitFor({ timeout: 5_000 });
    await assertNoRoom(page);

    await page.click(create);
    await page.waitForSelector("#lobby-bots:not(.hidden)");
    await page.evaluate(() => window.lateError());
    assert.ok(await page.isVisible("#screen-game"), "obsolete socket ejected the player");
    await page.evaluate(() => window.lateError(window.currentSocket));
    await assertNoRoom(page);
    assert.equal(await page.textContent("#home-error"), "That table is gone");
  } finally {
    await page.close();
  }
}
