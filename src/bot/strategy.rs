//! Bounded lookahead over public information. Nothing here samples the game's RNG.

use super::BotAction;
use crate::game::{PendingBank, Room};
use crate::protocol::{BotDifficulty, GameMode};
use crate::scoring::{HeldScore, score_held};
use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

/// Ignore supersets with unused dice: their actual keep is already another mask.
pub(super) fn keeps(mode: GameMode, dice: &[u8]) -> impl Iterator<Item = HeldScore> {
    (1..1usize << dice.len()).filter_map(move |mask| {
        let indices: Vec<_> = (0..dice.len()).filter(|i| mask & (1 << i) != 0).collect();
        score_held(mode, dice, &indices).filter(|held| held.used.len() == indices.len())
    })
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Keep {
    points: u32,
    left: usize,
    auto_win: bool,
}

impl Keep {
    fn new(count: usize, held: &HeldScore) -> Self {
        Self {
            points: held.points,
            left: count - held.used.len(),
            auto_win: held.auto_win,
        }
    }
}

struct Outcome {
    chance: f64,
    choices: Vec<Keep>,
}

// Hands with identical decisions are interchangeable. Build once per mode,
// not once per bot or per room. A blank contributes zero to every expectation.
struct Rolls(Vec<Vec<Outcome>>);

impl Rolls {
    fn for_mode(mode: GameMode) -> &'static Self {
        static BONES: LazyLock<Rolls> = LazyLock::new(|| Rolls::new(GameMode::Bones));
        static FARKLE: LazyLock<Rolls> = LazyLock::new(|| Rolls::new(GameMode::Farkle));
        match mode {
            GameMode::Bones => &BONES,
            GameMode::Farkle => &FARKLE,
        }
    }

    fn new(mode: GameMode) -> Self {
        // Generate sorted hands, weighting each by its number of permutations.
        fn visit(
            mode: GameMode,
            dice: &mut Vec<u8>,
            ways: u32,
            groups: &mut [BTreeMap<Vec<Keep>, u32>],
        ) {
            let n = dice.len();
            let mut choices: Vec<_> = keeps(mode, dice).map(|h| Keep::new(n, &h)).collect();
            if !choices.is_empty() {
                choices.sort_unstable();
                choices.dedup();
                *groups[n].entry(choices).or_default() += ways;
            }
            if n < mode.dice_count() {
                for face in dice.last().copied().unwrap_or(1)..=6 {
                    dice.push(face);
                    let repeats = dice.iter().filter(|&&d| d == face).count();
                    visit(mode, dice, ways * (n + 1) as u32 / repeats as u32, groups);
                    dice.pop();
                }
            }
        }

        let mut groups = vec![BTreeMap::new(); mode.dice_count() + 1];
        visit(mode, &mut Vec::new(), 1, &mut groups);
        Self(
            groups
                .into_iter()
                .enumerate()
                .map(|(n, group)| {
                    group
                        .into_iter()
                        .map(|(choices, ways)| Outcome {
                            chance: f64::from(ways) / 6_f64.powi(n as i32),
                            choices,
                        })
                        .collect()
                })
                .collect(),
        )
    }

    /// Chance a steal takes or burns the bank. A blank returns the points.
    /// If the bank already meets or exceeds the thief's gap, every scoring
    /// roll overshoots and burns; the thief still has to keep a die to win.
    fn denial_chance(&self, dice: usize, bank: u32, gap: u32) -> f64 {
        self.0[dice]
            .iter()
            .filter(|outcome| bank >= gap || outcome.choices[0].points <= gap - bank)
            .map(|outcome| outcome.chance)
            .sum()
    }

    #[cfg(test)]
    fn scoring_chance(&self, dice: usize) -> f64 {
        self.0[dice].iter().map(|outcome| outcome.chance).sum()
    }
}

pub(super) struct Strategy {
    rolls: &'static Rolls,
    full: usize,
    gap: u32,
    minimum: u32,
    on_board: bool,
    next_gap: Option<u32>,
    pressure: f64,
    hard: bool,
    cache: HashMap<(usize, u32, u8), f64>,
}

impl Strategy {
    pub(super) fn new(room: &Room, actor: usize) -> Self {
        let me = &room.players[actor];
        let hard = me.bot_difficulty == BotDifficulty::Hard;
        let next = &room.players[room.next_player_index_from(actor)];
        let leader = room
            .players
            .iter()
            .filter(|p| !p.forfeited && p.id != me.id && p.on_board)
            .map(|p| p.score)
            .max();
        // A small bank is worth less if a rival could finish next turn.
        let pressure = leader.filter(|_| hard).map_or(0.0, |score| {
            let danger = (f64::from(room.win_score) * 0.2).clamp(1.0, 1_000.0);
            (1.0 - f64::from(room.win_score.saturating_sub(score)) / danger).max(0.0)
        });
        Self {
            rolls: Rolls::for_mode(room.mode),
            full: room.dice_count(),
            gap: room.win_score.saturating_sub(me.score),
            minimum: if me.on_board { 0 } else { room.board_threshold },
            on_board: me.on_board,
            next_gap: (hard && me.on_board && next.on_board && next.id != me.id)
                .then(|| room.win_score.saturating_sub(next.score)),
            pressure,
            hard,
            cache: HashMap::new(),
        }
    }

    fn horizon(&self) -> u8 {
        if self.hard { 3 } else { 1 }
    }

    pub(super) fn play(&mut self, room: &Room, choices: Vec<HeldScore>) -> Option<BotAction> {
        let mut best = None;
        let mut best_value = f64::NEG_INFINITY;
        for held in choices {
            let keep = Keep::new(room.dice.len(), &held);
            let (value, bank) = self.evaluate(keep, room.turn_points, self.horizon());
            if value > best_value {
                best_value = value;
                best = Some(if bank {
                    BotAction::Bank { indices: held.used }
                } else {
                    BotAction::Roll {
                        keep_indices: held.used,
                    }
                });
            }
        }
        best
    }

    // Values are measured in point equivalents, not claimed win probabilities.
    // Reward a finish above any ordinary bank, and getting onto the board
    // (which unlocks steals) above accumulating the same points later.
    fn evaluate(&mut self, keep: Keep, turn: u32, depth: u8) -> (f64, bool) {
        if keep.auto_win {
            return (f64::from(self.gap.min(4_000)) + 1_000.0, true);
        }
        if keep.points > self.gap.saturating_sub(turn) {
            return (0.0, false);
        }
        let total = turn + keep.points;
        if total == self.gap {
            return (f64::from(total) + 1_000.0, true);
        }
        let points = f64::from(total);
        let bank = if total < self.minimum {
            // At the horizon give partial credit for progress, never permission
            // to bank below the board minimum.
            if depth == 0 {
                return (points * 0.25, false);
            }
            0.0
        } else if !self.on_board {
            points + 200.0
        } else {
            let mut value = points - self.pressure * (points * 0.35).min(150.0);
            if let Some(gap) = self.next_gap.filter(|_| keep.left > 0) {
                // A steal is not automatic, so only shade the bank a little.
                value *= 1.0 - 0.2 * self.rolls.denial_chance(keep.left, total, gap);
            }
            value
        };
        if depth == 0 {
            return (bank, true);
        }
        let dice = if keep.left == 0 { self.full } else { keep.left };
        let roll = self.roll_value(dice, total, depth);
        (bank.max(roll), bank >= roll && total >= self.minimum)
    }

    fn roll_value(&mut self, dice: usize, turn: u32, depth: u8) -> f64 {
        let key = (dice, turn, depth);
        if let Some(&value) = self.cache.get(&key) {
            return value;
        }
        let mut value = 0.0;
        for outcome in &self.rolls.0[dice] {
            let mut best = 0.0_f64;
            for &keep in &outcome.choices {
                best = best.max(self.evaluate(keep, turn, depth - 1).0);
            }
            value += outcome.chance * best;
        }
        self.cache.insert(key, value);
        value
    }

    pub(super) fn steal(&mut self, pending: &PendingBank, banker_gap: u32) -> bool {
        // Steal with the same one-roll comparison Normal uses, so a deeper
        // search does not talk Hard out of a clearly better leftover hand.
        let fresh = self.roll_value(self.full, 0, 1);
        let stolen = self.roll_value(pending.leftover, pending.points, 1);
        if !self.hard {
            return stolen > fresh;
        }
        let mut value = stolen;
        // Stolen EV already counts points we keep. Add a denial bonus only when
        // the banker would be close to winning if the bank stands.
        if banker_gap.saturating_sub(pending.points) <= 400 {
            let denial = self
                .rolls
                .denial_chance(pending.leftover, pending.points, self.gap);
            value += denial * f64::from(pending.points) * 0.35;
        }
        value > fresh
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roll_tables_cover_every_hand() {
        for mode in [GameMode::Bones, GameMode::Farkle] {
            let rolls = Rolls::for_mode(mode);
            for dice in 1..=mode.dice_count() {
                let scoring = rolls.scoring_chance(dice);
                assert!(
                    scoring > 0.0 && scoring < 1.0,
                    "{mode:?} {dice} dice scoring chance {scoring}"
                );
                let total_ways: u32 = rolls.0[dice]
                    .iter()
                    .map(|outcome| (outcome.chance * 6_f64.powi(dice as i32)).round() as u32)
                    .sum();
                assert!(total_ways < 6u32.pow(dice as u32));
            }
        }
    }

    #[test]
    fn equal_gap_steal_burns_on_any_score() {
        let rolls = Rolls::for_mode(GameMode::Bones);
        let scoring = rolls.scoring_chance(3);
        assert!((rolls.denial_chance(3, 200, 200) - scoring).abs() < 1e-12);
        assert!((rolls.denial_chance(3, 250, 200) - scoring).abs() < 1e-12);
        assert!(rolls.denial_chance(3, 150, 200) < scoring);
        assert!(rolls.denial_chance(3, 150, 200) > 0.0);
    }
}
