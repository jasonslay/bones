use super::*;

#[test]
fn ping_pong_wire_format() {
    assert_eq!(
        serde_json::to_string(&ServerMessage::Ping).unwrap(),
        r#"{"type":"ping"}"#
    );
    let pong: ClientMessage = serde_json::from_str(r#"{"type":"pong"}"#).unwrap();
    assert!(matches!(pong, ClientMessage::Pong));
    let sync: ClientMessage = serde_json::from_str(r#"{"type":"sync"}"#).unwrap();
    assert!(matches!(sync, ClientMessage::Sync));
}

fn sample_view() -> GameView {
    GameView {
        code: "ABC12".into(),
        invite_path: "/g/ABC12".into(),
        phase: GamePhase::Playing,
        mode: GameMode::Bones,
        board_threshold: 1_000,
        win_score: DEFAULT_WIN_SCORE,
        dice_count: 5,
        idle_timeout_secs: Some(60),
        shuffle_player_order: false,
        bot_difficulty: BotDifficulty::Normal,
        players: Vec::new(),
        current_player_id: None,
        you_are: Uuid::nil(),
        host_id: Uuid::nil(),
        dice: vec![1, 2, 3, 4, 5],
        selected: vec![0],
        turn_points: 100,
        awaiting_keep: true,
        bust: false,
        mulligan: false,
        mulligan_dice: Vec::new(),
        pending_bank: None,
        steal_available: false,
        you_can_act: true,
        message: "Select scoring dice".into(),
        winner_id: None,
        action_deadline_ms: None,
        event_log: Vec::new(),
        log_path: "/games/ABC12/log/00000000-0000-0000-0000-000000000000".into(),
    }
}

#[test]
fn state_wire_flattens_game_view() {
    let json = serde_json::to_value(ServerMessage::State(Box::new(sample_view()))).unwrap();
    assert_eq!(json["type"], "state");
    assert_eq!(json["code"], "ABC12");
    assert_eq!(json["phase"], "playing");
    assert_eq!(json["dice"][0], 1);
    assert!(json.get("content").is_none());
}

#[test]
fn update_settings_wire_format() {
    let msg: ClientMessage = serde_json::from_str(
        r#"{"type":"update_settings","mode":"farkle","idle_timeout_secs":null}"#,
    )
    .unwrap();
    assert!(matches!(
        msg,
        ClientMessage::UpdateSettings {
            mode: GameMode::Farkle,
            idle_timeout_secs: None,
            board_threshold: None,
            win_score: None,
            shuffle_player_order: None,
            bot_difficulty: None,
        }
    ));
    let msg: ClientMessage = serde_json::from_str(
            r#"{"type":"update_settings","mode":"bones","idle_timeout_secs":120,"board_threshold":2000,"win_score":50000}"#,
        )
        .unwrap();
    assert!(matches!(
        msg,
        ClientMessage::UpdateSettings {
            mode: GameMode::Bones,
            idle_timeout_secs: Some(120),
            board_threshold: Some(2000),
            win_score: Some(50_000),
            shuffle_player_order: None,
            bot_difficulty: None,
        }
    ));
    let msg: ClientMessage = serde_json::from_str(
        r#"{"type":"update_settings","mode":"bones","idle_timeout_secs":null,"bot_difficulty":"hard"}"#,
    )
    .unwrap();
    assert!(matches!(
        msg,
        ClientMessage::UpdateSettings {
            mode: GameMode::Bones,
            idle_timeout_secs: None,
            bot_difficulty: Some(BotDifficulty::Hard),
            ..
        }
    ));
}
