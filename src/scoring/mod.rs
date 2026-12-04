//! Dice scoring for Bones (5 dice) and Farkle (6 dice).
//!
//! Browser hints live in `web/scoring.js` and must stay aligned; both are checked
//! against `fixtures/scoring.json` in CI (`tests/scoring_fixtures.rs`).
//!
//! Shared:
//! - 1 → 100, 5 → 50
//! - three 1s → 1000; other three of a kind → face × 100
//! - four of a kind → 2× three-of-a-kind; five → 3× (Farkle)
//! - a full set (Bones 5 / Farkle 6 of a kind) → automatic win
//!
//! Farkle extras: three pairs / straight 1–6 = 1500; two triplets = 2500

use crate::protocol::GameMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScoreOutcome {
    pub points: u32,
    pub auto_win: bool,
}

fn face_counts(dice: &[u8]) -> Option<[u8; 7]> {
    if dice.iter().any(|&d| !(1..=6).contains(&d)) {
        return None;
    }
    let mut counts = [0u8; 7];
    for &d in dice {
        counts[d as usize] += 1;
    }
    Some(counts)
}

fn is_straight(counts: &[u8; 7]) -> bool {
    (1..=6).all(|face| counts[face] == 1)
}

fn is_three_pairs(counts: &[u8; 7]) -> bool {
    (1..=6).filter(|&face| counts[face] == 2).count() == 3
        && (1..=6).all(|face| counts[face] == 0 || counts[face] == 2)
}

fn is_two_triplets(counts: &[u8; 7]) -> bool {
    (1..=6).filter(|&face| counts[face] == 3).count() == 2
        && (1..=6).all(|face| counts[face] == 0 || counts[face] == 3)
}

fn farkle_special(counts: &[u8; 7], len: usize) -> Option<ScoreOutcome> {
    if len != 6 {
        return None;
    }
    if is_straight(counts) || is_three_pairs(counts) {
        return Some(ScoreOutcome {
            points: 1500,
            auto_win: false,
        });
    }
    if is_two_triplets(counts) {
        return Some(ScoreOutcome {
            points: 2500,
            auto_win: false,
        });
    }
    None
}

fn three_of_a_kind_value(face: u8) -> u32 {
    if face == 1 { 1000 } else { (face as u32) * 100 }
}

/// Points for n-of-a-kind (n ≥ 3): (n-2)× three-of-a-kind value.
fn kind_points(face: u8, count: u8) -> u32 {
    let n = count.min(6);
    if n < 3 {
        return 0;
    }
    three_of_a_kind_value(face) * u32::from(n - 2)
}

fn score_n_of_a_kind(mode: GameMode, counts: &[u8; 7]) -> Option<ScoreOutcome> {
    let auto_win_at = mode.dice_count() as u8;
    for (_, &count) in counts.iter().enumerate().skip(1) {
        if count == auto_win_at {
            return Some(ScoreOutcome {
                points: 0,
                auto_win: true,
            });
        }
    }

    let mut points = 0u32;
    for (face, &count) in counts.iter().enumerate().skip(1) {
        let mut c = count;
        if c == 0 {
            continue;
        }

        if c >= 3 {
            let taken = c.min(6);
            points += kind_points(face as u8, taken);
            c -= taken;
        }

        match face {
            1 => points += (c as u32) * 100,
            5 => points += (c as u32) * 50,
            _ if c > 0 => return None,
            _ => {}
        }
    }

    if points == 0 {
        None
    } else {
        Some(ScoreOutcome {
            points,
            auto_win: false,
        })
    }
}

/// Score a multiset of die faces. Returns `None` if any die cannot be used
/// in a scoring combination.
pub fn score_dice(mode: GameMode, dice: &[u8]) -> Option<ScoreOutcome> {
    if dice.is_empty() {
        return None;
    }
    let counts = face_counts(dice)?;
    if mode == GameMode::Farkle
        && let Some(special) = farkle_special(&counts, dice.len())
    {
        return Some(special);
    }
    score_n_of_a_kind(mode, &counts)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldScore {
    pub points: u32,
    pub auto_win: bool,
    pub used: Vec<usize>,
}

/// Score only complete combinations in a selection. Dead leftover faces
/// (e.g. a lone 6, or a 2 next to three 6s) are ignored, not rejected.
pub fn score_held(mode: GameMode, dice: &[u8], selected: &[usize]) -> Option<HeldScore> {
    if selected.is_empty() {
        return None;
    }
    let mut seen = vec![false; dice.len()];
    let mut by_face: [Vec<usize>; 7] = Default::default();
    for &i in selected {
        if i >= dice.len() || seen[i] {
            return None;
        }
        let face = dice[i];
        if !(1..=6).contains(&face) {
            return None;
        }
        seen[i] = true;
        by_face[face as usize].push(i);
    }

    let mut counts = [0u8; 7];
    let mut used_all = Vec::with_capacity(selected.len());
    for face in 1..=6 {
        counts[face] = by_face[face].len() as u8;
        used_all.extend(by_face[face].iter().copied());
    }

    if mode == GameMode::Farkle
        && let Some(special) = farkle_special(&counts, selected.len())
    {
        return Some(HeldScore {
            points: special.points,
            auto_win: false,
            used: used_all,
        });
    }

    let auto_win_at = mode.dice_count();
    for (_, idxs) in by_face.iter().enumerate().skip(1) {
        if idxs.len() == auto_win_at {
            return Some(HeldScore {
                points: 0,
                auto_win: true,
                used: idxs.clone(),
            });
        }
    }

    let mut points = 0u32;
    let mut used = Vec::new();
    for (face, idxs) in by_face.iter().enumerate().skip(1) {
        let idxs = idxs.as_slice();
        let mut c = idxs.len();
        if c == 0 {
            continue;
        }
        let mut take = 0usize;
        if c >= 3 {
            let taken = c.min(6);
            points += kind_points(face as u8, taken as u8);
            take += taken;
            c -= taken;
        }
        match face {
            1 => {
                points += (c as u32) * 100;
                take += c;
            }
            5 => {
                points += (c as u32) * 50;
                take += c;
            }
            _ => {}
        }
        used.extend(idxs.iter().copied().take(take));
    }

    if points == 0 {
        None
    } else {
        Some(HeldScore {
            points,
            auto_win: false,
            used,
        })
    }
}

pub fn has_any_score(mode: GameMode, dice: &[u8]) -> bool {
    if dice.is_empty() {
        return false;
    }
    let Some(counts) = face_counts(dice) else {
        return false;
    };
    if mode == GameMode::Farkle && farkle_special(&counts, dice.len()).is_some() {
        return true;
    }
    if counts[1] > 0 || counts[5] > 0 {
        return true;
    }
    (2..=6).any(|face| counts[face] >= 3)
}

fn full_hand_special(mode: GameMode, dice: &[u8]) -> bool {
    if mode != GameMode::Farkle {
        return false;
    }
    face_counts(dice).is_some_and(|counts| farkle_special(&counts, dice.len()).is_some())
}

/// A die can be kept if it is a 1 or 5, its face has at least three showing,
/// or (Farkle) the full roll is a special combination that includes it.
pub fn can_keep_die(mode: GameMode, dice: &[u8], index: usize) -> bool {
    let Some(&face) = dice.get(index) else {
        return false;
    };
    if face == 1 || face == 5 {
        return true;
    }
    if !(2..=6).contains(&face) {
        return false;
    }
    if dice.iter().filter(|&&d| d == face).count() >= 3 {
        return true;
    }
    full_hand_special(mode, dice)
}

/// True if some non-empty selection scores and, when `on_board`, keeps
/// `score + turn_points + kept` at or under `win_score` (auto-wins always count).
pub fn has_playable_keep(
    mode: GameMode,
    dice: &[u8],
    score: u32,
    turn_points: u32,
    on_board: bool,
    win_score: u32,
) -> bool {
    let n = dice.len();
    if n == 0 || n > 16 {
        return false;
    }
    for mask in 1usize..(1usize << n) {
        let indices: Vec<usize> = (0..n).filter(|i| (mask & (1 << i)) != 0).collect();
        let Some(held) = score_held(mode, dice, &indices) else {
            continue;
        };
        if held.auto_win {
            return true;
        }
        if held.points == 0 {
            continue;
        }
        if !on_board {
            return true;
        }
        let pending = turn_points.saturating_add(held.points);
        if score.saturating_add(pending) <= win_score {
            return true;
        }
    }
    false
}

/// Whether a scored selection is usable while on the board (exact `win_score` cap).
pub fn selection_playable(
    mode: GameMode,
    dice: &[u8],
    selected: &[usize],
    score: u32,
    turn_points: u32,
    on_board: bool,
    win_score: u32,
) -> bool {
    let Some(held) = score_held(mode, dice, selected) else {
        return false;
    };
    if held.auto_win {
        return true;
    }
    if held.points == 0 {
        return false;
    }
    if !on_board {
        return true;
    }
    let pending = turn_points.saturating_add(held.points);
    score.saturating_add(pending) <= win_score
}

#[cfg(test)]
pub fn score_selection(mode: GameMode, dice: &[u8], selected: &[usize]) -> Option<ScoreOutcome> {
    if selected.is_empty() {
        return None;
    }
    let mut seen = vec![false; dice.len()];
    let mut picked = Vec::with_capacity(selected.len());
    for &i in selected {
        if i >= dice.len() || seen[i] {
            return None;
        }
        seen[i] = true;
        picked.push(dice[i]);
    }
    score_dice(mode, &picked)
}

#[cfg(test)]
mod tests;
