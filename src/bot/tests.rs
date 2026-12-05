use super::*;
use crate::game::{Player, Room};
use crate::protocol::GamePhase;
use uuid::Uuid;

fn bot_player(name: &str) -> Player {
    Player {
        id: Uuid::new_v4(),
        seat_key: Uuid::new_v4(),
        name: name.into(),
        score: 0,
        on_board: false,
        connected: true,
        forfeited: false,
        is_bot: true,
    }
}

fn drive_human_turn(room: &mut Room, actor: Uuid) {
    if room.awaiting_keep && !room.dice.is_empty() {
        for i in 0..room.dice.len() {
            if crate::scoring::can_keep_die(room.mode, &room.dice, i) {
                let _ = room.bank(actor, vec![i]);
                return;
            }
        }
        room.recover_stuck_bot(actor);
        return;
    }
    let _ = room.roll(actor, vec![]);
}

fn human(name: &str) -> Player {
    Player {
        id: Uuid::new_v4(),
        seat_key: Uuid::new_v4(),
        name: name.into(),
        score: 0,
        on_board: false,
        connected: true,
        forfeited: false,
        is_bot: false,
    }
}

#[test]
fn bot_decisions_apply_without_error_on_rolled_hands() {
    let samples: Vec<Vec<u8>> = vec![
        vec![1, 2, 3, 4, 6],
        vec![5, 5, 2, 3, 4],
        vec![3, 3, 3, 2, 6],
        vec![1, 1, 1, 2, 3],
        vec![5, 2, 3, 4, 6],
    ];
    for dice in samples {
        let mut room = Room::new("BOT1".into(), human("Host"));
        room.players.push(bot_player("Bot 1"));
        room.win_score = 10_000;
        room.board_threshold = 500;
        crate::game::with_forced_round_starter(0, || room.start().unwrap());
        let bot_id = room.players[1].id;
        room.turn_index = 1;
        room.dice = dice;
        room.awaiting_keep = true;
        room.bust_showing = false;

        let action = decide(&room, bot_id).expect("playing bot should act");
        apply(&mut room, bot_id, action).expect("bot action must be legal");
    }
}

#[test]
fn all_bots_game_runs_to_completion() {
    crate::game::with_forced_rolls(vec![vec![4, 4, 4, 4, 4]], || {
        let mut room = Room::new("BOT2".into(), bot_player("Bot 1"));
        room.add_bot().unwrap();
        crate::game::with_forced_round_starter(0, || room.start().unwrap());

        for _ in 0..12 {
            if room.phase == GamePhase::Finished {
                break;
            }
            let Some(actor) = room.acting_player_id() else {
                break;
            };
            assert!(
                room.acting_player().is_some_and(|p| p.is_bot),
                "expected only bots to act"
            );
            assert!(act(&mut room, actor));
        }
        assert_eq!(room.phase, GamePhase::Finished);
        assert!(room.winner_id.is_some());
    });
}

#[test]
fn humans_and_bots_advance_turns_without_stalling() {
    crate::game::with_forced_rolls(vec![vec![5, 2, 3, 4, 6], vec![1, 2, 3, 4, 6]], || {
        let mut room = Room::new("BOT3".into(), human("Host"));
        room.add_bot().unwrap();
        crate::game::with_forced_round_starter(0, || room.start().unwrap());
        for _ in 0..6 {
            if room.phase == GamePhase::Finished {
                break;
            }
            let Some(actor) = room.acting_player_id() else {
                break;
            };
            if room.acting_player().is_some_and(|p| p.is_bot) {
                assert!(act(&mut room, actor));
            } else {
                drive_human_turn(&mut room, actor);
            }
        }
        assert_ne!(room.phase, GamePhase::Lobby);
    });
}

#[test]
fn steal_window_bot_decline_is_legal() {
    let mut room = Room::new("STL".into(), human("A"));
    let b = bot_player("Bot 1");
    let bot_id = b.id;
    room.players.push(b);
    room.players.push(human("C"));
    room.win_score = 10_000;
    room.board_threshold = 500;
    crate::game::with_forced_round_starter(0, || room.start().unwrap());
    room.players[0].on_board = true;
    room.players[0].score = 1000;
    room.players[1].on_board = true;
    room.players[1].score = 2000;
    room.phase = GamePhase::StealWindow;
    room.pending_bank = Some(crate::game::PendingBank {
        player_id: room.players[0].id,
        points: 200,
        leftover: 3,
    });
    room.turn_index = 0;

    let action = decide(&room, bot_id).expect("steal window");
    apply(&mut room, bot_id, action).unwrap();
}
