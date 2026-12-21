use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Default first-to score. Hosts can raise/lower it in the lobby.
pub const DEFAULT_WIN_SCORE: u32 = 10_000;
pub const BONES_BOARD_THRESHOLD: u32 = 1_000;
pub const FARKLE_BOARD_THRESHOLD: u32 = 500;
pub const BONES_DICE_COUNT: usize = 5;
pub const FARKLE_DICE_COUNT: usize = 6;
/// Allowed idle forfeit durations (seconds). `None` disables the timer.
pub const IDLE_TIMEOUT_OPTIONS_SECS: &[u64] = &[30, 60, 120, 300, 600, 900, 1_200, 1_800];
pub const MAX_PLAYERS: usize = 8;
pub const DEFAULT_BOT_DELAY_MS: u64 = 900;
/// Extra pause before the next bot acts after a bust (bust dice still on the table).
pub const DEFAULT_BOT_BUST_DELAY_MS: u64 = 2_000;
/// Keepalive interval. Stays well under typical proxy idle timeouts (~100s).
pub const WS_PING_INTERVAL_MS: u64 = 20_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GameMode {
    #[default]
    Bones,
    Farkle,
}

impl GameMode {
    pub fn dice_count(self) -> usize {
        match self {
            GameMode::Bones => BONES_DICE_COUNT,
            GameMode::Farkle => FARKLE_DICE_COUNT,
        }
    }

    pub fn default_board_threshold(self) -> u32 {
        match self {
            GameMode::Bones => BONES_BOARD_THRESHOLD,
            GameMode::Farkle => FARKLE_BOARD_THRESHOLD,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            GameMode::Bones => "Bones",
            GameMode::Farkle => "Farkle",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BotDifficulty {
    Easy,
    #[default]
    Normal,
    Hard,
}

impl BotDifficulty {
    pub fn label(self) -> &'static str {
        match self {
            BotDifficulty::Easy => "Easy",
            BotDifficulty::Normal => "Normal",
            BotDifficulty::Hard => "Hard",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    CreateGame {
        name: String,
        #[serde(default = "Uuid::new_v4")]
        seat_key: Uuid,
    },
    JoinGame {
        code: String,
        name: String,
        #[serde(default = "Uuid::new_v4")]
        seat_key: Uuid,
    },
    UpdateSettings {
        mode: GameMode,
        /// `null` disables idle forfeit. Otherwise one of the allowed durations.
        idle_timeout_secs: Option<u64>,
        /// Omitted by older clients; the server then uses the mode default.
        #[serde(default)]
        board_threshold: Option<u32>,
        /// First-to score. Omitted by older clients; the server keeps the room value.
        #[serde(default)]
        win_score: Option<u32>,
        /// Omitted by older clients; the server keeps the room value.
        #[serde(default)]
        shuffle_player_order: Option<bool>,
    },
    StartGame,
    Roll {
        #[serde(default)]
        indices: Vec<usize>,
    },
    Select {
        indices: Vec<usize>,
    },
    Keep {
        indices: Vec<usize>,
    },
    Bank {
        #[serde(default)]
        indices: Vec<usize>,
    },
    Steal,
    DeclineSteal,
    EndGame,
    Forfeit,
    Rematch,
    LeaveGame,
    /// A version opts this socket into incremental logs. Omit to force a full snapshot.
    Sync {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<u64>,
    },
    AddBot,
    RemoveBot {
        player_id: Uuid,
    },
    SetBotDifficulty {
        player_id: Uuid,
        bot_difficulty: BotDifficulty,
    },
    Pong,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    Welcome {
        player_id: Uuid,
    },
    Error {
        message: String,
    },
    GameCreated {
        code: String,
        player_id: Uuid,
        invite_path: String,
    },
    Joined {
        code: String,
        player_id: Uuid,
        invite_path: String,
    },
    State(Box<GameView>),
    Ping,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameView {
    pub code: String,
    #[serde(default)]
    pub version: u64,
    /// If present, append event_log to the log ending at this sequence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_after: Option<u64>,
    pub invite_path: String,
    pub phase: GamePhase,
    pub mode: GameMode,
    pub board_threshold: u32,
    pub win_score: u32,
    pub dice_count: usize,
    pub idle_timeout_secs: Option<u64>,
    #[serde(default)]
    pub shuffle_player_order: bool,
    pub players: Vec<PlayerView>,
    pub current_player_id: Option<Uuid>,
    pub you_are: Uuid,
    pub host_id: Uuid,
    pub dice: Vec<u8>,
    pub selected: Vec<usize>,
    pub turn_points: u32,
    pub awaiting_keep: bool,
    pub bust: bool,
    /// True when this state follows an off-board opening mulligan re-roll.
    #[serde(default)]
    pub mulligan: bool,
    /// Blank opening faces that were discarded by the mulligan (for a brief UI flash).
    #[serde(default)]
    pub mulligan_dice: Vec<u8>,
    pub pending_bank: Option<PendingBankView>,
    pub steal_available: bool,
    pub you_can_act: bool,
    pub message: String,
    pub winner_id: Option<Uuid>,
    pub action_deadline_ms: Option<u64>,
    #[serde(default)]
    pub event_log: Vec<GameLogEntry>,
    pub log_path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameLogKind {
    GameStarted,
    NewRound,
    Roll,
    Mulligan,
    Keep,
    HotDice,
    OnBoard,
    Bank,
    StealOffer,
    Steal,
    StealDecline,
    Bust,
    Win,
    Forfeit,
    EndGame,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameLogEntry {
    pub seq: u64,
    pub kind: GameLogKind,
    pub player: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dice: Vec<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dice_before: Vec<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub points: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u32>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerView {
    pub id: Uuid,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingBankView {
    pub player_id: Uuid,
    pub points: u32,
    pub leftover: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GamePhase {
    Lobby,
    Playing,
    StealWindow,
    Finished,
}

pub fn invite_path(code: &str) -> String {
    format!("/g/{code}")
}

pub fn log_path(code: &str, token: Uuid) -> String {
    format!("/games/{}/log/{}", code.trim().to_uppercase(), token)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameLogPublic {
    pub code: String,
    pub phase: GamePhase,
    pub mode: GameMode,
    pub board_threshold: u32,
    pub win_score: u32,
    pub players: Vec<GameLogPlayer>,
    pub events: Vec<GameLogEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameLogPlayer {
    pub name: String,
    pub score: u32,
    pub on_board: bool,
    pub forfeited: bool,
    pub is_bot: bool,
}

#[cfg(test)]
mod tests;
