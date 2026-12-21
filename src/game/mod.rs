mod roll_log;

use crate::protocol::{
    BotDifficulty, DEFAULT_WIN_SCORE, GameLogEntry, GameLogKind, GameLogPlayer, GameLogPublic,
    GameMode, GamePhase, GameView, PendingBankView, PlayerView, invite_path,
    log_path as game_log_path,
};
use crate::scoring::{can_keep_die, has_any_score, has_playable_keep, score_dice, score_held};
use bevy::prelude::*;
use rand::RngExt;
use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

thread_local! {
    /// Test seam: queued hands consumed by `roll_n` before falling back to RNG.
    static FORCED_ROLLS: RefCell<Vec<Vec<u8>>> = const { RefCell::new(Vec::new()) };
    /// Test seam: pin the random opener picked when a game starts.
    static FORCED_ROUND_STARTER: RefCell<Option<usize>> = const { RefCell::new(None) };
}

#[derive(Resource, Default)]
pub struct GameRooms {
    pub by_code: HashMap<String, Entity>,
}

#[derive(Component, Clone, Debug, Serialize, Deserialize)]
pub struct Room {
    pub code: String,
    pub host_id: Uuid,
    #[serde(default)]
    pub host_grace_until_ms: Option<u64>,
    pub players: Vec<Player>,
    pub phase: GamePhase,
    #[serde(default)]
    pub mode: GameMode,
    #[serde(default = "default_board_threshold")]
    pub board_threshold: u32,
    #[serde(default = "default_win_score")]
    pub win_score: u32,
    /// `None` disables idle forfeit. Missing field on older rooms stays off.
    #[serde(default)]
    pub idle_timeout_secs: Option<u64>,
    /// Shuffle seating when the host starts the game.
    #[serde(default)]
    pub shuffle_player_order: bool,
    #[serde(default)]
    turn_starter_index: usize,
    pub turn_index: usize,
    pub dice: Vec<u8>,
    pub selected: Vec<usize>,
    pub turn_points: u32,
    pub awaiting_keep: bool,
    pub steal_leftover: usize,
    /// Last roll scored nothing; keep those dice on the table until the next roll.
    pub bust_showing: bool,
    /// Off-board opening blank already used this turn's one mulligan.
    #[serde(default)]
    pub mulligan_used: bool,
    /// Faces from the blank opening roll that triggered a mulligan (UI flash).
    #[serde(default)]
    pub mulligan_discarded: Option<Vec<u8>>,
    pub pending_bank: Option<PendingBank>,
    pub winner_id: Option<Uuid>,
    pub status_message: String,
    pub action_deadline_ms: Option<u64>,
    #[serde(default)]
    pub version: u64,
    /// Earliest time (epoch ms) the server should run the acting bot's turn.
    #[serde(default)]
    pub bot_action_at_ms: Option<u64>,
    #[serde(default)]
    event_log: Vec<GameLogEntry>,
    #[serde(default)]
    log_seq: u64,
    /// Unguessable token for read-only public game log URLs.
    #[serde(default = "new_log_token")]
    pub log_token: Uuid,
}

fn new_log_token() -> Uuid {
    Uuid::new_v4()
}

fn default_board_threshold() -> u32 {
    GameMode::Bones.default_board_threshold()
}

fn default_win_score() -> u32 {
    DEFAULT_WIN_SCORE
}

fn validate_win_score(win_score: u32, board_threshold: u32) -> Result<(), String> {
    if win_score == 0 || !win_score.is_multiple_of(50) {
        return Err("Game limit must be a positive multiple of 50".into());
    }
    let min_win = board_threshold.saturating_mul(2);
    if win_score < min_win {
        return Err(format!(
            "Game limit must be at least {} (2× on-the-board minimum)",
            format_points(min_win)
        ));
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Player {
    pub id: Uuid,
    pub seat_key: Uuid,
    pub name: String,
    pub score: u32,
    pub on_board: bool,
    pub connected: bool,
    pub forfeited: bool,
    #[serde(default)]
    pub is_bot: bool,
    #[serde(default)]
    pub bot_difficulty: BotDifficulty,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PendingBank {
    pub player_id: Uuid,
    pub points: u32,
    pub leftover: usize,
}

pub fn generate_code() -> String {
    const CHARS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut rng = rand::rng();
    (0..5)
        .map(|_| CHARS[rng.random_range(0..CHARS.len())] as char)
        .collect()
}

fn roll_n(n: usize) -> Vec<u8> {
    let forced = FORCED_ROLLS.with(|q| {
        let mut q = q.borrow_mut();
        if q.is_empty() {
            None
        } else {
            Some(q.remove(0))
        }
    });
    if let Some(dice) = forced {
        assert_eq!(
            dice.len(),
            n,
            "forced roll has {} dice, expected {n}",
            dice.len()
        );
        return dice;
    }
    let mut rng = rand::rng();
    (0..n).map(|_| rng.random_range(1..=6)).collect()
}

#[cfg(test)]
pub(crate) fn with_forced_rolls<T>(rolls: Vec<Vec<u8>>, f: impl FnOnce() -> T) -> T {
    struct ClearOnDrop;
    impl Drop for ClearOnDrop {
        fn drop(&mut self) {
            FORCED_ROLLS.with(|q| q.borrow_mut().clear());
        }
    }
    FORCED_ROLLS.with(|q| {
        let mut q = q.borrow_mut();
        q.clear();
        q.extend(rolls);
    });
    let _clear = ClearOnDrop;
    f()
}

#[cfg(test)]
pub(crate) fn with_forced_round_starter<T>(index: usize, f: impl FnOnce() -> T) -> T {
    struct ClearOnDrop;
    impl Drop for ClearOnDrop {
        fn drop(&mut self) {
            FORCED_ROUND_STARTER.with(|q| *q.borrow_mut() = None);
        }
    }
    FORCED_ROUND_STARTER.with(|q| *q.borrow_mut() = Some(index));
    let _clear = ClearOnDrop;
    f()
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn of_a_kind_win_label(mode: GameMode) -> &'static str {
    match mode {
        GameMode::Bones => "five of a kind",
        GameMode::Farkle => "six of a kind",
    }
}

fn format_points(n: u32) -> String {
    let digits: Vec<char> = n.to_string().chars().collect();
    let mut out = String::new();
    for (i, ch) in digits.iter().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(*ch);
    }
    out
}

fn format_duration_secs(secs: u64) -> String {
    if secs < 60 {
        if secs == 1 {
            "1 second".into()
        } else {
            format!("{secs} seconds")
        }
    } else {
        let mins = secs / 60;
        if mins == 1 {
            "1 minute".into()
        } else {
            format!("{mins} minutes")
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForfeitCause {
    Manual,
    Timeout,
}

impl Room {
    pub fn new(code: String, host: Player) -> Self {
        let mode = GameMode::Bones;
        Self {
            code,
            host_id: host.id,
            host_grace_until_ms: None,
            players: vec![host],
            phase: GamePhase::Lobby,
            mode,
            board_threshold: mode.default_board_threshold(),
            win_score: DEFAULT_WIN_SCORE,
            idle_timeout_secs: None,
            shuffle_player_order: false,
            turn_starter_index: 0,
            turn_index: 0,
            dice: Vec::new(),
            selected: Vec::new(),
            turn_points: 0,
            awaiting_keep: false,
            steal_leftover: 0,
            bust_showing: false,
            mulligan_used: false,
            mulligan_discarded: None,
            pending_bank: None,
            winner_id: None,
            status_message: "Waiting for players… share the invite link.".into(),
            action_deadline_ms: None,
            version: 0,
            bot_action_at_ms: None,
            event_log: Vec::new(),
            log_seq: 0,
            log_token: Uuid::new_v4(),
        }
    }

    pub fn public_log(&self) -> GameLogPublic {
        GameLogPublic {
            code: self.code.clone(),
            phase: self.phase,
            mode: self.mode,
            board_threshold: self.board_threshold,
            win_score: self.win_score,
            players: self
                .players
                .iter()
                .map(|p| GameLogPlayer {
                    name: p.name.clone(),
                    score: p.score,
                    on_board: p.on_board,
                    forfeited: p.forfeited,
                    is_bot: p.is_bot,
                })
                .collect(),
            events: self.event_log.clone(),
        }
    }

    pub fn event_log(&self) -> &[GameLogEntry] {
        &self.event_log
    }

    fn player_name(&self, player_id: Uuid) -> String {
        self.player_index(player_id)
            .map(|i| self.players[i].name.clone())
            .unwrap_or_else(|| "Player".into())
    }

    fn log_server_dice_roll(
        &self,
        player_id: Uuid,
        roll_kind: roll_log::RollKind,
        dice: &[u8],
        full_hand: bool,
    ) {
        let (is_bot, seat) = self
            .player_index(player_id)
            .map(|i| (self.players[i].is_bot, Some(i)))
            .unwrap_or((false, None));
        roll_log::DiceRollLogEvent::build(
            &self.code, self.mode, roll_kind, player_id, seat, is_bot, dice, full_hand,
        )
        .emit();
    }

    #[allow(clippy::too_many_arguments)]
    fn record_log(
        &mut self,
        kind: GameLogKind,
        player_id: Uuid,
        dice: &[u8],
        dice_before: &[u8],
        points: Option<u32>,
        total: Option<u32>,
        note: &str,
    ) {
        const MAX: usize = 120;
        self.log_seq += 1;
        self.event_log.push(GameLogEntry {
            seq: self.log_seq,
            kind,
            player: self.player_name(player_id),
            dice: dice.to_vec(),
            dice_before: dice_before.to_vec(),
            points,
            total,
            note: note.to_string(),
        });
        if self.event_log.len() > MAX {
            let extra = self.event_log.len() - MAX;
            self.event_log.drain(0..extra);
        }
    }

    pub fn dice_count(&self) -> usize {
        self.mode.dice_count()
    }

    pub fn player_index(&self, id: Uuid) -> Option<usize> {
        self.players.iter().position(|p| p.id == id)
    }

    pub fn seat_index(&self, seat_key: Uuid) -> Option<usize> {
        self.players.iter().position(|p| p.seat_key == seat_key)
    }

    pub fn current_player(&self) -> Option<&Player> {
        self.players.get(self.turn_index)
    }

    pub fn current_player_mut(&mut self) -> Option<&mut Player> {
        self.players.get_mut(self.turn_index)
    }

    pub fn next_player_index(&self) -> usize {
        self.next_player_index_from(self.turn_index)
    }

    pub(crate) fn next_player_index_from(&self, from: usize) -> usize {
        let n = self.players.len();
        if n == 0 {
            return 0;
        }
        for step in 1..=n {
            let idx = (from + step) % n;
            if !self.players[idx].forfeited {
                return idx;
            }
        }
        from
    }

    fn random_active_index(&self) -> usize {
        let forced = FORCED_ROUND_STARTER.with(|q| *q.borrow());
        if let Some(idx) = forced {
            return idx;
        }
        let active: Vec<usize> = self
            .players
            .iter()
            .enumerate()
            .filter(|(_, p)| !p.forfeited)
            .map(|(i, _)| i)
            .collect();
        if active.is_empty() {
            return 0;
        }
        let mut rng = rand::rng();
        active[rng.random_range(0..active.len())]
    }

    fn shuffle_players(&mut self) {
        if self.players.len() < 2 {
            return;
        }
        let mut rng = rand::rng();
        self.players.shuffle(&mut rng);
    }

    /// Pick who opens the game (and every lap afterward). Only called from `start`.
    fn pick_game_opener(&mut self) {
        self.turn_index = self.random_active_index();
        self.turn_starter_index = self.turn_index;
    }

    fn active_count(&self) -> usize {
        self.players.iter().filter(|p| !p.forfeited).count()
    }

    pub fn acting_player_id(&self) -> Option<Uuid> {
        match self.phase {
            GamePhase::Playing => self.current_player().filter(|p| !p.forfeited).map(|p| p.id),
            GamePhase::StealWindow => self
                .players
                .get(self.next_player_index())
                .filter(|p| !p.forfeited)
                .map(|p| p.id),
            GamePhase::Lobby | GamePhase::Finished => None,
        }
    }

    fn set_action_deadline(&mut self) {
        self.action_deadline_ms = self
            .idle_timeout_secs
            .map(|secs| now_ms().saturating_add(secs.saturating_mul(1000)));
    }

    fn clear_action_deadline(&mut self) {
        self.action_deadline_ms = None;
    }

    fn turn_hint(&self, on_board: bool) -> String {
        if on_board {
            "roll when ready".into()
        } else {
            format!(
                "need {} in one turn to get on the board",
                format_points(self.board_threshold)
            )
        }
    }

    pub fn reclaim_seat(
        &mut self,
        seat_key: Uuid,
        new_id: Uuid,
        name: String,
    ) -> Result<Uuid, String> {
        let idx = self
            .seat_index(seat_key)
            .ok_or_else(|| "No seat to reclaim".to_string())?;
        let old_id = self.players[idx].id;
        self.players[idx].id = new_id;
        self.players[idx].connected = true;
        self.players[idx].name = name;
        self.retarget_player_id(old_id, new_id);
        self.status_message = format!("{} reconnected", self.players[idx].name);
        Ok(old_id)
    }

    fn retarget_player_id(&mut self, old_id: Uuid, new_id: Uuid) {
        if self.host_id == old_id {
            self.host_id = new_id;
            self.host_grace_until_ms = None;
        }
        if self.winner_id == Some(old_id) {
            self.winner_id = Some(new_id);
        }
        if let Some(pending) = &mut self.pending_bank
            && pending.player_id == old_id
        {
            pending.player_id = new_id;
        }
    }

    /// Keep an eligible host, otherwise promote the first connected human in
    /// seat order. For transient disconnects, call only after reconnect grace.
    pub fn ensure_human_host(&mut self) -> bool {
        let Some(next) = self
            .players
            .iter()
            .filter(|p| p.connected && !p.forfeited && !p.is_bot)
            .min_by_key(|p| p.id != self.host_id)
        else {
            return false;
        };
        if next.id == self.host_id {
            return false;
        }
        self.host_id = next.id;
        self.host_grace_until_ms = None;
        true
    }

    fn replace_departed_host(&mut self, departed: Uuid) {
        // Only explicit departures bypass grace. If nobody can take control
        // yet, keep a remaining seat as a placeholder until a human joins.
        if self.host_id == departed
            && !self.ensure_human_host()
            && let Some(next) = self
                .players
                .iter()
                .find(|p| p.id != departed && !p.forfeited)
        {
            self.host_id = next.id;
            self.host_grace_until_ms = None;
        }
    }

    /// Drop this seat from a lobby, or unbind the live connection from a started game.
    /// Returns the connection id that was sitting in the seat.
    pub fn vacate_seat(&mut self, seat_key: Uuid) -> Option<(Uuid, bool)> {
        let idx = self.seat_index(seat_key)?;
        if self.phase == GamePhase::Lobby {
            let removed = self.players.remove(idx);
            self.replace_departed_host(removed.id);
            if !self.players.is_empty() {
                self.status_message =
                    format!("{} left — {} player(s).", removed.name, self.players.len());
            }
            return Some((removed.id, self.players.is_empty()));
        }

        let pid = self.players[idx].id;
        if matches!(self.phase, GamePhase::Playing | GamePhase::StealWindow)
            && !self.players[idx].forfeited
        {
            let _ = self.forfeit(pid, ForfeitCause::Manual);
        }
        self.detach_connection(seat_key).map(|id| (id, false))
    }

    /// Keep the scoreboard row, but stop sending this connection room updates.
    pub fn detach_connection(&mut self, seat_key: Uuid) -> Option<Uuid> {
        let idx = self.seat_index(seat_key)?;
        let old_id = self.players[idx].id;
        let ghost = Uuid::new_v4();
        self.players[idx].id = ghost;
        self.players[idx].connected = false;
        self.retarget_player_id(old_id, ghost);
        self.replace_departed_host(ghost);
        Some(old_id)
    }

    pub fn view_for(&self, you: Uuid) -> GameView {
        self.view_since(you, None)
    }

    pub(crate) fn view_since(&self, you: Uuid, log_after: Option<u64>) -> GameView {
        let start = log_after.map_or(0, |seq| self.event_log.partition_point(|e| e.seq <= seq));
        let you_forfeited = self
            .player_index(you)
            .is_some_and(|i| self.players[i].forfeited);
        let steal_available = matches!(self.phase, GamePhase::StealWindow)
            && self.next_can_steal()
            && self
                .players
                .get(self.next_player_index())
                .is_some_and(|p| p.id == you);

        let you_can_act = !you_forfeited
            && match self.phase {
                GamePhase::Lobby => you == self.host_id && self.players.len() >= 2,
                GamePhase::Playing => {
                    self.current_player().is_some_and(|p| p.id == you) && self.winner_id.is_none()
                }
                GamePhase::StealWindow => steal_available,
                GamePhase::Finished => you == self.host_id,
            };

        GameView {
            code: self.code.clone(),
            version: self.version,
            log_after,
            invite_path: invite_path(&self.code),
            log_path: game_log_path(&self.code, self.log_token),
            phase: self.phase,
            mode: self.mode,
            board_threshold: self.board_threshold,
            win_score: self.win_score,
            dice_count: self.dice_count(),
            idle_timeout_secs: self.idle_timeout_secs,
            shuffle_player_order: self.shuffle_player_order,
            players: self
                .players
                .iter()
                .map(|p| PlayerView {
                    id: p.id,
                    name: p.name.clone(),
                    score: p.score,
                    on_board: p.on_board,
                    connected: p.connected,
                    forfeited: p.forfeited,
                    is_bot: p.is_bot,
                    bot_difficulty: p.bot_difficulty,
                })
                .collect(),
            current_player_id: self.current_player().map(|p| p.id),
            you_are: you,
            host_id: self.host_id,
            dice: self.dice.clone(),
            selected: self.selected.clone(),
            turn_points: self.turn_points,
            awaiting_keep: self.awaiting_keep,
            bust: self.bust_showing,
            mulligan: self.mulligan_discarded.is_some(),
            mulligan_dice: self.mulligan_discarded.clone().unwrap_or_default(),
            pending_bank: self.pending_bank.as_ref().map(|p| PendingBankView {
                player_id: p.player_id,
                points: p.points,
                leftover: p.leftover,
            }),
            steal_available,
            you_can_act,
            message: self.status_message.clone(),
            winner_id: self.winner_id,
            action_deadline_ms: self.action_deadline_ms,
            event_log: self.event_log[start..].to_vec(),
        }
    }

    pub fn add_bot(&mut self) -> Result<(), String> {
        if self.phase != GamePhase::Lobby {
            return Err("Bots can only be added in the lobby".into());
        }
        if self.players.len() >= crate::protocol::MAX_PLAYERS {
            return Err("Game is full".into());
        }
        let n = self.players.iter().filter(|p| p.is_bot).count() + 1;
        self.players.push(Player {
            id: Uuid::new_v4(),
            seat_key: Uuid::new_v4(),
            name: format!("Bot {n}"),
            score: 0,
            on_board: false,
            connected: true,
            forfeited: false,
            is_bot: true,
            bot_difficulty: BotDifficulty::Normal,
        });
        self.status_message = format!("Bot {n} joined — {} player(s).", self.players.len());
        Ok(())
    }

    pub fn set_bot_difficulty(
        &mut self,
        host_id: Uuid,
        bot_id: Uuid,
        difficulty: BotDifficulty,
    ) -> Result<(), String> {
        if self.phase != GamePhase::Lobby {
            return Err("Bot difficulty can only be changed in the lobby".into());
        }
        if host_id != self.host_id {
            return Err("Only the host can change bot difficulty".into());
        }
        let idx = self
            .player_index(bot_id)
            .ok_or_else(|| "Player not found".to_string())?;
        if !self.players[idx].is_bot {
            return Err("Only bots have difficulty".into());
        }
        let name = self.players[idx].name.clone();
        self.players[idx].bot_difficulty = difficulty;
        self.status_message = format!("{name} set to {}.", difficulty.label());
        Ok(())
    }

    pub fn remove_bot(&mut self, host_id: Uuid, bot_id: Uuid) -> Result<(), String> {
        if self.phase != GamePhase::Lobby {
            return Err("Bots can only be removed in the lobby".into());
        }
        if host_id != self.host_id {
            return Err("Only the host can remove bots".into());
        }
        let idx = self
            .player_index(bot_id)
            .ok_or_else(|| "Player not found".to_string())?;
        if !self.players[idx].is_bot {
            return Err("Only bots can be removed this way".into());
        }
        let name = self.players[idx].name.clone();
        self.players.remove(idx);
        self.status_message = format!("{name} removed — {} player(s).", self.players.len());
        Ok(())
    }

    pub fn acting_player(&self) -> Option<&Player> {
        self.acting_player_id()
            .and_then(|id| self.player_index(id).map(|i| &self.players[i]))
    }

    pub fn schedule_bot_turn(&mut self, delay_ms: u64) {
        self.bot_action_at_ms = None;
        let Some(actor) = self.acting_player() else {
            return;
        };
        if !actor.is_bot || actor.forfeited {
            return;
        }
        if matches!(self.phase, GamePhase::Lobby | GamePhase::Finished) {
            return;
        }
        self.bot_action_at_ms = Some(now_ms().saturating_add(delay_ms));
    }

    pub fn clear_bot_schedule(&mut self) {
        self.bot_action_at_ms = None;
    }

    pub fn recover_stuck_bot(&mut self, player_id: Uuid) {
        if self.acting_player_id() != Some(player_id) {
            return;
        }
        match self.phase {
            GamePhase::StealWindow => {
                let _ = self.decline_steal(player_id);
            }
            GamePhase::Playing => {
                self.pending_bank = None;
                self.begin_next_turn(false);
                self.status_message =
                    "A bot hit an error — turn skipped so the table can continue.".into();
            }
            _ => {}
        }
        self.clear_bot_schedule();
    }

    pub fn update_settings(
        &mut self,
        mode: GameMode,
        idle_timeout_secs: Option<u64>,
        board_threshold: u32,
        win_score: Option<u32>,
        shuffle_player_order: Option<bool>,
    ) -> Result<(), String> {
        if self.phase != GamePhase::Lobby {
            return Err("Settings can only be changed in the lobby".into());
        }
        if let Some(secs) = idle_timeout_secs
            && !crate::protocol::IDLE_TIMEOUT_OPTIONS_SECS.contains(&secs)
        {
            return Err("Invalid idle forfeit time".into());
        }
        let board_threshold = if mode != self.mode {
            mode.default_board_threshold()
        } else {
            board_threshold
        };
        let win_score = win_score.unwrap_or(self.win_score);
        validate_win_score(win_score, board_threshold)?;
        self.mode = mode;
        self.board_threshold = board_threshold;
        self.win_score = win_score;
        self.idle_timeout_secs = idle_timeout_secs;
        if let Some(shuffle) = shuffle_player_order {
            self.shuffle_player_order = shuffle;
        }
        let idle = match idle_timeout_secs {
            Some(secs) => format!("idle forfeit after {}", format_duration_secs(secs)),
            None => "idle forfeit off".into(),
        };
        let board = if board_threshold == 0 {
            "no minimum to get on the board".into()
        } else {
            format!(
                "need {} to get on the board",
                format_points(board_threshold)
            )
        };
        self.status_message = format!(
            "{} — {board} · first to {} · {idle}. Waiting for players…",
            mode.label(),
            format_points(win_score)
        );
        Ok(())
    }

    pub fn start(&mut self) -> Result<(), String> {
        if self.phase != GamePhase::Lobby {
            return Err("Game already started".into());
        }
        if self.players.len() < 2 {
            return Err("Need at least 2 players".into());
        }
        // Older persisted lobbies may predate exact-score target validation.
        validate_win_score(self.win_score, self.board_threshold)?;
        self.event_log.clear();
        self.log_seq = 0;
        self.phase = GamePhase::Playing;
        if self.shuffle_player_order {
            self.shuffle_players();
        }
        self.pick_game_opener();
        self.reset_turn_state();
        self.set_action_deadline();
        let name = self
            .current_player()
            .map(|p| p.name.clone())
            .unwrap_or_default();
        if let Some(p) = self.current_player() {
            self.record_log(GameLogKind::GameStarted, p.id, &[], &[], None, None, "");
        }
        self.status_message = format!("{name}'s turn — {}", self.turn_hint(false));
        Ok(())
    }

    fn reset_turn_state(&mut self) {
        self.dice.clear();
        self.selected.clear();
        self.turn_points = 0;
        self.awaiting_keep = false;
        self.steal_leftover = 0;
        self.bust_showing = false;
        self.mulligan_used = false;
        self.mulligan_discarded = None;
    }

    fn begin_next_turn(&mut self, keep_dice: bool) {
        self.pending_bank = None;
        self.phase = GamePhase::Playing;
        let next_in_order = self.next_player_index();
        if next_in_order == self.turn_starter_index && self.active_count() > 1 {
            self.turn_index = self.turn_starter_index;
            if let Some(p) = self.current_player() {
                self.record_log(GameLogKind::NewRound, p.id, &[], &[], None, None, "");
            }
        } else {
            self.turn_index = next_in_order;
        }
        self.mulligan_used = false;
        self.mulligan_discarded = None;
        if keep_dice {
            self.selected.clear();
            self.turn_points = 0;
            self.awaiting_keep = false;
            self.steal_leftover = 0;
            self.bust_showing = true;
        } else {
            self.reset_turn_state();
        }
        if let Some(p) = self.current_player()
            && !keep_dice
        {
            self.status_message = format!("{}'s turn — {}", p.name, self.turn_hint(p.on_board));
        }
        self.set_action_deadline();
    }

    /// Opening roll of the turn for an off-board player who has not used their mulligan.
    ///
    /// Hot-dice re-rolls clear `dice` and roll a full set again, but they leave
    /// `turn_points > 0`, so they are not eligible — only the turn's first roll is.
    fn can_mulligan(&self) -> bool {
        let Some(cur) = self.current_player() else {
            return false;
        };
        !cur.on_board
            && !self.mulligan_used
            && self.turn_points == 0
            && self.dice.len() == self.dice_count()
    }

    fn apply_mulligan(&mut self, player_id: Uuid) -> Result<(), String> {
        let discarded = self.dice.clone();
        self.mulligan_used = true;
        let full = self.dice_count();
        self.dice = roll_n(full);
        let rerolled = self.dice.clone();
        self.log_server_dice_roll(player_id, roll_log::RollKind::Mulligan, &rerolled, true);
        self.record_log(
            GameLogKind::Mulligan,
            player_id,
            &rerolled,
            &discarded,
            None,
            None,
            "",
        );
        self.selected.clear();
        self.awaiting_keep = true;
        self.bust_showing = false;
        self.resolve_rolled_dice(player_id, None)?;
        if self.bust_showing {
            self.status_message = if has_any_score(self.mode, &self.dice) {
                format!("Mulligan! {}", self.status_message)
            } else {
                format!("Mulligan! Still nothing — {}", self.status_message)
            };
        } else if self.winner_id.is_some() {
            self.mulligan_discarded = Some(discarded);
            if !self.status_message.starts_with("Mulligan!") {
                self.status_message = format!("Mulligan! {}", self.status_message);
            }
        } else {
            self.mulligan_discarded = Some(discarded);
            self.status_message =
                "Mulligan! Re-rolled a blank opening hand. Select scoring dice, then roll again or bank"
                    .into();
        }
        Ok(())
    }

    fn next_can_steal(&self) -> bool {
        let Some(pending) = &self.pending_bank else {
            return false;
        };
        self.next_can_steal_points(pending.points, pending.leftover)
    }

    fn next_can_steal_points(&self, points: u32, leftover: usize) -> bool {
        if leftover == 0 || points == 0 {
            return false;
        }
        // Steal is always offered when the next player is on the board — even if
        // taking it would go over the win score. That sacrificial steal still rolls:
        // a scoring die burns the bank; a bust returns the points to the banker.
        self.players
            .get(self.next_player_index())
            .is_some_and(|p| !p.forfeited && p.on_board)
    }

    fn dice_to_roll(&self) -> usize {
        if self.bust_showing || self.dice.is_empty() {
            self.dice_count()
        } else {
            self.dice.len().saturating_sub(self.selected.len())
        }
    }

    pub fn select(&mut self, player_id: Uuid, indices: Vec<usize>) -> Result<(), String> {
        if self.phase != GamePhase::Playing {
            return Err("Cannot select dice now".into());
        }
        if self.current_player().ok_or("No current player")?.id != player_id {
            return Err("Not your turn".into());
        }
        if !self.awaiting_keep || self.dice.is_empty() || self.bust_showing {
            return Err("Nothing to select".into());
        }
        let mut unique = indices;
        unique.sort_unstable();
        unique.dedup();
        if unique.iter().any(|&i| i >= self.dice.len()) {
            return Err("Invalid die".into());
        }
        let mode = self.mode;
        unique.retain(|&i| can_keep_die(mode, &self.dice, i));
        self.selected = unique;
        self.mulligan_discarded = None;
        Ok(())
    }

    pub fn roll(&mut self, player_id: Uuid, indices: Vec<usize>) -> Result<(), String> {
        if self.phase != GamePhase::Playing {
            return Err("Not your moment to roll".into());
        }
        if self.current_player().ok_or("No current player")?.id != player_id {
            return Err("Not your turn".into());
        }
        if self.awaiting_keep {
            self.keep(player_id, indices)?;
            if self.phase != GamePhase::Playing || self.winner_id.is_some() {
                return Ok(());
            }
        }

        let count = self.dice_to_roll();
        if count == 0 {
            return Err("No dice left to roll".into());
        }

        self.mulligan_discarded = None;
        self.dice = roll_n(count);
        let rolled = self.dice.clone();
        let full_hand = count == self.dice_count();
        self.log_server_dice_roll(player_id, roll_log::RollKind::Roll, &rolled, full_hand);
        self.record_log(GameLogKind::Roll, player_id, &rolled, &[], None, None, "");
        self.selected.clear();
        self.awaiting_keep = true;
        self.steal_leftover = 0;
        self.bust_showing = false;
        self.resolve_rolled_dice(player_id, None)
    }

    /// Handle bust / auto-win / continue after `self.dice` was just rolled.
    /// `steal_from` credits a busted steal back to the banker.
    fn resolve_rolled_dice(
        &mut self,
        player_id: Uuid,
        steal_from: Option<(Uuid, u32)>,
    ) -> Result<(), String> {
        let name = self
            .current_player()
            .map(|p| p.name.clone())
            .unwrap_or_default();

        let bust = |room: &mut Room, overshoot: bool| {
            if let Some((banker_id, points)) = steal_from {
                // Sacrificial steal: bank alone already overshoots. A scoring roll
                // (overshoot bust) burns the points; a no-score bust returns them.
                let already_over = room
                    .current_player()
                    .is_some_and(|p| p.score.saturating_add(room.turn_points) > room.win_score);
                if overshoot && already_over {
                    room.status_message = format!(
                        "{name} stole and busted — {} would go over {}. Those points are gone.",
                        format_points(points),
                        format_points(room.win_score)
                    );
                } else {
                    if let Some(idx) = room.player_index(banker_id) {
                        room.players[idx].score += points;
                    }
                    room.status_message = if overshoot {
                        format!(
                            "{name} busted the steal — nothing scores without going over {}.",
                            format_points(room.win_score)
                        )
                    } else {
                        format!("{name} busted the steal.")
                    };
                }
            } else {
                room.status_message = if overshoot {
                    format!(
                        "{name} busted — nothing scores without going over {}.",
                        format_points(room.win_score)
                    )
                } else {
                    format!("{name} busted.")
                };
            }
            let dice = room.dice.clone();
            let bust_id = room.current_player().map(|p| p.id).unwrap_or(player_id);
            let note = if overshoot {
                if steal_from.is_some() {
                    "steal"
                } else {
                    "over"
                }
            } else if steal_from.is_some() {
                "steal"
            } else {
                ""
            };
            room.record_log(GameLogKind::Bust, bust_id, &dice, &[], None, None, note);
            room.turn_points = 0;
            room.begin_next_turn(true);
        };

        if !has_any_score(self.mode, &self.dice) {
            if steal_from.is_none() && self.can_mulligan() {
                return self.apply_mulligan(player_id);
            }
            bust(self, false);
            return Ok(());
        }

        if !self.has_playable_keep_now() {
            bust(self, true);
            return Ok(());
        }

        if let Some(outcome) = score_dice(self.mode, &self.dice)
            && outcome.auto_win
        {
            self.winner_id = Some(player_id);
            self.phase = GamePhase::Finished;
            self.clear_action_deadline();
            let kind = of_a_kind_win_label(self.mode);
            self.status_message = if steal_from.is_some() {
                format!("{name} stole and rolled {kind} — automatic win!")
            } else {
                format!("{name} rolled {kind} and wins automatically!")
            };
            let winning_dice = self.dice.clone();
            self.record_log(
                GameLogKind::Win,
                player_id,
                &winning_dice,
                &[],
                None,
                None,
                kind,
            );
            return Ok(());
        }

        self.status_message = if steal_from.is_some() {
            format!(
                "{name} steals with {} pending! Select scoring dice.",
                format_points(self.turn_points)
            )
        } else {
            "Select scoring dice, then roll again or bank".into()
        };
        self.set_action_deadline();
        Ok(())
    }

    fn has_playable_keep_now(&self) -> bool {
        let Some(cur) = self.current_player() else {
            return false;
        };
        has_playable_keep(
            self.mode,
            &self.dice,
            cur.score,
            self.turn_points,
            cur.on_board,
            self.win_score,
        )
    }

    fn check_keep_legal(&self, points: u32, auto_win: bool) -> Result<(), String> {
        if auto_win || points == 0 {
            return Ok(());
        }
        let cur = self.current_player().ok_or("No current player")?;
        let pending = self.turn_points.saturating_add(points);
        let new_score = cur.score.saturating_add(pending);
        if new_score > self.win_score {
            return Err(format!(
                "Must hit exactly {}. That keep would make {}.",
                format_points(self.win_score),
                format_points(new_score)
            ));
        }
        Ok(())
    }

    pub fn keep(&mut self, player_id: Uuid, indices: Vec<usize>) -> Result<(), String> {
        if self.phase != GamePhase::Playing {
            return Err("Cannot keep dice now".into());
        }
        let cur = self.current_player().ok_or("No current player")?;
        if cur.id != player_id {
            return Err("Not your turn".into());
        }
        if !self.awaiting_keep || self.dice.is_empty() {
            return Err("Roll first".into());
        }

        let outcome = score_held(self.mode, &self.dice, &indices)
            .ok_or_else(|| "Select a scoring combination first".to_string())?;

        self.check_keep_legal(outcome.points, outcome.auto_win)?;

        if outcome.auto_win {
            self.winner_id = Some(player_id);
            self.phase = GamePhase::Finished;
            self.clear_action_deadline();
            let name = self
                .current_player()
                .map(|p| p.name.clone())
                .unwrap_or_default();
            let kind = of_a_kind_win_label(self.mode);
            self.status_message = format!("{name} rolled {kind} and wins automatically!");
            let winning_dice = self.dice.clone();
            self.record_log(
                GameLogKind::Win,
                player_id,
                &winning_dice,
                &[],
                None,
                None,
                kind,
            );
            return Ok(());
        }

        self.turn_points += outcome.points;
        self.selected = outcome.used;
        self.awaiting_keep = false;
        self.mulligan_discarded = None;
        self.steal_leftover = self.dice.len().saturating_sub(self.selected.len());

        if self.selected.len() == self.dice.len() {
            self.steal_leftover = 0;
            self.dice.clear();
            self.selected.clear();
            let n = self.dice_count();
            self.status_message = format!(
                "Hot dice! Turn total {} — roll all {n} again or bank",
                format_points(self.turn_points)
            );
            self.record_log(
                GameLogKind::HotDice,
                player_id,
                &[],
                &[],
                Some(outcome.points),
                Some(self.turn_points),
                "",
            );
        } else {
            self.status_message = format!(
                "Kept for {} — turn total {}. Roll remaining or bank.",
                format_points(outcome.points),
                format_points(self.turn_points)
            );
            self.record_log(
                GameLogKind::Keep,
                player_id,
                &[],
                &[],
                Some(outcome.points),
                Some(self.turn_points),
                "",
            );
        }
        self.set_action_deadline();
        Ok(())
    }

    pub fn bank_total_legal(&self, points: u32) -> bool {
        self.check_bank_legal(points).is_ok()
    }

    fn check_bank_legal(&self, points: u32) -> Result<(), String> {
        if points == 0 {
            return Err("Nothing to bank".into());
        }
        let cur = self.current_player().ok_or("No current player")?;
        if !cur.on_board && points < self.board_threshold {
            return Err(format!(
                "Need at least {} in one turn to get on the board",
                format_points(self.board_threshold)
            ));
        }
        let new_score = cur.score.saturating_add(points);
        if new_score > self.win_score {
            return Err(format!(
                "Must hit exactly {}. Banking would make {}.",
                format_points(self.win_score),
                format_points(new_score)
            ));
        }
        Ok(())
    }

    pub fn bank(&mut self, player_id: Uuid, indices: Vec<usize>) -> Result<(), String> {
        if self.phase != GamePhase::Playing {
            return Err("Cannot bank now".into());
        }
        if self.current_player().ok_or("No current player")?.id != player_id {
            return Err("Not your turn".into());
        }
        if self.awaiting_keep {
            let outcome = score_held(self.mode, &self.dice, &indices)
                .ok_or_else(|| "Select a scoring combination first".to_string())?;
            if outcome.auto_win {
                return self.keep(player_id, indices);
            }
            self.check_bank_legal(self.turn_points.saturating_add(outcome.points))?;
            self.keep(player_id, indices)?;
            if self.phase != GamePhase::Playing || self.winner_id.is_some() {
                return Ok(());
            }
        } else {
            self.check_bank_legal(self.turn_points)?;
        }

        let cur = self.current_player().ok_or("No current player")?;
        let on_board = cur.on_board;
        let score = cur.score;
        let name = cur.name.clone();
        let points = self.turn_points;
        let leftover = self.steal_leftover;

        let new_score = score + points;
        let win_score = self.win_score;
        if new_score == win_score {
            let player = self.current_player_mut().unwrap();
            player.score = win_score;
            player.on_board = true;
            self.winner_id = Some(player_id);
            self.phase = GamePhase::Finished;
            self.clear_action_deadline();
            self.status_message = format!(
                "{} hits exactly {} and wins!",
                name,
                format_points(win_score)
            );
            self.record_log(
                GameLogKind::Win,
                player_id,
                &[],
                &[],
                Some(points),
                Some(win_score),
                "exact",
            );
            return Ok(());
        }

        if !on_board {
            let player = self.current_player_mut().unwrap();
            player.score = new_score;
            player.on_board = true;
            self.status_message = format!(
                "{} is on the board with {}!",
                name,
                format_points(new_score)
            );
            self.record_log(
                GameLogKind::OnBoard,
                player_id,
                &[],
                &[],
                Some(points),
                Some(new_score),
                "",
            );
            self.begin_next_turn(false);
            return Ok(());
        }

        if self.next_can_steal_points(points, leftover) {
            let next_idx = self.next_player_index();
            let next_name = self.players[next_idx].name.clone();
            self.pending_bank = Some(PendingBank {
                player_id,
                points,
                leftover,
            });
            self.phase = GamePhase::StealWindow;
            self.status_message = format!(
                "{} banks {} with {leftover} dice left. {next_name} may steal!",
                name,
                format_points(points)
            );
            self.record_log(
                GameLogKind::StealOffer,
                player_id,
                &[],
                &[],
                Some(points),
                None,
                &next_name,
            );
            self.set_action_deadline();
            Ok(())
        } else {
            self.current_player_mut().unwrap().score = new_score;
            self.status_message = format!(
                "{} banks {}. Score: {}",
                name,
                format_points(points),
                format_points(new_score)
            );
            self.record_log(
                GameLogKind::Bank,
                player_id,
                &[],
                &[],
                Some(points),
                Some(new_score),
                "",
            );
            self.begin_next_turn(false);
            Ok(())
        }
    }

    pub fn decline_steal(&mut self, player_id: Uuid) -> Result<(), String> {
        if self.phase != GamePhase::StealWindow {
            return Err("No steal to decline".into());
        }
        let next = self.next_player_index();
        let next_player = self.players.get(next).ok_or("No next player")?;
        if next_player.id != player_id {
            return Err("Only the next player can decline".into());
        }

        self.record_log(
            GameLogKind::StealDecline,
            player_id,
            &[],
            &[],
            None,
            None,
            "",
        );
        self.apply_pending_bank();
        self.begin_next_turn(false);
        Ok(())
    }

    pub fn steal(&mut self, player_id: Uuid) -> Result<(), String> {
        if self.phase != GamePhase::StealWindow {
            return Err("No steal available".into());
        }
        let pending = self.pending_bank.clone().ok_or("No pending bank")?;
        let next = self.next_player_index();
        let next_player = self.players.get(next).ok_or("No next player")?;
        if next_player.id != player_id {
            return Err("Only the next player can steal".into());
        }
        if !next_player.on_board {
            return Err("You must be on the board to steal".into());
        }
        if pending.leftover == 0 {
            return Err("No leftover dice".into());
        }

        self.turn_index = next;
        self.turn_points = pending.points;
        self.pending_bank = None;
        self.phase = GamePhase::Playing;
        self.steal_leftover = 0;
        self.selected.clear();

        self.record_log(
            GameLogKind::Steal,
            player_id,
            &[],
            &[],
            Some(pending.points),
            Some(self.turn_points),
            "",
        );
        // Always roll leftover dice — including sacrificial overshoot steals.
        // resolve_rolled_dice burns the bank only when the roll scores; a bust
        // returns the pending points to the banker.
        self.dice = roll_n(pending.leftover);
        let rolled = self.dice.clone();
        let full_hand = pending.leftover == self.dice_count();
        self.log_server_dice_roll(player_id, roll_log::RollKind::Steal, &rolled, full_hand);
        self.record_log(
            GameLogKind::Roll,
            player_id,
            &rolled,
            &[],
            None,
            None,
            "steal",
        );
        self.awaiting_keep = true;
        self.bust_showing = false;
        self.resolve_rolled_dice(player_id, Some((pending.player_id, pending.points)))
    }

    fn apply_pending_bank(&mut self) {
        if let Some(pending) = self.pending_bank.take()
            && let Some(idx) = self.player_index(pending.player_id)
        {
            self.players[idx].score += pending.points;
        }
    }

    fn leader_id(&self) -> Option<Uuid> {
        let mut best: Option<u32> = None;
        let mut leaders = Vec::new();
        for p in self.players.iter().filter(|p| p.on_board && !p.forfeited) {
            match best {
                None => {
                    best = Some(p.score);
                    leaders = vec![p.id];
                }
                Some(score) if p.score > score => {
                    best = Some(p.score);
                    leaders = vec![p.id];
                }
                Some(score) if p.score == score => leaders.push(p.id),
                _ => {}
            }
        }
        if leaders.len() == 1 {
            Some(leaders[0])
        } else {
            None
        }
    }

    pub fn end_game(&mut self, player_id: Uuid) -> Result<(), String> {
        if player_id != self.host_id {
            return Err("Only the host can end the game".into());
        }
        if !matches!(self.phase, GamePhase::Playing | GamePhase::StealWindow) {
            return Err("Game is not in progress".into());
        }
        self.apply_pending_bank();
        self.phase = GamePhase::Finished;
        self.clear_action_deadline();
        self.winner_id = self.leader_id();
        self.status_message = match self.winner_id.and_then(|id| {
            self.players
                .iter()
                .find(|p| p.id == id)
                .map(|p| (p.name.clone(), p.score))
        }) {
            Some((name, score)) => format!(
                "Host ended the game. {name} wins with {}.",
                format_points(score)
            ),
            None => "Host ended the game. No winner.".into(),
        };
        let note = self
            .winner_id
            .and_then(|id| {
                self.players
                    .iter()
                    .find(|p| p.id == id)
                    .map(|p| p.name.clone())
            })
            .unwrap_or_default();
        self.record_log(GameLogKind::EndGame, player_id, &[], &[], None, None, &note);
        Ok(())
    }

    pub fn rematch(&mut self, player_id: Uuid) -> Result<(), String> {
        if player_id != self.host_id {
            return Err("Only the host can start a rematch".into());
        }
        for p in &mut self.players {
            p.score = 0;
            p.on_board = false;
            p.forfeited = false;
        }
        self.winner_id = None;
        self.pending_bank = None;
        self.event_log.clear();
        self.log_seq = 0;
        self.phase = GamePhase::Lobby;
        self.turn_starter_index = 0;
        self.turn_index = 0;
        self.reset_turn_state();
        self.clear_action_deadline();
        self.status_message = "Rematch lobby — host can start when ready".into();
        Ok(())
    }

    pub fn forfeit(&mut self, player_id: Uuid, cause: ForfeitCause) -> Result<(), String> {
        if !matches!(self.phase, GamePhase::Playing | GamePhase::StealWindow) {
            return Err("Game is not in progress".into());
        }
        let idx = self
            .player_index(player_id)
            .ok_or_else(|| "Not in this game".to_string())?;
        if self.players[idx].forfeited {
            return Err("Already forfeited".into());
        }

        let was_actor = self.acting_player_id() == Some(player_id);
        let was_current = self.current_player().is_some_and(|p| p.id == player_id);
        let in_steal = self.phase == GamePhase::StealWindow;
        let name = self.players[idx].name.clone();
        self.players[idx].forfeited = true;
        self.replace_departed_host(player_id);

        let note = match cause {
            ForfeitCause::Manual => "manual",
            ForfeitCause::Timeout => "timeout",
        };
        self.record_log(GameLogKind::Forfeit, player_id, &[], &[], None, None, note);

        let reason = match cause {
            ForfeitCause::Manual => format!("{name} forfeited."),
            ForfeitCause::Timeout => {
                let wait = self
                    .idle_timeout_secs
                    .map(format_duration_secs)
                    .unwrap_or_else(|| "the time limit".into());
                format!("{name} forfeited — no play within {wait}.")
            }
        };

        if self.active_count() <= 1 {
            self.apply_pending_bank();
            self.phase = GamePhase::Finished;
            self.clear_action_deadline();
            self.winner_id = self.players.iter().find(|p| !p.forfeited).map(|p| p.id);
            self.status_message = match self.winner_id.and_then(|id| {
                self.players
                    .iter()
                    .find(|p| p.id == id)
                    .map(|p| (p.name.clone(), p.score))
            }) {
                Some((winner, score)) => {
                    format!("{reason} {winner} wins with {}.", format_points(score))
                }
                None => format!("{reason} No winner."),
            };
            return Ok(());
        }

        if in_steal && was_actor {
            self.apply_pending_bank();
            self.begin_next_turn(false);
            self.status_message = format!("{reason} {}", self.status_message);
            return Ok(());
        }

        if was_current {
            self.pending_bank = None;
            self.begin_next_turn(false);
            self.status_message = format!("{reason} {}", self.status_message);
            return Ok(());
        }

        self.status_message = reason;
        Ok(())
    }

    pub fn check_timeout(&mut self, now: u64) -> bool {
        if !matches!(self.phase, GamePhase::Playing | GamePhase::StealWindow) {
            return false;
        }
        let Some(deadline) = self.action_deadline_ms else {
            return false;
        };
        if now < deadline {
            return false;
        }
        let Some(actor) = self.acting_player_id() else {
            return false;
        };
        if self
            .player_index(actor)
            .is_some_and(|i| self.players[i].is_bot)
        {
            return false;
        }
        self.forfeit(actor, ForfeitCause::Timeout).is_ok()
    }
}

#[cfg(test)]
mod tests;
