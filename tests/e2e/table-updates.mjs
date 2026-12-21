import assert from "node:assert/strict";

// Drive the real client with a deterministic roll and one missing update.
export async function tableUpdates(browser, baseUrl) {
  const page = await browser.newPage({ viewport: { width: 360, height: 760 } });
  try {
    await page.clock.install();
    const sent = [];
    const player = { id: "p1", name: "Sam", connected: true, score: 0, on_board: false };
    const table = {
      type: "state", code: "ABCD2", log_path: "/games/ABCD2/log/example",
      you_are: player.id, host_id: player.id, current_player_id: player.id,
      players: [player, { ...player, id: "p2", name: "Pat" }],
      phase: "lobby", mode: "bones", dice_count: 5, dice: [], selected: [],
      turn_points: 0, board_threshold: 1000, win_score: 10000, you_can_act: true,
      version: 1, event_log: [],
    };
    let deliver;
    await page.routeWebSocket(/\/ws$/, (socket) => {
      deliver = (msg) => socket.send(JSON.stringify(msg));
      socket.onMessage((raw) => {
        const msg = JSON.parse(raw);
        sent.push(msg);
        if (msg.type === "create_game") {
          deliver({ type: "game_created", code: table.code });
          deliver(table);
        } else if (msg.type === "sync" && msg.version == null) {
          deliver(table);
        }
      });
      deliver({ type: "welcome", player_id: player.id });
    });
    await page.goto(baseUrl);
    await page.fill("#player-name", player.name);
    await page.click('[value="create"]');
    await page.waitForSelector("#lobby-settings:not(.hidden)");
    await page.fill("#win-score", "10001");
    assert.ok(await page.isDisabled('[data-type="start_game"]'));
    assert.match(await page.textContent("#win-score-error"), /multiple of 50/);
    await page.fill("#win-score", "10000");
    assert.ok(await page.isEnabled('[data-type="start_game"]'));
    await page.clock.fastForward(5_000);
    assert.deepEqual(sent.filter((m) => m.type === "sync"), [{ type: "sync", version: 1 }]);

    const started = { kind: "game_started", player: player.name, seq: 1 };
    Object.assign(table, { phase: "playing", version: 2, event_log: [started] });
    deliver({ ...table, log_after: 0 });
    const roll = page.locator('[data-type="roll"]');
    await roll.waitFor();
    assert.equal(await roll.textContent(), "Roll 5 dice");
    assert.equal(await page.locator('[data-key="bust-odds"]').count(), 0);
    await page.click("#game-settings summary");
    await page.check("#show-bust-odds");
    assert.match(await page.textContent('[data-key="bust-odds"]'), /0\.6% \(with mulligan\)/);
    await roll.evaluate((button) => { button.click(); button.click(); });
    assert.ok(await roll.isDisabled());
    const dice = [1, 5, 2, 3, 4];
    const rolled = { kind: "roll", player: player.name, seq: 2, dice };
    Object.assign(table, { version: 3, dice, awaiting_keep: true, event_log: [started, rolled] });
    deliver({ ...table, log_after: 1, event_log: [rolled] });
    await page.click('#dice [data-face="1"]');
    assert.equal(sent.filter((m) => m.type === "roll").length, 1);
    assert.equal(await roll.textContent(), "Roll 4 dice");
    assert.equal(await page.textContent('[data-type="bank"]'), "Bank 100");
    assert.ok(await page.isDisabled('[data-type="bank"]'));
    assert.match(await page.textContent('[data-key="bank-shortfall"]'), /900 more/);
    assert.equal(await page.locator("#game-log-list li").count(), 0);
    await page.click("#game-log summary");
    await page.waitForSelector('#game-log-list li[data-seq="1"]');
    assert.equal(await page.locator("#game-log-list li").count(), 2);

    // Skip v4. The client must request a snapshot instead of appending to a gap.
    Object.assign(table, { version: 5, message: "Snapshot restored" });
    deliver({ ...table, log_after: 2, event_log: [], message: "Out of order" });
    await page.locator("#status", { hasText: "Snapshot restored" }).waitFor({ timeout: 5_000 });
    assert.deepEqual(sent.at(-1), { type: "sync" });
    assert.equal(await page.locator("#game-log-list li").count(), 2);
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  } finally {
    await page.close();
  }
}
