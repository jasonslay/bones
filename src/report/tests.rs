use super::*;

use axum::http::HeaderValue;
use std::net::{IpAddr, Ipv4Addr};

#[test]
fn rejects_short_and_empty() {
    assert!(sanitize_message("   hi  ").is_err());
    assert!(sanitize_message("").is_err());
}

#[test]
fn accepts_a_sentence() {
    let msg = sanitize_message("  Dice froze after a steal.  ").unwrap();
    assert_eq!(msg, "Dice froze after a steal.");
}

#[test]
fn strips_control_chars() {
    let msg = sanitize_message("It broke\u{0007} on bank.\nTwice.").unwrap();
    assert_eq!(msg, "It broke on bank.\nTwice.");
}

#[test]
fn prefers_cloudflare_connecting_ip() {
    let mut headers = HeaderMap::new();
    headers.insert("cf-connecting-ip", HeaderValue::from_static("203.0.113.9"));
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)), 1234);
    assert_eq!(client_ip(&headers, addr), "203.0.113.9");
}

fn sample_snapshot() -> ReportSnapshot {
    ReportSnapshot {
        code: "ABC12".into(),
        phase: "playing".into(),
        mode: "bones".into(),
        board_threshold: Some(1000),
        win_score: Some(10_000),
        idle_timeout_secs: Some(600),
        players: vec![
            ReportPlayer {
                name: "Jason".into(),
                score: 2400,
                on_board: true,
                connected: true,
                you: true,
                host: true,
                current: true,
                ..Default::default()
            },
            ReportPlayer {
                name: "Sam".into(),
                score: 1100,
                on_board: false,
                connected: false,
                ..Default::default()
            },
        ],
        dice: vec![1, 5, 2, 3, 6],
        selected: vec![0, 1],
        turn_points: 150,
        awaiting_keep: true,
        you_can_act: true,
        status: "Select scoring dice".into(),
        history: vec![
            "lobby · Waiting for players".into(),
            "playing · Jason's turn — roll when ready".into(),
            "playing · Select scoring dice".into(),
        ],
        ..Default::default()
    }
}

#[test]
fn snapshot_includes_scores_dice_and_recent_status() {
    let text = format_snapshot(&sample_snapshot());
    assert!(text.contains("Bones · board 1000 · limit 10000 · idle 10m"));
    assert!(text.contains("Jason 2400 on (you host turn)"));
    assert!(text.contains("Sam 1100 off (away)"));
    assert!(text.contains("dice 1 5 2 3 6"));
    assert!(text.contains("sel 0,1"));
    assert!(text.contains("turn 150"));
    assert!(text.contains("now Select scoring dice"));
    assert!(text.contains("recent:"));
    assert!(text.contains("Waiting for players"));
}

#[test]
fn from_env_loads_when_vars_set() {
    let _lock = env_lock();
    unsafe { std::env::set_var("PUSHOVER_API_TOKEN", "test-token") };
    unsafe { std::env::set_var("PUSHOVER_USER_KEY", "test-user") };
    let pushover = Pushover::from_env();
    assert!(pushover.is_some());
    unsafe {
        std::env::remove_var("PUSHOVER_API_TOKEN");
        std::env::remove_var("PUSHOVER_USER_KEY");
    }
}

fn env_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[test]
fn report_body_keeps_user_text_and_fits_pushover() {
    let body = assemble_body(
        "Dice froze after a steal.",
        "Jason",
        "ABC12",
        "playing",
        "https://bones.jtslay.com/g/ABC12",
        "https://bones.jtslay.com/games/ABC12/log/11111111-1111-1111-1111-111111111111",
        Some(&sample_snapshot()),
    );
    assert!(body.starts_with("Dice froze after a steal."));
    assert!(body.contains("room ABC12"));
    assert!(body.contains("game log:"));
    assert!(body.contains("games/ABC12/log/"));
    assert!(body.contains("dice 1 5 2 3 6"));
    assert!(body.chars().count() <= 1024);
}
