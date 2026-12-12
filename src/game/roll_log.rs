//! Structured `tracing` events for server-side dice rolls (production troubleshooting).

use crate::protocol::GameMode;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RollKind {
    Roll,
    Mulligan,
    Steal,
}

impl RollKind {
    pub fn as_str(self) -> &'static str {
        match self {
            RollKind::Roll => "roll",
            RollKind::Mulligan => "mulligan",
            RollKind::Steal => "steal",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DiceRollSummary {
    pub faces: String,
    pub max_same: u8,
    pub all_same: bool,
    pub n_of_a_kind: bool,
}

/// Comma-separated faces in roll order (e.g. `3,3,3,3,3`).
pub(crate) fn format_roll_faces(dice: &[u8]) -> String {
    let mut out = String::new();
    for (i, &face) in dice.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&face.to_string());
    }
    out
}

pub(crate) fn summarize_roll(dice: &[u8], mode: GameMode) -> DiceRollSummary {
    let faces = format_roll_faces(dice);
    let mut counts = [0u8; 6];
    for &face in dice {
        if (1..=6).contains(&face) {
            counts[(face - 1) as usize] += 1;
        }
    }
    let max_same = counts.iter().copied().max().unwrap_or(0);
    let len = dice.len();
    let all_same = len > 0 && max_same as usize == len;
    let kind_threshold = mode.dice_count();
    let n_of_a_kind = all_same && len == kind_threshold;
    DiceRollSummary {
        faces,
        max_same,
        all_same,
        n_of_a_kind,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DiceRollLogEvent {
    pub code: String,
    pub mode: GameMode,
    pub roll_kind: RollKind,
    pub player_id: Uuid,
    pub seat: Option<usize>,
    pub is_bot: bool,
    pub dice_count: usize,
    pub full_hand: bool,
    pub summary: DiceRollSummary,
}

impl DiceRollLogEvent {
    #[allow(clippy::too_many_arguments)]
    pub fn build(
        code: &str,
        mode: GameMode,
        roll_kind: RollKind,
        player_id: Uuid,
        seat: Option<usize>,
        is_bot: bool,
        dice: &[u8],
        full_hand: bool,
    ) -> Self {
        Self {
            code: code.to_string(),
            mode,
            roll_kind,
            player_id,
            seat,
            is_bot,
            dice_count: dice.len(),
            full_hand,
            summary: summarize_roll(dice, mode),
        }
    }

    pub fn emit(&self) {
        let mode = match self.mode {
            GameMode::Bones => "bones",
            GameMode::Farkle => "farkle",
        };
        let seat = self.seat.map(|s| s as u64);
        tracing::info!(
            room = %self.code,
            mode,
            roll_kind = self.roll_kind.as_str(),
            player = %self.player_id,
            seat,
            is_bot = self.is_bot,
            dice_count = self.dice_count,
            full_hand = self.full_hand,
            faces = %self.summary.faces,
            max_same = self.summary.max_same,
            all_same = self.summary.all_same,
            n_of_a_kind = self.summary.n_of_a_kind,
            "dice roll",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn format_faces_preserves_order() {
        assert_eq!(format_roll_faces(&[3, 1, 3, 6, 2]), "3,1,3,6,2");
    }

    #[test]
    fn summarize_five_of_a_kind_bones() {
        let s = summarize_roll(&[3, 3, 3, 3, 3], GameMode::Bones);
        assert_eq!(s.faces, "3,3,3,3,3");
        assert_eq!(s.max_same, 5);
        assert!(s.all_same);
        assert!(s.n_of_a_kind);
    }

    #[test]
    fn summarize_five_same_not_full_hand_not_n_of_a_kind() {
        let s = summarize_roll(&[3, 3, 3, 3, 3, 1], GameMode::Farkle);
        assert_eq!(s.max_same, 5);
        assert!(!s.all_same);
        assert!(!s.n_of_a_kind);
    }

    #[test]
    fn summarize_six_of_a_kind_farkle() {
        let s = summarize_roll(&[4, 4, 4, 4, 4, 4], GameMode::Farkle);
        assert!(s.n_of_a_kind);
        assert_eq!(s.max_same, 6);
    }

    #[test]
    fn log_event_build_carries_context() {
        let pid = Uuid::new_v4();
        let ev = DiceRollLogEvent::build(
            "VD5F6",
            GameMode::Bones,
            RollKind::Mulligan,
            pid,
            Some(2),
            false,
            &[2, 3, 4, 6, 6],
            true,
        );
        assert_eq!(ev.code, "VD5F6");
        assert_eq!(ev.roll_kind, RollKind::Mulligan);
        assert!(ev.full_hand);
        assert_eq!(ev.seat, Some(2));
        assert_eq!(ev.summary.faces, "2,3,4,6,6");
        assert_eq!(ev.summary.max_same, 2);
    }
}
