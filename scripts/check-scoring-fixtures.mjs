#!/usr/bin/env node
/**
 * Assert `web/scoring.js` matches `fixtures/scoring.json` (Rust tests the same file).
 */
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import {
  canKeepDie,
  hasPlayableKeep,
  scoreDice,
  scoreHeld,
  selectionPlayable,
} from "../web/scoring.js";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const file = JSON.parse(readFileSync(join(root, "fixtures/scoring.json"), "utf8"));

function sameOutcome(got, want) {
  if (want == null) return got == null;
  if (got == null) return false;
  return got.points === want.points && got.autoWin === want.auto_win;
}

function sameUsed(got, wantUsed) {
  if (!wantUsed?.length) return true;
  if (!got?.used) return false;
  return (
    got.used.length === wantUsed.length &&
    got.used.every((i, n) => i === wantUsed[n])
  );
}

let failed = 0;
for (const c of file.cases) {
  const mode = c.mode === "farkle" ? "farkle" : "bones";
  let ok = true;
  let detail = "";

  if (c.op === "score_dice") {
    ok = sameOutcome(scoreDice(mode, c.dice), c.want);
    if (!ok) detail = `got ${JSON.stringify(scoreDice(mode, c.dice))}`;
  } else if (c.op === "score_held") {
    const got = scoreHeld(mode, c.dice, c.selected);
    ok = sameOutcome(got, c.want) && sameUsed(got, c.want?.used);
    if (!ok) detail = `got ${JSON.stringify(got)}`;
  } else if (c.op === "can_keep_die") {
    const got = canKeepDie(mode, c.dice, c.index);
    ok = got === c.keep;
    if (!ok) detail = `got ${got}`;
  } else if (c.op === "has_playable_keep") {
    const got = hasPlayableKeep(
      mode,
      c.dice,
      c.score,
      c.turn_points,
      c.on_board,
      c.win_score,
    );
    ok = got === c.playable;
    if (!ok) detail = `got ${got}`;
  } else if (c.op === "selection_playable") {
    const got = selectionPlayable(
      scoreHeld(mode, c.dice, c.selected),
      c.score,
      c.turn_points,
      c.on_board,
      c.win_score,
    );
    ok = got === c.playable;
    if (!ok) detail = `got ${got}`;
  } else {
    console.error(`unknown op ${c.op} in ${c.id}`);
    failed += 1;
    continue;
  }

  if (!ok) {
    const expected = "playable" in c ? c.playable : "keep" in c ? c.keep : c.want;
    console.error(`${c.id}: expected ${JSON.stringify(expected)} ${detail}`);
    failed += 1;
  }
}

if (failed) {
  process.exit(1);
}
console.log(`scoring fixtures: ${file.cases.length} cases ok`);