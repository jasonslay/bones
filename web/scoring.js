// Scoring hints for the table UI. Must match `src/scoring.rs`; CI runs both
// against `fixtures/scoring.json` via `scripts/check-scoring-fixtures.mjs`.

function faceCounts(dice) {
  const counts = [0, 0, 0, 0, 0, 0, 0];
  for (const face of dice) {
    if (face >= 1 && face <= 6) counts[face] += 1;
  }
  return counts;
}

function isStraight(counts) {
  for (let face = 1; face <= 6; face++) {
    if (counts[face] !== 1) return false;
  }
  return true;
}

function isThreePairs(counts) {
  let pairs = 0;
  for (let face = 1; face <= 6; face++) {
    if (counts[face] === 2) pairs += 1;
    else if (counts[face] !== 0) return false;
  }
  return pairs === 3;
}

function isTwoTriplets(counts) {
  let trips = 0;
  for (let face = 1; face <= 6; face++) {
    if (counts[face] === 3) trips += 1;
    else if (counts[face] !== 0) return false;
  }
  return trips === 2;
}

function farkleSpecial(counts, len) {
  if (len !== 6) return null;
  if (isStraight(counts) || isThreePairs(counts)) {
    return { points: 1500, autoWin: false };
  }
  if (isTwoTriplets(counts)) return { points: 2500, autoWin: false };
  return null;
}

function threeOfAKindValue(face) {
  return face === 1 ? 1000 : face * 100;
}

function kindPoints(face, count) {
  const n = Math.min(count, 6);
  if (n < 3) return 0;
  return threeOfAKindValue(face) * (n - 2);
}

function diceCountForMode(mode) {
  return mode === "farkle" ? 6 : 5;
}

function fullHandSpecial(mode, dice) {
  if (mode !== "farkle") return false;
  const counts = faceCounts(dice);
  return !!farkleSpecial(counts, dice.length);
}

/** Score a multiset of die faces (full roll or kept faces only). */
export function scoreDice(mode, dice) {
  if (!dice.length) return null;
  if (dice.some((d) => d < 1 || d > 6)) return null;
  const counts = faceCounts(dice);
  if (mode === "farkle") {
    const special = farkleSpecial(counts, dice.length);
    if (special) return special;
  }
  const autoWinAt = diceCountForMode(mode);
  for (let face = 1; face <= 6; face++) {
    if (counts[face] === autoWinAt) {
      return { points: 0, autoWin: true };
    }
  }
  let points = 0;
  for (let face = 1; face <= 6; face++) {
    let c = counts[face];
    if (!c) continue;
    if (c >= 3) {
      const taken = Math.min(c, 6);
      points += kindPoints(face, taken);
      c -= taken;
    }
    if (face === 1) points += c * 100;
    else if (face === 5) points += c * 50;
    else if (c > 0) return null;
  }
  if (points === 0) return null;
  return { points, autoWin: false };
}

/**
 * Score a selection by die index; ignores dead faces in the selection (parity with Rust `score_held`).
 */
export function scoreHeld(mode, dice, selected) {
  if (!selected.length) return null;
  const seen = new Array(dice.length).fill(false);
  const byFace = Array.from({ length: 7 }, () => []);
  for (const i of selected) {
    if (i >= dice.length || seen[i]) return null;
    const face = dice[i];
    if (face < 1 || face > 6) return null;
    seen[i] = true;
    byFace[face].push(i);
  }

  const counts = [0, 0, 0, 0, 0, 0, 0];
  const usedAll = [];
  for (let face = 1; face <= 6; face++) {
    counts[face] = byFace[face].length;
    usedAll.push(...byFace[face]);
  }

  if (mode === "farkle") {
    const special = farkleSpecial(counts, selected.length);
    if (special) {
      return { points: special.points, autoWin: false, used: usedAll };
    }
  }

  const autoWinAt = diceCountForMode(mode);
  for (let face = 1; face <= 6; face++) {
    if (byFace[face].length === autoWinAt) {
      return { points: 0, autoWin: true, used: [...byFace[face]] };
    }
  }

  let points = 0;
  const used = [];
  for (let face = 1; face <= 6; face++) {
    const idxs = byFace[face];
    let c = idxs.length;
    if (c === 0) continue;
    let take = 0;
    if (c >= 3) {
      const taken = Math.min(c, 6);
      points += kindPoints(face, taken);
      take += taken;
      c -= taken;
    }
    if (face === 1) {
      points += c * 100;
      take += c;
    } else if (face === 5) {
      points += c * 50;
      take += c;
    }
    used.push(...idxs.slice(0, take));
  }

  if (points === 0) return null;
  return { points, autoWin: false, used };
}

export function canKeepDie(mode, dice, index) {
  const face = dice[index];
  if (face === 1 || face === 5) return true;
  if (face < 2 || face > 6) return false;
  if (dice.filter((d) => d === face).length >= 3) return true;
  return fullHandSpecial(mode, dice);
}

/** True if some non-empty scoring selection fits, including on the first turn. */
export function hasPlayableKeep(
  mode,
  dice,
  score,
  turnPoints,
  onBoard,
  winScore,
) {
  const n = dice.length;
  if (n === 0 || n > 16) return false;
  for (let mask = 1; mask < 1 << n; mask++) {
    const indices = [];
    for (let i = 0; i < n; i++) {
      if (mask & (1 << i)) indices.push(i);
    }
    const held = scoreHeld(mode, dice, indices);
    if (selectionPlayable(held, score, turnPoints, onBoard, winScore)) return true;
  }
  return false;
}

/** The exact win cap applies even before a player's first bank. */
export function selectionPlayable(
  held,
  score,
  turnPoints,
  _onBoard,
  winScore,
) {
  if (!held) return false;
  if (held.autoWin) return true;
  if (!(held.points > 0)) return false;
  const pending = turnPoints + held.points;
  return score + pending <= winScore;
}

/** Preview a roll or bank before sending the selected indices to the server. */
export function turnPreview(game, player, selected) {
  const { mode, dice = [], turn_points: turn, awaiting_keep: picking, win_score: limit } = game;
  const held = picking ? scoreHeld(mode, dice, selected) : null;
  const points = turn + (held?.points ?? 0);
  const autoWin = !!held?.autoWin;
  const playable = picking
    ? selectionPlayable(held, player.score, turn, player.on_board, limit)
    : player.score + points <= limit;
  const shortfall = player.on_board || autoWin ? 0 : Math.max(0, game.board_threshold - points);
  // A partial group can be selected without actually contributing to the keep.
  const used = picking ? (held?.used.length ?? 0) : (game.selected?.length ?? 0);
  const full = diceCountForMode(mode);
  const count = game.bust ? full : (dice.length - used || full);
  return {
    points,
    count,
    shortfall,
    autoWin,
    overLimit: !!held && !playable,
    canRoll: playable && !autoWin,
    canBank: autoWin || (playable && points > 0 && shortfall === 0),
    mulligan: !player.on_board && !picking && turn === 0 && count === full,
  };
}

// Only the cheapest possible keep matters for whether a roll busts. An
// automatic win needs no room; a blank (Infinity) alone can earn a mulligan.
function cheapestKeep(mode, counts, count) {
  if (counts.includes(diceCountForMode(mode))) return 0;
  if (counts[5]) return 50;
  if (counts[1]) return 100;
  const triple = counts.findIndex((n) => n >= 3);
  if (triple >= 0) return threeOfAKindValue(triple);
  if (mode === "farkle") return farkleSpecial(counts, count)?.points ?? Infinity;
  return Infinity;
}

const rollDistributions = new Map();

function rollDistribution(mode, count) {
  const key = `${mode}:${count}`;
  if (rollDistributions.has(key)) return rollDistributions.get(key);
  // Visit each sorted hand once (at most 462), weighting by its permutations.
  const frequencies = new Map();
  const counts = Array(7).fill(0);
  function visit(firstFace, size, ways) {
    if (size === count) {
      const cost = cheapestKeep(mode, counts, count);
      frequencies.set(cost, (frequencies.get(cost) ?? 0) + ways);
      return;
    }
    for (let face = firstFace; face <= 6; face++) {
      counts[face]++;
      visit(face, size + 1, ways * (size + 1) / counts[face]);
      counts[face]--;
    }
  }
  visit(1, 0, 1);
  rollDistributions.set(key, frequencies);
  return frequencies;
}

/** Exact probability of busting on the next roll, including any automatic re-roll. */
export function bustOdds(mode, count, room, mulligan = false) {
  const full = diceCountForMode(mode);
  if (!Number.isInteger(count) || count < 1 || count > full) return null;
  const frequencies = rollDistribution(mode, count);
  const total = 6 ** count;
  const blankCount = frequencies.get(Infinity) ?? 0;
  let overCount = 0;
  for (const [cost, ways] of frequencies) {
    if (cost > 0 && cost > room && cost < Infinity) overCount += ways;
  }
  const bust = (overCount + blankCount) / total;
  return mulligan && count === full ? (overCount + blankCount * bust) / total : bust;
}

/** @deprecated UI helper — prefer scoreHeld(mode, dice, indices). */
export function scoreHeldFaces(faces, mode) {
  return scoreDice(mode, faces);
}

export function ofAKindWinLabel(mode) {
  return mode === "farkle" ? "six of a kind" : "five of a kind";
}