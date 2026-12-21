import assert from "node:assert/strict";
import test from "node:test";
import { bustOdds, scoreHeld, turnPreview } from "../web/scoring.js";

const offBoard = { score: 0, on_board: false };
const game = {
  mode: "bones", dice: [1, 5, 3, 3, 3], awaiting_keep: true,
  board_threshold: 500, win_score: 1000, turn_points: 350,
};

test("Bank needs the full opening threshold; Roll only needs a scoring keep", () => {
  const partial = turnPreview(game, offBoard, [0, 2, 3]);
  assert.equal(partial.points, 450);
  assert.equal(partial.shortfall, 50);
  assert.equal(partial.count, 4); // A pair of threes does not count toward the keep.
  assert.equal(partial.canRoll, true);
  assert.equal(partial.canBank, false);
  const enough = turnPreview(game, offBoard, [0, 1]);
  assert.equal(enough.points, 500);
  assert.equal(enough.canBank, true);
  assert.equal(enough.shortfall, 0);
  assert.equal(turnPreview(game, { score: 500, on_board: true }, [0]).canBank, true);
  assert.equal(turnPreview({ ...game, board_threshold: 0 }, offBoard, [0]).canBank, true);
});

test("the first bank can hit the limit exactly but neither action can overshoot it", () => {
  const near = { ...game, turn_points: 950 };
  assert.equal(turnPreview(near, offBoard, [1]).canBank, true);
  for (const selection of [[], [0], [2, 3]]) {
    const preview = turnPreview(near, offBoard, selection);
    assert.equal(preview.canRoll, false);
    assert.equal(preview.canBank, false);
    assert.equal(preview.overLimit, selection.includes(0));
  }
});

test("openings, hot dice and already committed keeps use the right dice count", () => {
  const opening = { ...game, dice: [2, 6], bust: true, awaiting_keep: false, turn_points: 0 };
  const fresh = turnPreview(opening, offBoard, []);
  assert.equal(fresh.count, 5); // The previous player's bust is still on screen.
  assert.equal(fresh.mulligan, true);
  assert.equal(turnPreview(opening, { score: 500, on_board: true }, []).mulligan, false);
  const hot = turnPreview({ ...game, mode: "farkle", dice: [1, 5] }, offBoard, [0, 1]);
  assert.equal(hot.count, 6);
  assert.equal(hot.mulligan, false);
  const kept = turnPreview({ ...game, awaiting_keep: false, selected: [0, 1] }, offBoard, []);
  assert.equal(kept.count, 3);
  assert.equal(kept.points, game.turn_points);
});

test("a mulligan retries only blanks, not scoring rolls that overshoot", () => {
  const blank = 600 / 6 ** 5;
  assert.equal(bustOdds("bones", 5, 10000, true), blank ** 2);
  // With only 50 left, a five or any automatic win is playable.
  const bust = (5 ** 5 - 5) / 6 ** 5;
  const expected = bust - blank + blank * bust;
  assert.ok(Math.abs(bustOdds("bones", 5, 50, true) - expected) < 1e-12);
  assert.equal(bustOdds("bones", 1, 50), 5 / 6);
  assert.equal(bustOdds("bones", 1, 0), 1);
});

for (const [mode, full] of [["bones", 5], ["farkle", 6]]) {
  test(`${mode} odds match scoring every roll, including specials and automatic wins`, () => {
    for (let count = 1; count <= full; count++) {
      const costs = new Map();
      const rooms = [0, 50, 100, 200, 300, 400, 600, 1500, 10000];
      const busts = rooms.map(() => 0);
      for (let roll = 0; roll < 6 ** count; roll++) {
        const dice = Array.from({ length: count }, (_, i) => 1 + Math.floor(roll / 6 ** i) % 6);
        const key = dice.sort().join("");
        if (!costs.has(key)) {
          let cost = Infinity;
          for (let mask = 1; mask < 1 << count; mask++) {
            const indices = [...dice.keys()].filter((i) => mask & (1 << i));
            const held = scoreHeld(mode, dice, indices);
            if (held) cost = Math.min(cost, held.points);
          }
          costs.set(key, cost);
        }
        rooms.forEach((room, i) => {
          if (costs.get(key) > room) busts[i]++;
        });
      }
      rooms.forEach((room, i) => {
        const expected = busts[i] / 6 ** count;
        assert.ok(Math.abs(bustOdds(mode, count, room) - expected) < 1e-12, `${count} dice, ${room} left`);
      });
    }
  });
}
