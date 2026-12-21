use super::*;
use crate::protocol::GameLogKind;

fn start_for_tests(room: &mut Room) {
    with_forced_round_starter(0, || room.start().unwrap());
}

fn player(name: &str) -> Player {
    Player {
        id: Uuid::new_v4(),
        seat_key: Uuid::new_v4(),
        name: name.into(),
        score: 0,
        on_board: false,
        connected: true,
        forfeited: false,
        is_bot: false,
        bot_difficulty: Default::default(),
    }
}

fn room_with_two() -> Room {
    with_forced_round_starter(0, || {
        let mut room = Room::new("TEST1".into(), player("A"));
        room.win_score = 10_000;
        room.players.push(player("B"));
        room.start().unwrap();
        room
    })
}

#[test]
fn needs_two_to_start() {
    let mut room = Room::new("X".into(), player("Solo"));
    assert!(room.start().is_err());
}

#[test]
fn host_can_add_and_remove_bots_in_lobby() {
    let mut room = Room::new("BOTS".into(), player("Host"));
    let host_id = room.host_id;
    room.add_bot().unwrap();
    room.add_bot().unwrap();
    assert_eq!(room.players.len(), 3);
    assert!(room.players[1].is_bot);
    let bot_id = room.players[2].id;
    room.remove_bot(host_id, bot_id).unwrap();
    assert_eq!(room.players.len(), 2);
    start_for_tests(&mut room);
}

#[test]
fn host_can_set_each_bot_difficulty() {
    use crate::protocol::BotDifficulty;
    let mut room = Room::new("BDIF".into(), player("Host"));
    let host_id = room.host_id;
    room.add_bot().unwrap();
    room.add_bot().unwrap();
    let bot_a = room.players[1].id;
    let bot_b = room.players[2].id;
    room.set_bot_difficulty(host_id, bot_a, BotDifficulty::Easy)
        .unwrap();
    room.set_bot_difficulty(host_id, bot_b, BotDifficulty::Hard)
        .unwrap();
    assert_eq!(room.players[1].bot_difficulty, BotDifficulty::Easy);
    assert_eq!(room.players[2].bot_difficulty, BotDifficulty::Hard);
}

#[test]
fn rolls_append_to_event_log() {
    let mut room = room_with_two();
    let id = room.players[0].id;
    let before = room.view_for(id).event_log.len();
    room.roll(id, vec![]).unwrap();
    let log = room.view_for(id).event_log;
    assert!(log.len() > before);
    assert!(log.iter().any(|e| e.kind == GameLogKind::Roll));
}

#[test]
fn board_threshold_enforced() {
    let mut room = room_with_two();
    let id = room.players[0].id;
    room.dice = vec![5, 2, 3, 4, 6];
    room.awaiting_keep = true;
    room.keep(id, vec![0]).unwrap();
    assert_eq!(room.turn_points, 50);
    let err = room.bank(id, vec![]).unwrap_err();
    assert!(err.contains("1,000") || err.contains("1000"));
}

#[test]
fn host_can_switch_to_farkle() {
    let mut room = Room::new("FARK".into(), player("A"));
    room.players.push(player("B"));
    room.update_settings(GameMode::Farkle, Some(60), 500, None, None)
        .unwrap();
    assert_eq!(room.mode, GameMode::Farkle);
    assert_eq!(room.board_threshold, 500);
    assert_eq!(room.dice_count(), 6);
    start_for_tests(&mut room);
    let id = room.players[0].id;
    room.dice = vec![5, 2, 3, 4, 6, 6];
    room.awaiting_keep = true;
    room.keep(id, vec![0]).unwrap();
    assert_eq!(room.turn_points, 50);
    let err = room.bank(id, vec![]).unwrap_err();
    assert!(err.contains("500"));
    room.dice = vec![1, 1, 1, 2, 3, 4];
    room.awaiting_keep = true;
    room.turn_points = 0;
    room.bank(id, vec![0, 1, 2]).unwrap();
    assert_eq!(room.players[0].score, 1000);
    assert!(room.players[0].on_board);
}

#[test]
fn settings_locked_after_start() {
    let mut room = room_with_two();
    assert!(
        room.update_settings(GameMode::Farkle, Some(60), 500, None, None)
            .is_err()
    );
}

#[test]
fn idle_forfeit_defaults_off() {
    let mut room = Room::new("NEW".into(), player("A"));
    assert!(room.idle_timeout_secs.is_none());
    room.players.push(player("B"));
    start_for_tests(&mut room);
    assert!(room.action_deadline_ms.is_none());
    assert!(!room.check_timeout(now_ms().saturating_add(120_000)));
}

#[test]
fn custom_board_threshold_enforced() {
    let mut room = Room::new("CUST".into(), player("A"));
    room.players.push(player("B"));
    room.update_settings(GameMode::Bones, None, 2_000, None, None)
        .unwrap();
    assert_eq!(room.board_threshold, 2_000);
    start_for_tests(&mut room);
    let id = room.players[0].id;
    room.dice = vec![1, 1, 1, 2, 3];
    room.awaiting_keep = true;
    let err = room.bank(id, vec![0, 1, 2]).unwrap_err();
    assert!(err.contains("2,000") || err.contains("2000"));
    room.turn_points = 1_000;
    room.dice = vec![1, 1, 1, 2, 3];
    room.awaiting_keep = true;
    room.bank(id, vec![0, 1, 2]).unwrap();
    assert_eq!(room.players[0].score, 2_000);
    assert!(room.players[0].on_board);
}

#[test]
fn invalid_board_threshold_rejected() {
    let mut room = Room::new("BAD".into(), player("A"));
    // 2 × 6_000 exceeds the default 10,000 limit.
    assert!(
        room.update_settings(GameMode::Bones, None, 6_000, None, None)
            .is_err()
    );
    assert_eq!(room.board_threshold, 1_000);
    assert!(
        room.update_settings(GameMode::Bones, None, 1_000, Some(1_500), None)
            .is_err()
    );
    room.update_settings(GameMode::Bones, None, 750, None, None)
        .unwrap();
    assert_eq!(room.board_threshold, 750);
    room.update_settings(GameMode::Bones, None, 2_000, Some(10_000), None)
        .unwrap();
    assert_eq!(room.win_score, 10_000);
}

#[test]
fn game_limit_must_be_a_positive_multiple_of_fifty() {
    let mut room = Room::new("LIMIT".into(), player("A"));
    for limit in [0, 1, 99, 10_001, u32::MAX] {
        let err = room
            .update_settings(GameMode::Bones, None, 0, Some(limit), None)
            .unwrap_err();
        assert!(err.contains("multiple of 50"));
        assert_eq!(room.win_score, DEFAULT_WIN_SCORE);
        assert_eq!(room.board_threshold, 1_000);
    }
    room.players.push(player("B"));
    room.win_score = 2_001; // Previously accepted, e.g. in a saved lobby.
    assert!(room.start().is_err());
    assert_eq!(room.phase, GamePhase::Lobby);
    room.update_settings(GameMode::Bones, None, 0, Some(50), None)
        .unwrap();
    start_for_tests(&mut room);
}

#[test]
fn switching_mode_resets_board_threshold_to_game_default() {
    let mut room = Room::new("SNAP".into(), player("A"));
    room.update_settings(GameMode::Bones, None, 2_000, None, None)
        .unwrap();
    assert_eq!(room.board_threshold, 2_000);
    room.update_settings(GameMode::Farkle, None, 2_000, None, None)
        .unwrap();
    assert_eq!(room.mode, GameMode::Farkle);
    assert_eq!(room.board_threshold, 500);
    room.update_settings(GameMode::Farkle, None, 750, None, None)
        .unwrap();
    assert_eq!(room.board_threshold, 750);
    room.update_settings(GameMode::Bones, None, 750, None, None)
        .unwrap();
    assert_eq!(room.mode, GameMode::Bones);
    assert_eq!(room.board_threshold, 1_000);
}

#[test]
fn idle_forfeit_can_be_disabled() {
    let mut room = Room::new("OFF".into(), player("A"));
    room.players.push(player("B"));
    room.update_settings(GameMode::Bones, None, 1_000, None, None)
        .unwrap();
    assert!(room.idle_timeout_secs.is_none());
    start_for_tests(&mut room);
    assert!(room.action_deadline_ms.is_none());
    assert!(!room.check_timeout(now_ms().saturating_add(120_000)));
    assert!(!room.players[0].forfeited);
}

#[test]
fn idle_forfeit_allows_longer_lobby_options() {
    let mut room = Room::new("LONG".into(), player("A"));
    for secs in [600, 900, 1_200, 1_800] {
        room.update_settings(GameMode::Bones, Some(secs), 1_000, None, None)
            .unwrap();
        assert_eq!(room.idle_timeout_secs, Some(secs));
    }
    assert!(
        room.update_settings(GameMode::Bones, Some(7 * 60), 1_000, None, None)
            .is_err()
    );
    assert_eq!(format_duration_secs(1_800), "30 minutes");
}

#[test]
fn farkle_three_pairs_does_not_bust() {
    let mut room = Room::new("PAIR".into(), player("A"));
    room.players.push(player("B"));
    room.update_settings(GameMode::Farkle, Some(60), 500, None, None)
        .unwrap();
    start_for_tests(&mut room);
    let id = room.players[0].id;
    room.dice = vec![2, 2, 3, 3, 4, 4];
    room.awaiting_keep = true;
    room.bank(id, vec![0, 1, 2, 3, 4, 5]).unwrap();
    assert_eq!(room.players[0].score, 1500);
    assert!(room.players[0].on_board);
}

#[test]
fn reclaim_keeps_host() {
    let seat = Uuid::new_v4();
    let old_id = Uuid::new_v4();
    let mut room = Room::new(
        "R".into(),
        Player {
            id: old_id,
            seat_key: seat,
            name: "Host".into(),
            score: 500,
            on_board: true,
            connected: false,
            forfeited: false,
            is_bot: false,
            bot_difficulty: Default::default(),
        },
    );
    room.players.push(player("Guest"));
    let new_id = Uuid::new_v4();
    room.reclaim_seat(seat, new_id, "Host".into()).unwrap();
    assert_eq!(room.host_id, new_id);
    assert_eq!(room.players[0].id, new_id);
    assert!(room.players[0].connected);
    assert_eq!(room.players[0].score, 500);
    assert_eq!(room.view_for(new_id).invite_path, "/g/R");
}

#[test]
fn bank_keeps_then_banks() {
    let mut room = room_with_two();
    let id = room.players[0].id;
    room.dice = vec![1, 1, 1, 2, 3];
    room.awaiting_keep = true;
    room.bank(id, vec![0, 1, 2]).unwrap();
    assert_eq!(room.players[0].score, 1000);
    assert!(room.players[0].on_board);
    assert_eq!(room.current_player().unwrap().id, room.players[1].id);
}

#[test]
fn bust_keeps_dice_on_the_table() {
    let mut room = room_with_two();
    let b = room.players[1].id;
    room.dice = vec![2, 3, 4, 6, 6];
    room.awaiting_keep = true;
    room.status_message = format!("{} busted.", room.players[0].name);
    room.turn_points = 0;
    room.begin_next_turn(true);
    assert_eq!(room.dice, vec![2, 3, 4, 6, 6]);
    assert!(room.bust_showing);
    assert_eq!(room.current_player().unwrap().id, b);
    assert!(!room.awaiting_keep);
    assert_eq!(room.dice_to_roll(), 5);
    let view = room.view_for(b);
    assert!(view.bust);
    assert_eq!(view.dice, vec![2, 3, 4, 6, 6]);
    assert_eq!(view.message, format!("{} busted.", room.players[0].name));
}

#[test]
fn bust_ending_lap_passes_to_game_opener() {
    let mut room = room_with_two();
    let a = room.players[0].id;
    room.turn_index = 1;
    room.turn_starter_index = 0;
    room.dice = vec![4];
    room.awaiting_keep = true;
    room.turn_points = 0;
    room.status_message = format!("{} busted.", room.players[1].name);
    room.begin_next_turn(true);
    assert_eq!(room.current_player().unwrap().id, a);
    assert_eq!(room.turn_starter_index, 0);
    assert_eq!(room.dice, vec![4]);
    assert!(room.bust_showing);
    let view = room.view_for(a);
    assert!(view.bust);
}

#[test]
fn invite_path_includes_code() {
    let room = Room::new("ABC12".into(), player("Host"));
    assert_eq!(room.view_for(room.host_id).invite_path, "/g/ABC12");
    assert_eq!(room.view_for(room.host_id).code, "ABC12");
    assert!(room.view_for(room.host_id).log_path.contains("/log/"));
}

#[test]
fn host_can_end_game_early() {
    let mut room = room_with_two();
    let host = room.host_id;
    let guest = room.players[1].id;
    room.players[0].score = 2400;
    room.players[0].on_board = true;
    room.players[1].score = 1100;
    room.players[1].on_board = true;

    assert!(room.end_game(guest).is_err());
    room.end_game(host).unwrap();
    assert_eq!(room.phase, GamePhase::Finished);
    assert_eq!(room.winner_id, Some(host));
    assert!(room.status_message.contains("wins with 2,400"));
}

#[test]
fn end_game_tie_has_no_winner() {
    let mut room = room_with_two();
    room.players[0].score = 1500;
    room.players[0].on_board = true;
    room.players[1].score = 1500;
    room.players[1].on_board = true;
    room.end_game(room.host_id).unwrap();
    assert_eq!(room.phase, GamePhase::Finished);
    assert_eq!(room.winner_id, None);
    assert!(room.status_message.contains("No winner"));
}

#[test]
fn end_game_applies_pending_bank() {
    let mut room = room_with_two();
    let host = room.host_id;
    room.players[0].score = 1000;
    room.players[0].on_board = true;
    room.players[1].score = 2000;
    room.players[1].on_board = true;
    room.pending_bank = Some(PendingBank {
        player_id: host,
        points: 400,
        leftover: 2,
    });
    room.phase = GamePhase::StealWindow;
    room.end_game(host).unwrap();
    assert_eq!(room.players[0].score, 1400);
    assert_eq!(room.winner_id, Some(room.players[1].id));
    assert!(room.pending_bank.is_none());
}

#[test]
fn cannot_end_game_in_lobby() {
    let mut room = Room::new("LOBBY".into(), player("Host"));
    room.players.push(player("Guest"));
    assert!(room.end_game(room.host_id).is_err());
}

fn room_with_three() -> Room {
    with_forced_round_starter(0, || {
        let mut room = Room::new("TEST3".into(), player("A"));
        room.players.push(player("B"));
        room.players.push(player("C"));
        room.start().unwrap();
        room
    })
}

#[test]
fn lap_complete_returns_to_game_opener() {
    let mut room = room_with_three();
    room.turn_index = 2;
    room.turn_starter_index = 0;
    room.begin_next_turn(false);
    assert_eq!(room.turn_index, 0);
    assert_eq!(room.turn_starter_index, 0);
}

#[test]
fn mid_lap_keeps_seating_order() {
    let mut room = room_with_three();
    room.begin_next_turn(false);
    assert_eq!(room.turn_index, 1);
    assert_eq!(room.turn_starter_index, 0);
}

#[test]
fn shuffle_setting_can_reorder_seats_at_start() {
    let mut room = Room::new("SHUF".into(), player("A"));
    room.players.push(player("B"));
    room.players.push(player("C"));
    room.shuffle_player_order = true;
    let original_first = room.players[0].id;
    let mut saw_shuffle = false;
    for _ in 0..32 {
        let mut trial = room.clone();
        with_forced_round_starter(0, || trial.start().unwrap());
        if trial.players[0].id != original_first {
            saw_shuffle = true;
            break;
        }
    }
    assert!(saw_shuffle);
}

#[test]
fn player_can_forfeit_and_opponent_wins() {
    let mut room = room_with_two();
    let host = room.host_id;
    let guest = room.players[1].id;
    room.players[1].score = 800;
    room.forfeit(host, ForfeitCause::Manual).unwrap();
    assert!(room.players[0].forfeited);
    assert_eq!(room.phase, GamePhase::Finished);
    assert_eq!(room.winner_id, Some(guest));
    assert_eq!(room.host_id, guest);
    assert!(room.status_message.contains("forfeited"));
    assert!(room.action_deadline_ms.is_none());
}

#[test]
fn cannot_forfeit_in_lobby() {
    let mut room = Room::new("LOBBY".into(), player("Host"));
    room.players.push(player("Guest"));
    assert!(room.forfeit(room.host_id, ForfeitCause::Manual).is_err());
}

#[test]
fn forfeit_skips_remaining_turns() {
    let mut room = room_with_three();
    let a = room.players[0].id;
    let b = room.players[1].id;
    let c = room.players[2].id;
    room.forfeit(b, ForfeitCause::Manual).unwrap();
    assert_eq!(room.phase, GamePhase::Playing);
    assert_eq!(room.current_player().unwrap().id, a);
    room.players[0].on_board = true;
    room.turn_points = 100;
    room.awaiting_keep = false;
    room.bank(a, vec![]).unwrap();
    assert_eq!(room.phase, GamePhase::Playing);
    assert_eq!(room.current_player().unwrap().id, c);
}

#[test]
fn host_forfeit_transfers_host() {
    let mut room = room_with_three();
    let a = room.host_id;
    let b = room.players[1].id;
    room.forfeit(a, ForfeitCause::Manual).unwrap();
    assert_eq!(room.host_id, b);
    assert_eq!(room.phase, GamePhase::Playing);
    assert_eq!(room.current_player().unwrap().id, b);
    assert!(room.players[0].forfeited);
}

#[test]
fn host_forfeit_skips_bots_disconnected_and_forfeited_seats() {
    let mut room = Room::new("NEXT".into(), player("Host"));
    room.add_bot().unwrap();
    room.players.push(player("Offline"));
    room.players.push(player("Out"));
    room.players.push(player("Guest"));
    start_for_tests(&mut room);
    room.players[2].connected = false;
    room.forfeit(room.players[3].id, ForfeitCause::Manual)
        .unwrap();
    room.forfeit(room.host_id, ForfeitCause::Timeout).unwrap();
    assert_eq!(room.host_id, room.players[4].id);
    assert_eq!(
        room.turn_index, 1,
        "host selection must not change turn order"
    );
}

#[test]
fn late_reconnect_does_not_retake_host_after_grace_handoff() {
    let mut room = room_with_three();
    let seat = room.players[0].seat_key;
    let guest = room.players[1].id;
    room.players[0].connected = false;
    assert!(room.ensure_human_host());
    assert_eq!(room.host_id, guest);
    let new_id = Uuid::new_v4();
    room.reclaim_seat(seat, new_id, "A".into()).unwrap();
    assert!(!room.ensure_human_host());
    assert_eq!(room.host_id, guest);
    assert_eq!(room.acting_player_id(), Some(new_id));
    assert!(!room.players[0].forfeited);
}

#[test]
fn timeout_forfeits_acting_player() {
    let mut room = room_with_two();
    room.idle_timeout_secs = Some(60);
    let guest = room.players[1].id;
    room.action_deadline_ms = Some(now_ms().saturating_sub(1));
    assert!(room.check_timeout(now_ms()));
    assert!(room.players[0].forfeited);
    assert_eq!(room.winner_id, Some(guest));
    assert!(room.status_message.contains("1 minute"));
}

#[test]
fn playing_resets_the_action_deadline() {
    let mut room = room_with_two();
    room.idle_timeout_secs = Some(60);
    let id = room.players[0].id;
    room.dice = vec![1, 2, 3, 4, 6];
    room.awaiting_keep = true;
    room.keep(id, vec![0]).unwrap();
    let deadline = room.action_deadline_ms.expect("deadline");
    let now = now_ms();
    let timeout_ms = room.idle_timeout_secs.unwrap() * 1000;
    assert!(deadline >= now + timeout_ms - 2_000);
    assert!(deadline <= now + timeout_ms + 2_000);
}

#[test]
fn steal_timeout_applies_pending_bank() {
    let mut room = room_with_three();
    let a = room.players[0].id;
    let b = room.players[1].id;
    room.players[0].score = 1000;
    room.players[0].on_board = true;
    room.players[1].on_board = true;
    room.pending_bank = Some(PendingBank {
        player_id: a,
        points: 350,
        leftover: 2,
    });
    room.phase = GamePhase::StealWindow;
    room.action_deadline_ms = Some(now_ms().saturating_sub(1));
    assert_eq!(room.acting_player_id(), Some(b));
    assert!(room.check_timeout(now_ms()));
    assert!(room.players[1].forfeited);
    assert_eq!(room.players[0].score, 1350);
    assert_eq!(room.phase, GamePhase::Playing);
    assert_eq!(room.current_player().unwrap().id, room.players[2].id);
}

#[test]
fn select_is_visible_to_other_players() {
    let mut room = room_with_two();
    let a = room.players[0].id;
    let b = room.players[1].id;
    room.dice = vec![1, 5, 2, 3, 4];
    room.awaiting_keep = true;
    room.select(a, vec![0, 1]).unwrap();
    assert_eq!(room.selected, vec![0, 1]);
    assert_eq!(room.view_for(b).selected, vec![0, 1]);
    assert!(room.select(b, vec![2]).is_err());
    room.select(a, vec![]).unwrap();
    assert!(room.view_for(b).selected.is_empty());
    room.select(a, vec![0, 2]).unwrap();
    assert_eq!(room.selected, vec![0]);
}

#[test]
fn first_bank_rejects_overshoot_and_wins_exactly_without_a_steal() {
    let mut room = room_with_two();
    let id = room.players[0].id;
    room.players[1].on_board = true;
    room.turn_points = 9_950;
    room.dice = vec![1, 5];
    room.awaiting_keep = true;
    room.action_deadline_ms = Some(123);

    assert!(!room.bank_total_legal(10_050));
    assert!(room.keep(id, vec![0]).unwrap_err().contains("exactly"));
    assert!(room.roll(id, vec![0]).unwrap_err().contains("exactly"));
    assert!(room.bank(id, vec![0]).unwrap_err().contains("exactly"));
    assert!(room.awaiting_keep);
    assert_eq!(room.turn_points, 9_950);
    assert!(!room.players[0].on_board);
    assert_eq!(room.players[0].score, 0);

    room.bank(id, vec![1]).unwrap();
    assert_eq!(room.phase, GamePhase::Finished);
    assert_eq!(room.winner_id, Some(id));
    assert!(room.players[0].on_board);
    assert_eq!(room.players[0].score, 10_000);
    assert!(room.action_deadline_ms.is_none());
    assert!(room.pending_bank.is_none());
    assert_eq!(room.event_log().last().unwrap().kind, GameLogKind::Win);
}

#[test]
fn first_bank_below_target_is_still_protected_from_steals() {
    let mut room = room_with_two();
    room.players[1].on_board = true;
    room.dice = vec![1, 1, 1, 3, 6];
    room.awaiting_keep = true;
    room.bank(room.host_id, vec![0, 1, 2]).unwrap();
    assert_eq!(room.phase, GamePhase::Playing);
    assert_eq!(room.turn_index, 1);
    assert!(room.pending_bank.is_none());
    assert_eq!(room.players[0].score, 1_000);
}

#[test]
fn off_board_overshoot_busts_even_on_a_mulligan() {
    for reroll in [false, true] {
        let mut room = room_with_two();
        room.board_threshold = 0;
        room.win_score = 50;
        let mut rolls = vec![vec![1, 2, 3, 4, 6]];
        if reroll {
            rolls.insert(0, vec![2, 2, 3, 4, 6]);
        }
        with_forced_rolls(rolls, || room.roll(room.host_id, vec![]).unwrap());
        assert!(room.bust_showing);
        assert!(room.status_message.contains("going over"));
        assert_eq!(room.turn_index, 1);
        assert_eq!(room.players[0].score, 0);
    }
}

#[test]
fn full_set_still_wins_off_board_when_no_normal_keep_fits() {
    for mode in [GameMode::Bones, GameMode::Farkle] {
        let mut room = room_with_two();
        room.mode = mode;
        room.board_threshold = 0;
        room.win_score = 50;
        with_forced_rolls(vec![vec![6; room.dice_count()]], || {
            room.roll(room.host_id, vec![]).unwrap();
        });
        assert_eq!(room.phase, GamePhase::Finished);
        assert_eq!(room.winner_id, Some(room.host_id));
    }
}

#[test]
fn bank_overshoot_lets_you_unmark_and_win() {
    let mut room = room_with_two();
    let id = room.players[0].id;
    room.players[0].score = 9_900;
    room.players[0].on_board = true;
    room.dice = vec![1, 1, 5];
    room.awaiting_keep = true;
    let err = room.bank(id, vec![0, 1, 2]).unwrap_err();
    assert!(err.contains("exactly") || err.contains("10,000") || err.contains("10000"));
    assert!(room.awaiting_keep);
    assert_eq!(room.turn_points, 0);
    assert_eq!(room.players[0].score, 9_900);
    room.select(id, vec![0]).unwrap();
    assert_eq!(room.selected, vec![0]);
    room.bank(id, vec![0]).unwrap();
    assert_eq!(room.phase, GamePhase::Finished);
    assert_eq!(room.winner_id, Some(id));
    assert_eq!(room.players[0].score, 10_000);
}

#[test]
fn keep_rejects_selection_that_would_go_over() {
    let mut room = room_with_two();
    let id = room.players[0].id;
    room.players[0].score = 9_800;
    room.players[0].on_board = true;
    room.mode = GameMode::Farkle;
    room.dice = vec![2, 4, 5, 3, 3, 3];
    room.awaiting_keep = true;
    let err = room.keep(id, vec![3, 4, 5]).unwrap_err();
    assert!(err.contains("exactly") || err.contains("10,000"));
    assert_eq!(room.turn_points, 0);
    assert!(room.awaiting_keep);
    // Lone 5 still fits under the cap.
    room.keep(id, vec![2]).unwrap();
    assert_eq!(room.turn_points, 50);
}

#[test]
fn roll_busts_when_only_scoring_keeps_go_over() {
    let mut room = room_with_two();
    let id = room.players[0].id;
    let next = room.players[1].id;
    room.players[0].score = 9_800;
    room.players[0].on_board = true;
    room.mode = GameMode::Farkle;
    room.dice = vec![2, 4, 3, 3, 3, 6];
    room.selected.clear();
    room.awaiting_keep = true;
    room.bust_showing = false;
    room.turn_points = 0;
    room.resolve_rolled_dice(id, None).unwrap();
    assert_eq!(room.current_player().unwrap().id, next);
    assert!(room.bust_showing);
    assert!(room.status_message.contains("going over"));
    assert_eq!(room.dice, vec![2, 4, 3, 3, 3, 6]);
}

#[test]
fn bank_offers_steal_when_next_would_go_over() {
    let mut room = room_with_two();
    let a = room.players[0].id;
    let b = room.players[1].id;
    room.players[0].score = 1000;
    room.players[0].on_board = true;
    room.players[1].score = 9400;
    room.players[1].on_board = true;
    room.dice = vec![1, 1, 1, 2, 3];
    room.awaiting_keep = true;
    room.bank(a, vec![0, 1, 2]).unwrap();
    assert_eq!(room.phase, GamePhase::StealWindow);
    assert!(room.pending_bank.is_some());
    assert_eq!(room.players[0].score, 1000);
    assert!(room.view_for(b).steal_available);
}

#[test]
fn bank_offers_steal_when_next_can_take_it() {
    let mut room = room_with_two();
    let a = room.players[0].id;
    let b = room.players[1].id;
    room.players[0].score = 1000;
    room.players[0].on_board = true;
    room.players[1].score = 1000;
    room.players[1].on_board = true;
    room.dice = vec![1, 1, 1, 2, 3];
    room.awaiting_keep = true;
    room.bank(a, vec![0, 1, 2]).unwrap();
    assert_eq!(room.phase, GamePhase::StealWindow);
    let pending = room.pending_bank.as_ref().unwrap();
    assert_eq!(pending.points, 1000);
    assert_eq!(pending.leftover, 2);
    assert!(room.view_for(b).steal_available);
    assert!(!room.view_for(a).steal_available);
}

#[test]
fn bank_offers_steal_when_it_hits_exactly_10000() {
    let mut room = room_with_two();
    let a = room.players[0].id;
    let b = room.players[1].id;
    room.players[0].score = 1000;
    room.players[0].on_board = true;
    room.players[1].score = 9000;
    room.players[1].on_board = true;
    room.dice = vec![1, 1, 1, 2, 3];
    room.awaiting_keep = true;
    room.bank(a, vec![0, 1, 2]).unwrap();
    assert_eq!(room.phase, GamePhase::StealWindow);
    assert!(room.view_for(b).steal_available);
}

#[test]
fn steal_overshoot_still_rolls_leftover_dice() {
    let mut room = room_with_two();
    let a = room.players[0].id;
    let b = room.players[1].id;
    room.players[0].score = 1000;
    room.players[0].on_board = true;
    room.players[1].score = 9500;
    room.players[1].on_board = true;
    room.pending_bank = Some(PendingBank {
        player_id: a,
        points: 1000,
        leftover: 2,
    });
    room.phase = GamePhase::StealWindow;
    room.steal(b).unwrap();
    assert!(room.pending_bank.is_none());
    // Leftover dice were rolled — either still selecting, or a bust left them showing.
    assert_eq!(room.dice.len(), 2);
    assert!(room.awaiting_keep || room.bust_showing);
}

#[test]
fn steal_overshoot_scoring_roll_burns_bank() {
    let mut room = room_with_two();
    let a = room.players[0].id;
    let b = room.players[1].id;
    room.players[0].score = 1000;
    room.players[0].on_board = true;
    room.players[1].score = 9500;
    room.players[1].on_board = true;
    room.turn_index = 1;
    room.turn_starter_index = 1;
    room.turn_points = 1000;
    room.dice = vec![1, 2];
    room.awaiting_keep = true;
    room.bust_showing = false;
    with_forced_round_starter(0, || {
        room.resolve_rolled_dice(b, Some((a, 1000))).unwrap();
    });
    // Scoring die on an already-over bank burns the points.
    assert_eq!(room.players[0].score, 1000);
    assert_eq!(room.players[1].score, 9500);
    assert_eq!(room.current_player().unwrap().id, a);
    assert!(room.bust_showing);
    assert!(room.status_message.contains("gone") || room.status_message.contains("over"));
    assert_eq!(room.dice, vec![1, 2]);
}

#[test]
fn steal_overshoot_bust_roll_returns_bank() {
    let mut room = room_with_two();
    let a = room.players[0].id;
    let b = room.players[1].id;
    room.players[0].score = 1000;
    room.players[0].on_board = true;
    room.players[1].score = 9500;
    room.players[1].on_board = true;
    room.turn_index = 1;
    room.turn_starter_index = 1;
    room.turn_points = 1000;
    room.dice = vec![2, 3];
    room.awaiting_keep = true;
    room.bust_showing = false;
    with_forced_round_starter(0, || {
        room.resolve_rolled_dice(b, Some((a, 1000))).unwrap();
    });
    // No scoring die — banker keeps the pending total.
    assert_eq!(room.players[0].score, 2000);
    assert_eq!(room.players[1].score, 9500);
    assert_eq!(room.current_player().unwrap().id, a);
    assert!(room.bust_showing);
    assert!(room.status_message.contains("busted the steal"));
    assert_eq!(room.dice, vec![2, 3]);
}

#[test]
fn steal_overshoot_scoring_roll_burns_in_farkle_too() {
    let mut room = room_with_two();
    room.mode = GameMode::Farkle;
    let a = room.players[0].id;
    let b = room.players[1].id;
    room.players[0].score = 2000;
    room.players[0].on_board = true;
    room.players[1].score = 9800;
    room.players[1].on_board = true;
    room.turn_index = 1;
    room.turn_points = 500;
    room.dice = vec![5, 2, 4];
    room.awaiting_keep = true;
    room.bust_showing = false;
    room.resolve_rolled_dice(b, Some((a, 500))).unwrap();
    assert_eq!(room.players[0].score, 2000);
    assert_eq!(room.players[1].score, 9800);
    assert!(room.bust_showing);
    assert!(room.status_message.contains("gone") || room.status_message.contains("over"));
}

#[test]
fn rematch_clears_forfeit() {
    let mut room = room_with_three();
    let a = room.host_id;
    room.forfeit(room.players[1].id, ForfeitCause::Manual)
        .unwrap();
    room.phase = GamePhase::Finished;
    room.rematch(a).unwrap();
    assert!(room.players.iter().all(|p| !p.forfeited));
    assert!(room.action_deadline_ms.is_none());
}

#[test]
fn vacate_lobby_removes_player_and_transfers_host() {
    let mut room = Room::new("LOBBY".into(), player("Host"));
    room.players.push(player("Guest"));
    let host_id = room.players[0].id;
    let host_seat = room.players[0].seat_key;
    let guest_id = room.players[1].id;
    let (old_id, empty) = room.vacate_seat(host_seat).unwrap();
    assert_eq!(old_id, host_id);
    assert!(!empty);
    assert_eq!(room.players.len(), 1);
    assert_eq!(room.host_id, guest_id);
    assert!(room.status_message.contains("left"));
}

#[test]
fn lobby_host_passes_to_human_seated_after_bot() {
    let mut room = Room::new("LOBBY".into(), player("Host"));
    room.add_bot().unwrap();
    room.players.push(player("Guest"));
    let guest = room.players[2].id;
    room.vacate_seat(room.players[0].seat_key).unwrap();
    assert_eq!(room.host_id, guest);
    assert!(room.view_for(guest).you_can_act);
}

#[test]
fn human_joining_bot_only_lobby_can_host() {
    let mut room = Room::new("LOBBY".into(), player("Host"));
    room.add_bot().unwrap();
    room.vacate_seat(room.players[0].seat_key).unwrap();
    assert!(!room.ensure_human_host());
    room.players.push(player("Guest"));
    assert!(room.ensure_human_host());
    assert_eq!(room.host_id, room.players[1].id);
    assert!(!room.ensure_human_host());
}

#[test]
fn finished_host_leaving_preserves_winner_and_transfers_rematch() {
    let mut room = room_with_two();
    let guest = room.players[1].id;
    room.players[0].score = 2_000;
    room.players[0].on_board = true;
    room.end_game(room.host_id).unwrap();
    room.vacate_seat(room.players[0].seat_key).unwrap();
    assert_eq!(room.winner_id, Some(room.players[0].id));
    assert_eq!(room.host_id, guest);
    assert!(room.view_for(guest).you_can_act);
    room.rematch(guest).unwrap();
    assert_eq!(room.phase, GamePhase::Lobby);
}

#[test]
fn vacate_last_lobby_player_empties_room() {
    let mut room = Room::new("SOLO".into(), player("Host"));
    let seat = room.players[0].seat_key;
    let (_, empty) = room.vacate_seat(seat).unwrap();
    assert!(empty);
    assert!(room.players.is_empty());
}

#[test]
fn vacate_started_game_detaches_without_dropping_row() {
    let mut room = room_with_two();
    let seat = room.players[0].seat_key;
    let old_id = room.players[0].id;
    let (released, empty) = room.vacate_seat(seat).unwrap();
    assert_eq!(released, old_id);
    assert!(!empty);
    assert_eq!(room.players.len(), 2);
    assert_ne!(room.players[0].id, old_id);
    assert!(!room.players[0].connected);
    assert!(room.players[0].forfeited);
    assert_eq!(room.phase, GamePhase::Finished);
}

#[test]
fn vacate_already_forfeited_does_not_remove_row() {
    let mut room = room_with_three();
    let seat = room.players[1].seat_key;
    let old_id = room.players[1].id;
    room.forfeit(old_id, ForfeitCause::Manual).unwrap();
    let (released, empty) = room.vacate_seat(seat).unwrap();
    assert_eq!(released, old_id);
    assert!(!empty);
    assert_eq!(room.players.len(), 3);
    assert!(room.players[1].forfeited);
    assert!(!room.players[1].connected);
    assert_ne!(room.players[1].id, old_id);
    assert_eq!(room.phase, GamePhase::Playing);
}

#[test]
fn mulligan_rerolls_blank_opening_for_unboarded_player() {
    let mut room = room_with_two();
    let id = room.players[0].id;
    assert!(!room.players[0].on_board);
    with_forced_rolls(vec![vec![2, 3, 4, 6, 6], vec![1, 2, 3, 4, 6]], || {
        room.roll(id, vec![]).unwrap();
    });
    assert!(!room.bust_showing);
    assert!(room.awaiting_keep);
    assert_eq!(room.dice, vec![1, 2, 3, 4, 6]);
    assert!(room.mulligan_used);
    assert_eq!(
        room.mulligan_discarded.as_deref(),
        Some(&[2, 3, 4, 6, 6][..])
    );
    assert!(room.status_message.contains("Mulligan"));
    let view = room.view_for(id);
    assert!(view.mulligan);
    assert_eq!(view.mulligan_dice, vec![2, 3, 4, 6, 6]);
    assert_eq!(room.current_player().unwrap().id, id);
}

#[test]
fn mulligan_second_blank_busts() {
    let mut room = room_with_two();
    let a = room.players[0].id;
    let b = room.players[1].id;
    with_forced_rolls(vec![vec![2, 3, 4, 6, 6], vec![2, 2, 3, 4, 6]], || {
        room.roll(a, vec![]).unwrap();
    });
    assert!(room.bust_showing);
    assert_eq!(room.dice, vec![2, 2, 3, 4, 6]);
    assert!(!room.mulligan_used);
    assert!(room.mulligan_discarded.is_none());
    assert!(room.status_message.contains("Mulligan"));
    assert!(room.status_message.contains("busted"));
    assert_eq!(room.current_player().unwrap().id, b);
    let view = room.view_for(b);
    assert!(
        view.you_can_act,
        "next player must be able to roll after bust"
    );
    assert!(!view.awaiting_keep);
    assert!(view.bust);
}

#[test]
fn reclaimed_seat_uses_new_connection_id_for_you_can_act() {
    let mut room = room_with_two();
    let seat = room.players[0].seat_key;
    let old_id = room.players[0].id;
    let new_id = Uuid::new_v4();
    room.reclaim_seat(seat, new_id, "Host".into()).unwrap();
    assert!(!room.view_for(old_id).you_can_act);
    if room.current_player().is_some_and(|p| p.id == new_id) {
        assert!(room.view_for(new_id).you_can_act);
    }
}

#[test]
fn boarded_player_gets_no_mulligan() {
    let mut room = room_with_two();
    let id = room.players[0].id;
    room.players[0].on_board = true;
    room.players[0].score = 1_000;
    with_forced_rolls(vec![vec![2, 3, 4, 6, 6]], || {
        room.roll(id, vec![]).unwrap();
    });
    assert!(room.bust_showing);
    assert!(!room.status_message.contains("Mulligan"));
    assert_eq!(
        room.status_message,
        format!("{} busted.", room.players[0].name)
    );
    assert_eq!(room.current_player().unwrap().id, room.players[1].id);
}

#[test]
fn no_mulligan_mid_turn_on_remaining_dice() {
    let mut room = room_with_two();
    let id = room.players[0].id;
    with_forced_rolls(vec![vec![1, 2, 3, 4, 6], vec![2, 3, 4, 6]], || {
        room.roll(id, vec![]).unwrap();
        assert!(room.awaiting_keep);
        assert!(!room.mulligan_used);
        room.keep(id, vec![0]).unwrap();
        assert_eq!(room.turn_points, 100);
        assert_eq!(room.dice_to_roll(), 4);
        room.roll(id, vec![]).unwrap();
    });
    assert!(room.bust_showing);
    assert!(!room.status_message.contains("Mulligan"));
    assert_eq!(room.current_player().unwrap().id, room.players[1].id);
}

#[test]
fn no_mulligan_on_hot_dice_full_reroll() {
    let mut room = room_with_two();
    let id = room.players[0].id;
    assert!(!room.players[0].on_board);
    with_forced_rolls(vec![vec![1, 1, 1, 5, 5], vec![2, 3, 4, 6, 6]], || {
        room.roll(id, vec![]).unwrap();
        room.keep(id, vec![0, 1, 2, 3, 4]).unwrap();
        assert!(room.dice.is_empty());
        assert!(room.turn_points > 0);
        assert!(room.status_message.contains("Hot dice"));
        room.roll(id, vec![]).unwrap();
    });
    assert!(room.bust_showing);
    assert!(!room.status_message.contains("Mulligan"));
    assert_eq!(room.current_player().unwrap().id, room.players[1].id);
}

#[test]
fn mulligan_resets_each_turn() {
    let mut room = room_with_two();
    let a = room.players[0].id;
    let b = room.players[1].id;

    with_forced_rolls(vec![vec![2, 3, 4, 6, 6], vec![2, 2, 3, 4, 6]], || {
        room.roll(a, vec![]).unwrap()
    });
    assert!(room.bust_showing);
    assert_eq!(room.current_player().unwrap().id, b);
    assert!(!room.mulligan_used);

    with_forced_round_starter(0, || {
        with_forced_rolls(vec![vec![2, 3, 4, 6, 6], vec![2, 2, 3, 4, 6]], || {
            room.roll(b, vec![]).unwrap()
        });
    });
    assert!(room.bust_showing);
    assert_eq!(room.current_player().unwrap().id, a);
    assert!(!room.mulligan_used);

    with_forced_rolls(vec![vec![2, 3, 4, 6, 6], vec![1, 2, 3, 4, 6]], || {
        room.roll(a, vec![]).unwrap()
    });
    assert!(room.awaiting_keep);
    assert!(room.mulligan_used);
    assert!(room.status_message.contains("Mulligan"));
    assert_eq!(room.dice, vec![1, 2, 3, 4, 6]);
    assert_eq!(room.current_player().unwrap().id, a);
}

/// Chi-square goodness-of-fit of `roll_n` against a fair d6.
///
/// Rolls ~1e6 faces through the real server-side path (`rand::rng()` +
/// `random_range(1..=6)`). Critical value ≈25.74 is χ²_{5, 0.0001}:
/// meaningful for catching bias, ~0.01% false-reject rate in CI.
#[test]
fn roll_n_chi_square_uniformity() {
    const N: usize = 1_000_000;
    const FACES: usize = 6;
    // χ² critical value, 5 degrees of freedom, α = 0.0001.
    const CRITICAL: f64 = 25.74;

    let rolls = roll_n(N);
    assert_eq!(rolls.len(), N);

    let mut counts = [0u64; FACES];
    for &face in &rolls {
        assert!((1..=6).contains(&face), "out-of-range face: {face}");
        counts[(face - 1) as usize] += 1;
    }

    let expected = N as f64 / FACES as f64;
    let chi_sq: f64 = counts
        .iter()
        .map(|&observed| {
            let diff = observed as f64 - expected;
            diff * diff / expected
        })
        .sum();

    eprintln!("roll_n chi-square={chi_sq:.4} counts={counts:?}");
    assert!(
        chi_sq < CRITICAL,
        "chi-square {chi_sq} exceeded critical value {CRITICAL} (counts={counts:?})"
    );
}
