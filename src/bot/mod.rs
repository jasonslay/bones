//! Computer players for multiplayer testing.

use crate::game::Room;
use crate::protocol::{BotDifficulty, DEFAULT_BOT_BUST_DELAY_MS, DEFAULT_BOT_DELAY_MS, GamePhase};
use crate::scoring::{score_held, selection_playable};
use uuid::Uuid;

fn difficulty_for(room: &Room, player_id: Uuid) -> BotDifficulty {
    room.player_index(player_id)
        .map(|i| room.players[i].bot_difficulty)
        .unwrap_or(BotDifficulty::Normal)
}

pub fn delay_ms() -> u64 {
    std::env::var("BONES_BOT_DELAY_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|&ms| ms > 0)
        .unwrap_or(DEFAULT_BOT_DELAY_MS)
}

pub fn bust_delay_ms() -> u64 {
    std::env::var("BONES_BOT_BUST_DELAY_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|&ms| ms > 0)
        .unwrap_or(DEFAULT_BOT_BUST_DELAY_MS)
}

/// How long to wait before the acting bot plays (longer right after a bust).
pub fn schedule_delay_ms(room: &Room) -> u64 {
    if room.bust_showing {
        bust_delay_ms()
    } else {
        delay_ms()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotAction {
    Roll { keep_indices: Vec<usize> },
    Bank { indices: Vec<usize> },
    Steal,
    DeclineSteal,
}

pub fn decide(room: &Room, player_id: Uuid) -> Option<BotAction> {
    match room.phase {
        GamePhase::StealWindow => {
            if room.acting_player_id() != Some(player_id) {
                return None;
            }
            Some(
                if should_steal(room, player_id, difficulty_for(room, player_id)) {
                    BotAction::Steal
                } else {
                    BotAction::DeclineSteal
                },
            )
        }
        GamePhase::Playing => {
            if room.current_player().is_some_and(|p| p.id == player_id) {
                Some(decide_playing_turn(room, player_id))
            } else {
                None
            }
        }
        GamePhase::Lobby | GamePhase::Finished => None,
    }
}

fn decide_playing_turn(room: &Room, player_id: Uuid) -> BotAction {
    let idx = room.player_index(player_id).expect("current bot");
    let me = &room.players[idx];
    if room.awaiting_keep && !room.dice.is_empty() && !room.bust_showing {
        let difficulty = difficulty_for(room, player_id);
        let Some((indices, held)) = best_keep(room, me.score, me.on_board, difficulty) else {
            return BotAction::Roll {
                keep_indices: vec![],
            };
        };
        if held.auto_win {
            return BotAction::Bank { indices };
        }
        let turn_total = room.turn_points.saturating_add(held.points);
        let dice_left = room.dice.len().saturating_sub(held.used.len());
        let can_bank = room.bank_total_legal(turn_total);

        if can_bank
            && should_bank_after_keep(
                room,
                me.on_board,
                me.score,
                turn_total,
                dice_left,
                difficulty,
            )
        {
            return BotAction::Bank { indices };
        }
        return BotAction::Roll {
            keep_indices: indices,
        };
    }
    BotAction::Roll {
        keep_indices: vec![],
    }
}

/// When banking is legal, prefer ending the turn in these situations.
fn should_bank_after_keep(
    room: &Room,
    on_board: bool,
    score: u32,
    turn_total: u32,
    dice_left: usize,
    difficulty: BotDifficulty,
) -> bool {
    if !on_board {
        return turn_total >= room.board_threshold;
    }
    if score.saturating_add(turn_total) == room.win_score {
        return true;
    }
    match difficulty {
        BotDifficulty::Easy => {
            dice_left == 0
                || turn_total >= 250
                || dice_left == 1
                || (dice_left == 2 && turn_total >= 150)
        }
        BotDifficulty::Normal => dice_left == 0 || turn_total >= 400 || dice_left == 1,
        BotDifficulty::Hard => {
            dice_left == 0 || turn_total >= 600 || (dice_left == 1 && turn_total >= 350)
        }
    }
}

fn best_keep(
    room: &Room,
    score: u32,
    on_board: bool,
    difficulty: BotDifficulty,
) -> Option<(Vec<usize>, crate::scoring::HeldScore)> {
    let mode = room.mode;
    let dice = &room.dice;
    let n = dice.len();
    let mut best: Option<(Vec<usize>, crate::scoring::HeldScore)> = None;
    for mask in 1usize..(1usize << n) {
        let indices: Vec<usize> = (0..n).filter(|i| (mask & (1 << i)) != 0).collect();
        let Some(held) = score_held(mode, dice, &indices) else {
            continue;
        };
        if held.auto_win {
            return Some((indices, held));
        }
        if held.points == 0 {
            continue;
        }
        if !selection_playable(
            mode,
            dice,
            &indices,
            score,
            room.turn_points,
            on_board,
            room.win_score,
        ) {
            continue;
        }
        let replace = match &best {
            None => true,
            Some((_, prev)) => match difficulty {
                BotDifficulty::Easy => {
                    held.points < prev.points
                        || (held.points == prev.points && held.used.len() > prev.used.len())
                }
                BotDifficulty::Normal | BotDifficulty::Hard => {
                    held.points > prev.points
                        || (held.points == prev.points && held.used.len() < prev.used.len())
                }
            },
        };
        if replace {
            best = Some((indices, held));
        }
    }
    best
}

fn should_steal(room: &Room, player_id: Uuid, difficulty: BotDifficulty) -> bool {
    let Some(pending) = &room.pending_bank else {
        return false;
    };
    let Some(idx) = room.player_index(player_id) else {
        return false;
    };
    let me = &room.players[idx];
    if !me.on_board {
        return false;
    }
    if pending.leftover == 0 {
        return false;
    }

    let (left2, pts150, left3, pts300, win_gap, left4) = match difficulty {
        BotDifficulty::Easy => (2, 200, 3, 400, 300, 4),
        BotDifficulty::Normal => (2, 150, 3, 300, 500, 4),
        BotDifficulty::Hard => (3, 100, 4, 200, 700, 5),
    };

    if pending.leftover <= left2 && pending.points >= pts150 {
        return true;
    }
    if pending.leftover <= left3 && pending.points >= pts300 {
        return true;
    }
    if let Some(banker_idx) = room.player_index(pending.player_id) {
        let banker = &room.players[banker_idx];
        let after = banker.score.saturating_add(pending.points);
        if after >= room.win_score.saturating_sub(win_gap) && pending.leftover <= left4 {
            return true;
        }
    }
    false
}

fn try_apply(room: &mut Room, player_id: Uuid, action: BotAction) -> Result<(), String> {
    apply(room, player_id, action)
}

/// Apply one bot decision. Returns whether room state changed.
pub fn act(room: &mut Room, player_id: Uuid) -> bool {
    act_with_context(room, None, player_id)
}

pub fn act_with_context(room: &mut Room, room_code: Option<&str>, player_id: Uuid) -> bool {
    let Some(action) = decide(room, player_id) else {
        return false;
    };
    let code_label = room_code
        .map(|s| s.to_string())
        .unwrap_or_else(|| room.code.clone());
    match try_apply(room, player_id, action.clone()) {
        Ok(()) => true,
        Err(err) => {
            if let BotAction::Bank { indices } = &action {
                let fallback = BotAction::Roll {
                    keep_indices: indices.clone(),
                };
                if try_apply(room, player_id, fallback).is_ok() {
                    tracing::warn!(
                        room = %code_label,
                        bot = %player_id,
                        error = %err,
                        "bot bank rejected; kept dice and rolled instead"
                    );
                    return true;
                }
            }
            tracing::error!(
                room = %code_label,
                bot = %player_id,
                action = ?action,
                error = %err,
                "bot action failed; recovering turn"
            );
            room.recover_stuck_bot(player_id);
            true
        }
    }
}

pub fn apply(room: &mut Room, player_id: Uuid, action: BotAction) -> Result<(), String> {
    match action {
        BotAction::Roll { keep_indices } => room.roll(player_id, keep_indices),
        BotAction::Bank { indices } => room.bank(player_id, indices),
        BotAction::Steal => room.steal(player_id),
        BotAction::DeclineSteal => room.decline_steal(player_id),
    }
}

#[cfg(test)]
mod tests;
