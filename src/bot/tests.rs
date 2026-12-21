use super::*;
use crate::game::{Player, Room};
use crate::protocol::{BotDifficulty, GameMode, GamePhase};
use crate::scoring::score_held;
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
        bot_difficulty: BotDifficulty::Normal,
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
        bot_difficulty: BotDifficulty::Normal,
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
fn off_board_bots_take_the_only_legal_keep_to_win() {
    for difficulty in [
        BotDifficulty::Easy,
        BotDifficulty::Normal,
        BotDifficulty::Hard,
    ] {
        let mut room = Room::new("EXACT".into(), human("Host"));
        room.add_bot().unwrap();
        room.players[1].bot_difficulty = difficulty;
        room.board_threshold = 0;
        room.win_score = 50;
        crate::game::with_forced_round_starter(1, || room.start().unwrap());
        let bot = room.players[1].id;
        crate::game::with_forced_rolls(vec![vec![1, 5, 2, 3, 4]], || {
            room.roll(bot, vec![]).unwrap();
        });
        let action = decide(&room, bot).unwrap();
        assert_eq!(action, BotAction::Bank { indices: vec![1] });
        apply(&mut room, bot, action).unwrap();
        assert_eq!(room.winner_id, Some(bot));
        assert_eq!(room.players[1].score, 50);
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

#[test]
fn ka5jx_hand_completes_two_bot_ticks_without_error() {
    crate::game::with_forced_rolls(vec![vec![2, 2, 5, 2, 2], vec![1, 1, 1, 2, 2]], || {
        let mut room = Room::new("KA5JX".into(), human("jason"));
        room.add_bot().unwrap();
        room.start().unwrap();
        room.turn_index = 1;
        let bot_id = room.players[1].id;
        assert!(act(&mut room, bot_id));
        assert!(room.awaiting_keep);
        assert!(act(&mut room, bot_id));
        assert!(room.turn_points >= 400, "bot should have kept the four 2s");
    });
}

#[test]
fn bot_decisions_apply_for_many_random_scoring_hands() {
    use crate::protocol::GameMode;
    use crate::scoring::has_any_score;

    for seed in 0..300u64 {
        let dice: Vec<u8> = (0..5u64)
            .map(|i| (((seed.wrapping_mul(17).wrapping_add(i.wrapping_mul(11))) % 6) + 1) as u8)
            .collect();
        if !has_any_score(GameMode::Bones, &dice) {
            continue;
        }
        let mut room = Room::new("RNG".into(), human("Host"));
        room.players.push(bot_player("Bot 1"));
        room.board_threshold = 1_000;
        room.win_score = 10_000;
        room.start().unwrap();
        let bot_id = room.players[1].id;
        room.turn_index = 1;
        room.dice = dice.clone();
        room.awaiting_keep = true;
        room.bust_showing = false;
        room.turn_points = (seed % 4) as u32 * 50;

        let action = decide(&room, bot_id).expect("bot must decide");
        if let BotAction::Bank { indices } = &action {
            let held =
                score_held(room.mode, &room.dice, indices).expect("bank implies scored keep");
            let total = room.turn_points.saturating_add(held.points);
            assert!(
                room.bank_total_legal(total),
                "seed {seed} dice {dice:?} chose illegal bank"
            );
        }
        assert!(
            apply(&mut room, bot_id, action).is_ok(),
            "seed {seed} dice {dice:?} must apply cleanly"
        );
    }
}

#[test]
fn bot_recovery_advances_after_forced_illegal_bank() {
    let mut room = Room::new("REC".into(), human("jason"));
    room.add_bot().unwrap();
    crate::game::with_forced_round_starter(1, || room.start().unwrap());
    room.turn_index = 1;
    let bot_id = room.players[1].id;
    room.dice = vec![2, 2, 5, 2, 2];
    room.awaiting_keep = true;
    let illegal = BotAction::Bank {
        indices: vec![0, 1, 3, 4],
    };
    assert!(apply(&mut room, bot_id, illegal).is_err());
    crate::game::with_forced_rolls(vec![vec![1, 2, 3, 4, 6]], || {
        assert!(act(&mut room, bot_id));
    });
    if room.current_player().is_some_and(|p| p.id == bot_id) {
        let action = decide(&room, bot_id).expect("acting bot should have a decision");
        assert!(
            apply(&mut room, bot_id, action.clone()).is_ok(),
            "recovery should leave a legal decision, got {action:?}"
        );
    }
}

#[test]
fn repro_ka5jx_four_twos_and_five_off_board() {
    crate::game::with_forced_rolls(vec![vec![2, 2, 5, 2, 2]], || {
        let mut room = Room::new("KA5JX".into(), human("jason"));
        room.add_bot().unwrap();
        room.start().unwrap();
        room.turn_index = 1;
        let bot_id = room.players[1].id;
        assert_eq!(room.current_player().unwrap().id, bot_id);
        assert!(act(&mut room, bot_id), "bot opening roll");
        assert!(room.awaiting_keep);
        let action2 = decide(&room, bot_id).expect("keep phase");
        assert!(
            matches!(action2, BotAction::Roll { .. }),
            "must keep scoring dice and roll again, not bank {:?}",
            action2
        );
        apply(&mut room, bot_id, action2).expect("keep+roll must be legal");
        assert!(act(&mut room, bot_id) || room.current_player().unwrap().id != bot_id);
    });
}

#[test]
fn schedule_delay_longer_while_bust_dice_showing() {
    let mut room = Room::new("WAIT".into(), human("Host"));
    room.add_bot().unwrap();
    assert_eq!(schedule_delay_ms(&room), delay_ms());
    room.bust_showing = true;
    assert!(schedule_delay_ms(&room) > delay_ms());
    assert_eq!(schedule_delay_ms(&room), bust_delay_ms());
}

fn playing_bot(difficulty: BotDifficulty, on_board: bool) -> (Room, Uuid) {
    let mut room = Room::new("PLAY".into(), human("Host"));
    let bot = bot_player("Bot 1");
    let bot_id = bot.id;
    room.players.push(bot);
    room.win_score = 10_000;
    room.board_threshold = 500;
    crate::game::with_forced_round_starter(1, || room.start().unwrap());
    room.turn_index = 1;
    room.players[1].bot_difficulty = difficulty;
    room.players[1].on_board = on_board;
    room.awaiting_keep = true;
    room.bust_showing = false;
    (room, bot_id)
}

#[test]
fn bots_bank_a_modest_total_with_one_die_left() {
    for difficulty in [
        BotDifficulty::Easy,
        BotDifficulty::Normal,
        BotDifficulty::Hard,
    ] {
        let (mut room, bot_id) = playing_bot(difficulty, true);
        room.turn_points = 200;
        room.dice = vec![5, 2];
        let action = decide(&room, bot_id).expect("keep phase");
        assert!(
            matches!(action, BotAction::Bank { .. }),
            "{difficulty:?} should bank 250 with one die left, got {action:?}"
        );
        apply(&mut room, bot_id, action).unwrap();
    }
}

#[test]
fn smarter_bots_steal_a_strong_three_die_offer() {
    let mut room = Room::new("STL2".into(), human("A"));
    let b = bot_player("Bot 1");
    let bot_id = b.id;
    room.players.push(b);
    room.players.push(human("C"));
    room.win_score = 10_000;
    room.board_threshold = 500;
    crate::game::with_forced_round_starter(0, || room.start().unwrap());
    room.players[1].on_board = true;
    room.phase = GamePhase::StealWindow;
    room.pending_bank = Some(crate::game::PendingBank {
        player_id: room.players[0].id,
        points: 200,
        leftover: 3,
    });
    room.turn_index = 0;

    room.players[1].bot_difficulty = BotDifficulty::Easy;
    assert_eq!(decide(&room, bot_id), Some(BotAction::DeclineSteal));

    for difficulty in [BotDifficulty::Normal, BotDifficulty::Hard] {
        room.players[1].bot_difficulty = difficulty;
        assert_eq!(
            decide(&room, bot_id),
            Some(BotAction::Steal),
            "{difficulty:?} should take 200 with three dice left"
        );
    }
}

#[test]
fn bots_bank_the_exact_winning_keep() {
    for difficulty in [
        BotDifficulty::Easy,
        BotDifficulty::Normal,
        BotDifficulty::Hard,
    ] {
        let (mut room, bot_id) = playing_bot(difficulty, true);
        room.players[1].score = 9_900;
        room.dice = vec![1, 5, 2, 3, 6];
        let action = decide(&room, bot_id).expect("winning keep");
        assert_eq!(action, BotAction::Bank { indices: vec![0] });
        apply(&mut room, bot_id, action).unwrap();
        assert_eq!(room.winner_id, Some(bot_id));
        assert_eq!(room.players[1].score, 10_000);
    }
}

#[test]
fn bots_do_not_keep_dice_that_overshoot() {
    for difficulty in [
        BotDifficulty::Easy,
        BotDifficulty::Normal,
        BotDifficulty::Hard,
    ] {
        let (mut room, bot_id) = playing_bot(difficulty, true);
        room.players[1].score = 9_950;
        room.dice = vec![5, 5, 2, 3, 4];
        let action = decide(&room, bot_id).expect("legal keep");
        match &action {
            BotAction::Bank { indices }
            | BotAction::Roll {
                keep_indices: indices,
            } => {
                let held = score_held(room.mode, &room.dice, indices).expect("scored keep");
                assert_eq!(
                    held.used.len(),
                    1,
                    "{difficulty:?} kept an overshooting pair"
                );
                assert_eq!(
                    room.players[1].score + held.points,
                    room.win_score,
                    "{difficulty:?} missed the exact win with {action:?}"
                );
            }
            other => panic!("unexpected {other:?}"),
        }
        apply(&mut room, bot_id, action).unwrap();
        assert_eq!(room.winner_id, Some(bot_id));
    }
}

#[test]
fn farkle_bots_play_a_straight_legally() {
    for difficulty in [
        BotDifficulty::Easy,
        BotDifficulty::Normal,
        BotDifficulty::Hard,
    ] {
        let mut room = Room::new("FARK".into(), human("Host"));
        room.mode = GameMode::Farkle;
        room.board_threshold = 500;
        room.win_score = 10_000;
        let bot = bot_player("Bot 1");
        let bot_id = bot.id;
        room.players.push(bot);
        crate::game::with_forced_round_starter(1, || room.start().unwrap());
        room.turn_index = 1;
        room.players[1].bot_difficulty = difficulty;
        room.players[1].on_board = true;
        room.dice = vec![1, 2, 3, 4, 5, 6];
        room.awaiting_keep = true;
        let action = decide(&room, bot_id).expect("straight");
        apply(&mut room, bot_id, action).expect("Farkle straight must be legal");
    }
}

#[test]
fn off_board_bot_plays_after_a_mulligan() {
    crate::game::with_forced_rolls(vec![vec![2, 3, 4, 6, 6], vec![1, 5, 2, 3, 4]], || {
        let mut room = Room::new("MULL".into(), human("Host"));
        room.add_bot().unwrap();
        room.board_threshold = 500;
        room.win_score = 10_000;
        crate::game::with_forced_round_starter(1, || room.start().unwrap());
        let bot_id = room.players[1].id;
        assert!(act(&mut room, bot_id), "opening roll");
        assert!(room.mulligan_used);
        assert!(room.awaiting_keep);
        assert!(!room.bust_showing);
        let action = decide(&room, bot_id).expect("keep after mulligan");
        apply(&mut room, bot_id, action).expect("mulligan keep must be legal");
    });
}

#[test]
fn hard_bot_steals_to_deny_a_close_leader() {
    let mut room = Room::new("DENY".into(), human("A"));
    let b = bot_player("Bot 1");
    let bot_id = b.id;
    room.players.push(b);
    room.players.push(human("C"));
    room.win_score = 10_000;
    room.board_threshold = 500;
    crate::game::with_forced_round_starter(0, || room.start().unwrap());
    room.players[0].on_board = true;
    room.players[0].score = 9_200;
    room.players[1].on_board = true;
    room.players[1].score = 4_000;
    room.phase = GamePhase::StealWindow;
    room.pending_bank = Some(crate::game::PendingBank {
        player_id: room.players[0].id,
        points: 500,
        leftover: 1,
    });
    room.turn_index = 0;

    room.players[1].bot_difficulty = BotDifficulty::Normal;
    assert_eq!(decide(&room, bot_id), Some(BotAction::DeclineSteal));
    room.players[1].bot_difficulty = BotDifficulty::Hard;
    assert_eq!(decide(&room, bot_id), Some(BotAction::Steal));
    apply(&mut room, bot_id, BotAction::Steal).unwrap();
}

fn play_bot_game(mode: GameMode, first: BotDifficulty, second: BotDifficulty) -> BotDifficulty {
    let mut room = Room::new("SIM".into(), bot_player("A"));
    room.players[0].bot_difficulty = first;
    room.add_bot().unwrap();
    room.players[1].bot_difficulty = second;
    room.mode = mode;
    room.board_threshold = mode.default_board_threshold();
    room.win_score = 10_000;
    room.start().unwrap();
    for _ in 0..4_000 {
        if room.phase == GamePhase::Finished {
            break;
        }
        let actor = room
            .acting_player_id()
            .expect("bot game should keep acting");
        assert!(act(&mut room, actor), "bot action stalled");
    }
    let winner = room.winner_id.expect("bot game should finish");
    room.players
        .iter()
        .find(|p| p.id == winner)
        .map(|p| p.bot_difficulty)
        .expect("winner is seated")
}

#[test]
fn hard_bot_pushes_when_trailing_a_close_leader() {
    let (mut room, bot_id) = playing_bot(BotDifficulty::Normal, true);
    room.players[0].on_board = true;
    room.players[0].score = 8_800;
    room.players[1].score = 8_200;
    room.turn_points = 500;
    room.dice = vec![1, 2, 3, 4, 5];

    assert_eq!(
        decide(&room, bot_id),
        Some(BotAction::Bank {
            indices: vec![0, 4]
        })
    );
    room.players[1].bot_difficulty = BotDifficulty::Hard;
    assert_eq!(
        decide(&room, bot_id),
        Some(BotAction::Roll {
            keep_indices: vec![0]
        })
    );
}

#[test]
fn harder_bots_beat_easy_in_both_modes() {
    for mode in [GameMode::Bones, GameMode::Farkle] {
        let mut hard_wins = 0;
        let mut normal_wins = 0;
        let games = 24;
        for i in 0..games {
            let (first, second) = if i % 2 == 0 {
                (BotDifficulty::Hard, BotDifficulty::Easy)
            } else {
                (BotDifficulty::Easy, BotDifficulty::Hard)
            };
            if play_bot_game(mode, first, second) == BotDifficulty::Hard {
                hard_wins += 1;
            }
            let (first, second) = if i % 2 == 0 {
                (BotDifficulty::Normal, BotDifficulty::Easy)
            } else {
                (BotDifficulty::Easy, BotDifficulty::Normal)
            };
            if play_bot_game(mode, first, second) == BotDifficulty::Normal {
                normal_wins += 1;
            }
        }
        assert!(
            hard_wins * 2 > games,
            "{mode:?}: Hard beat Easy in {hard_wins}/{games} games"
        );
        assert!(
            normal_wins * 2 > games,
            "{mode:?}: Normal beat Easy in {normal_wins}/{games} games"
        );
    }
}

#[test]
fn bot_decisions_stay_legal_across_difficulties_and_modes() {
    use crate::scoring::has_any_score;

    for mode in [GameMode::Bones, GameMode::Farkle] {
        for difficulty in [
            BotDifficulty::Easy,
            BotDifficulty::Normal,
            BotDifficulty::Hard,
        ] {
            for seed in 0..80u64 {
                let n = mode.dice_count() as u64;
                let dice: Vec<u8> = (0..n)
                    .map(|i| {
                        (((seed.wrapping_mul(17).wrapping_add(i.wrapping_mul(11))) % 6) + 1) as u8
                    })
                    .collect();
                if !has_any_score(mode, &dice) {
                    continue;
                }
                let mut room = Room::new("LEG".into(), human("Host"));
                room.mode = mode;
                room.board_threshold = mode.default_board_threshold();
                room.win_score = 10_000;
                room.players.push(bot_player("Bot 1"));
                room.start().unwrap();
                let bot_id = room.players[1].id;
                room.turn_index = 1;
                room.players[1].bot_difficulty = difficulty;
                room.players[1].on_board = seed % 2 == 0;
                room.players[1].score = if room.players[1].on_board { 1_500 } else { 0 };
                room.dice = dice.clone();
                room.awaiting_keep = true;
                room.turn_points = (seed % 4) as u32 * 50;
                let action = decide(&room, bot_id).expect("bot must decide");
                if let BotAction::Bank { indices } = &action {
                    let held = score_held(room.mode, &room.dice, indices)
                        .expect("bank implies scored keep");
                    let total = room.turn_points.saturating_add(held.points);
                    assert!(
                        room.bank_total_legal(total),
                        "{mode:?} {difficulty:?} seed {seed} illegal bank"
                    );
                }
                apply(&mut room, bot_id, action).unwrap_or_else(|err| {
                    panic!("{mode:?} {difficulty:?} seed {seed} dice {dice:?}: {err}")
                });
            }
        }
    }
}
