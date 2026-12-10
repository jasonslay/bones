use super::*;
use crate::game::{Player, Room};
use crate::protocol::GameLogKind;
use axum::http::HeaderValue;
use uuid::Uuid;

fn host() -> Player {
    Player {
        id: Uuid::new_v4(),
        seat_key: Uuid::new_v4(),
        name: "Host".into(),
        score: 0,
        on_board: false,
        connected: true,
        forfeited: false,
        is_bot: false,
        bot_difficulty: Default::default(),
    }
}

#[test]
fn log_path_uppercases_code() {
    let token = Uuid::new_v4();
    assert_eq!(
        log_path("abc12", token),
        format!("/games/ABC12/log/{token}")
    );
}

#[test]
fn safe_log_path_rejects_bad_paths() {
    assert!(!is_safe_log_path("/g/ABC12"));
    assert!(!is_safe_log_path("/games/ABC12/log/not-a-uuid"));
    let token = Uuid::new_v4();
    assert!(is_safe_log_path(&format!("/games/ABC12/log/{token}")));
}

#[test]
fn log_url_from_path_uses_forwarded_proto() {
    let token = Uuid::new_v4();
    let path = format!("/games/ROOM1/log/{token}");
    let mut headers = HeaderMap::new();
    headers.insert(header::HOST, HeaderValue::from_static("bones.example"));
    headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
    let url = log_url_from_path(&headers, &path).unwrap();
    assert_eq!(url, format!("https://bones.example{path}"));
}

#[test]
fn html_escape_masks_markup() {
    assert_eq!(html_escape("<b>&"), "&lt;b&gt;&amp;");
}

#[test]
fn public_log_omits_seat_keys() {
    let room = Room::new("LOG01".into(), host());
    let json = serde_json::to_string(&room.public_log()).unwrap();
    assert!(!json.contains("seat_key"));
    assert!(json.contains("LOG01"));
}

#[test]
fn gone_html_mentions_unavailable() {
    assert!(gone_html("Game log no longer available").contains("Game log"));
}

#[test]
fn kind_label_covers_roll() {
    assert_eq!(kind_label(GameLogKind::Roll), "roll");
}
