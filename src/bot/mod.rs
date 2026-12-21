//! Computer players use the same public dice and legal actions as human players.

mod strategy;

use crate::game::Room;
use crate::protocol::{BotDifficulty, DEFAULT_BOT_BUST_DELAY_MS, DEFAULT_BOT_DELAY_MS, GamePhase};
use strategy::{Strategy, keeps};
use uuid::Uuid;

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
    if room.acting_player_id() != Some(player_id) {
        return None;
    }
    let actor = room.player_index(player_id)?;
    let me = &room.players[actor];
    match room.phase {
        GamePhase::StealWindow => {
            let pending = room.pending_bank.as_ref()?;
            if !me.on_board || !(1..room.dice_count()).contains(&pending.leftover) {
                return Some(BotAction::DeclineSteal);
            }
            let banker = &room.players[room.player_index(pending.player_id)?];
            let banker_gap = room.win_score.saturating_sub(banker.score);
            let steal = if me.bot_difficulty == BotDifficulty::Easy {
                (pending.leftover <= 2 && pending.points >= 200)
                    || (pending.leftover <= 3 && pending.points >= 400)
                    || (pending.leftover <= 4 && banker_gap.saturating_sub(pending.points) <= 300)
            } else {
                Strategy::new(room, actor).steal(pending, banker_gap)
            };
            Some(if steal {
                BotAction::Steal
            } else {
                BotAction::DeclineSteal
            })
        }
        GamePhase::Playing if !room.awaiting_keep => Some(BotAction::Roll {
            keep_indices: vec![],
        }),
        GamePhase::Playing => {
            let gap = room
                .win_score
                .saturating_sub(me.score)
                .saturating_sub(room.turn_points);
            let mut choices = Vec::new();
            for held in keeps(room.mode, &room.dice) {
                if held.auto_win || held.points == gap {
                    return Some(BotAction::Bank { indices: held.used });
                }
                if held.points < gap {
                    choices.push(held);
                }
            }
            if me.bot_difficulty == BotDifficulty::Hard {
                return Strategy::new(room, actor).play(room, choices);
            }
            if me.bot_difficulty == BotDifficulty::Normal {
                // Normal takes the biggest legal score, then banks on a short or solid turn.
                let held = choices
                    .into_iter()
                    .max_by_key(|h| (h.points, h.used.len()))?;
                let total = room.turn_points + held.points;
                let left = room.dice.len() - held.used.len();
                if room.bank_total_legal(total) && (!me.on_board || left <= 1 || total >= 400) {
                    return Some(BotAction::Bank { indices: held.used });
                }
                return Some(BotAction::Roll {
                    keep_indices: held.used,
                });
            }

            // Easy takes the smallest scoring keep and banks conservatively.
            let held = choices
                .into_iter()
                .min_by_key(|h| (h.points, std::cmp::Reverse(h.used.len())))?;
            let total = room.turn_points + held.points;
            let left = room.dice.len() - held.used.len();
            if room.bank_total_legal(total)
                && (!me.on_board || left <= 1 || total >= 250 || (left == 2 && total >= 150))
            {
                Some(BotAction::Bank { indices: held.used })
            } else {
                Some(BotAction::Roll {
                    keep_indices: held.used,
                })
            }
        }
        GamePhase::Lobby | GamePhase::Finished => None,
    }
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
