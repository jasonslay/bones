use super::*;
use crate::game;
use crate::plugin::BonesGamePlugin;
use crate::protocol::ClientMessage;
use crate::store::{Store, StoreRef};
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use bevy::app::ScheduleRunnerPlugin;
use bevy::prelude::*;
use futures_util::{SinkExt, StreamExt};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tower::ServiceExt;
use uuid::Uuid;

fn web_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web")
}

fn fresh_state(web_dir: PathBuf) -> AppState {
    state_with_store(web_dir, None)
}

fn state_with_store(web_dir: PathBuf, store: Option<Store>) -> AppState {
    let channels = new_channels(store.map(StoreRef::from));
    channels
        .bevy_tick_ms
        .store(game::now_ms(), Ordering::Relaxed);
    AppState {
        channels,
        web_dir,
        pushover: None,
        admin: None,
    }
}

fn stale_bevy_state(web_dir: PathBuf, age_ms: u64) -> AppState {
    let state = fresh_state(web_dir);
    state
        .channels
        .bevy_tick_ms
        .store(game::now_ms().saturating_sub(age_ms), Ordering::Relaxed);
    state
}

fn shutting_down_state(web_dir: PathBuf) -> AppState {
    let state = fresh_state(web_dir);
    // watch::send needs at least one live receiver (new_channels drops the initial one).
    let _receiver = state.channels.shutdown.subscribe();
    let _ = state.channels.shutdown.send(true);
    state
}

async fn get(app: Router, uri: &str) -> (StatusCode, String, axum::http::HeaderMap) {
    let response = app
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .expect("router");
    let status = response.status();
    let headers = response.headers().clone();
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let text = String::from_utf8_lossy(&body).into_owned();
    (status, text, headers)
}

#[tokio::test]
async fn healthz_ok_when_bevy_fresh() {
    let (status, body, _) = get(router(fresh_state(web_dir())), "/healthz").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "ok");
}

#[tokio::test]
async fn healthz_unavailable_when_bevy_stale() {
    let (status, body, _) = get(
        router(stale_bevy_state(web_dir(), LIVE_BEVY_STALE_MS + 1)),
        "/healthz",
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body, "bevy");
}

#[tokio::test]
async fn healthz_ok_during_shutdown_even_when_bevy_stale() {
    let state = stale_bevy_state(web_dir(), LIVE_BEVY_STALE_MS + 1);
    let _receiver = state.channels.shutdown.subscribe();
    let _ = state.channels.shutdown.send(true);
    let (status, body, _) = get(router(state), "/healthz").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "ok");
}

#[tokio::test]
async fn readyz_ok_when_bevy_fresh_without_valkey() {
    let (status, body, _) = get(router(fresh_state(web_dir())), "/readyz").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "ok");
}

#[tokio::test]
async fn readyz_unavailable_when_bevy_stale() {
    let (status, body, _) = get(
        router(stale_bevy_state(web_dir(), READY_BEVY_STALE_MS + 1)),
        "/readyz",
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body, "bevy");
}

#[tokio::test]
async fn readyz_unavailable_during_shutdown() {
    let state = shutting_down_state(web_dir());
    let (status, body, _) = get(router(state), "/readyz").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body, "shutdown");
}

#[tokio::test]
async fn liveness_tolerates_bevy_age_that_fails_readiness() {
    let state = stale_bevy_state(web_dir(), READY_BEVY_STALE_MS + 500);
    let (live_status, _, _) = get(router(state.clone()), "/healthz").await;
    let (ready_status, ready_body, _) = get(router(state), "/readyz").await;
    assert_eq!(live_status, StatusCode::OK);
    assert_eq!(ready_status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(ready_body, "bevy");
}

#[tokio::test]
async fn index_rewrites_cached_asset_urls() {
    for uri in ["/", "/g/ABC12"] {
        let (status, html, headers) = get(router(fresh_state(web_dir())), uri).await;
        assert_eq!(status, StatusCode::OK);
        assert!(html.contains("styles.css?v="));
        assert!(html.contains("app.js?v="));
        assert!(html.contains("qr.js?v="));
        assert_eq!(
            headers
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
    }
}

#[tokio::test]
async fn static_assets_use_long_cache() {
    let (status, body, headers) = get(router(fresh_state(web_dir())), "/scoring.js").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("scoreDice"));
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("public, max-age=31536000, immutable")
    );
}

#[tokio::test]
async fn game_log_gone_when_room_missing() {
    let token = Uuid::new_v4();
    let (status, body, _) = get(
        router(fresh_state(web_dir())),
        &format!("/games/NOPE1/log/{token}?format=json"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body.contains("no longer available"));
}

#[tokio::test]
async fn game_log_rejects_bad_token_shape() {
    let (status, body, _) = get(
        router(fresh_state(web_dir())),
        "/games/ABC12/log/not-a-uuid?format=json",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body.contains("no longer available"));
}

#[test]
#[ignore = "needs Valkey; run with VALKEY_URL=valkey://127.0.0.1:6379/"]
fn game_log_served_from_valkey_until_deleted() {
    let url = std::env::var("VALKEY_URL").expect("VALKEY_URL required (see README)");
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let handle = rt.handle().clone();
    let store = rt.block_on(Store::connect(&url, handle)).expect("valkey");
    let host = crate::game::Player {
        id: Uuid::new_v4(),
        seat_key: Uuid::new_v4(),
        name: "Host".into(),
        score: 0,
        on_board: false,
        connected: true,
        forfeited: false,
        is_bot: false,
        bot_difficulty: Default::default(),
    };
    let room = crate::game::Room::new("VLG01".into(), host);
    let token = room.log_token;
    assert!(store.create(&room).unwrap());

    let state = state_with_store(web_dir(), Some(store.clone()));
    let (status, body, _) = rt.block_on(get(
        router(state),
        &format!("/games/VLG01/log/{token}?format=json"),
    ));
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("VLG01"));

    let wrong = Uuid::new_v4();
    let (status, _, _) = rt.block_on(get(
        router(state_with_store(web_dir(), Some(store.clone()))),
        &format!("/games/VLG01/log/{wrong}?format=json"),
    ));
    assert_eq!(status, StatusCode::NOT_FOUND);

    store.delete("VLG01").unwrap();
    let (status, body, _) = rt.block_on(get(
        router(state_with_store(web_dir(), Some(store))),
        &format!("/games/VLG01/log/{token}?format=json"),
    ));
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body.contains("no longer available"));
}

fn spawn_bevy_loop(channels: crate::plugin::NetChannels) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins.build().disable::<ScheduleRunnerPlugin>())
            .insert_resource(channels.clone())
            .add_plugins(BonesGamePlugin);
        loop {
            channels
                .bevy_tick_ms
                .store(game::now_ms(), Ordering::Relaxed);
            app.update();
            if app.should_exit().is_some() {
                break;
            }
            if channels.has_pending()
                || crate::plugin::timeout_due(app.world())
                || crate::plugin::bot_due(app.world())
            {
                continue;
            }
            let wait = crate::plugin::next_idle_wait(app.world());
            channels.wake.wait_timeout(wait);
        }
    })
}

async fn ws_recv_text(
    ws: &mut (impl StreamExt<Item = Result<WsMessage, tokio_tungstenite::tungstenite::Error>> + Unpin),
) -> serde_json::Value {
    loop {
        let msg = ws.next().await.expect("ws read").expect("ws frame");
        if let WsMessage::Text(text) = msg {
            let v: serde_json::Value = serde_json::from_str(&text).expect("json");
            if v.get("type").and_then(|t| t.as_str()) == Some("ping") {
                continue;
            }
            return v;
        }
    }
}

type TestWs =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn ws_send(ws: &mut TestWs, msg: &ClientMessage) {
    let text = serde_json::to_string(msg).expect("serialize");
    if ws.send(WsMessage::Text(text)).await.is_err() {
        panic!("ws send");
    }
}

async fn start_test_server() -> (std::net::SocketAddr, std::thread::JoinHandle<()>) {
    let state = fresh_state(web_dir());
    let bevy = spawn_bevy_loop(state.channels.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let app = router(state);
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .expect("serve");
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    (addr, bevy)
}

#[tokio::test]
async fn ws_create_add_bot_start_and_roll() {
    let (addr, _bevy) = start_test_server().await;
    let url = format!("ws://{addr}/ws");
    let (mut ws, _) = connect_async(&url).await.expect("connect");

    let welcome = ws_recv_text(&mut ws).await;
    assert_eq!(welcome["type"], "welcome");
    let _player_id: Uuid = welcome["player_id"]
        .as_str()
        .expect("player_id")
        .parse()
        .expect("uuid");

    ws_send(
        &mut ws,
        &ClientMessage::CreateGame {
            name: "Host".into(),
            seat_key: Uuid::new_v4(),
        },
    )
    .await;

    let created = ws_recv_text(&mut ws).await;
    assert_eq!(created["type"], "game_created");
    let code = created["code"].as_str().expect("code").to_string();

    let lobby = ws_recv_text(&mut ws).await;
    assert_eq!(lobby["type"], "state");
    assert_eq!(lobby["phase"], "lobby");

    ws_send(&mut ws, &ClientMessage::AddBot).await;
    let with_bot = ws_recv_text(&mut ws).await;
    assert_eq!(with_bot["type"], "state");
    assert!(
        with_bot["players"]
            .as_array()
            .expect("players")
            .iter()
            .any(|p| p["is_bot"].as_bool() == Some(true)),
        "bot should join the lobby"
    );

    ws_send(&mut ws, &ClientMessage::StartGame).await;
    let playing = loop {
        let msg = ws_recv_text(&mut ws).await;
        if msg["type"] == "state" && msg["phase"] == "playing" {
            break msg;
        }
        assert_ne!(msg["type"], "error", "unexpected error: {msg}");
    };
    assert_eq!(playing["code"], code);

    let host_id = playing["you_are"].as_str().expect("you_are").to_string();
    let mut view = playing.clone();
    for _ in 0..60 {
        if view["current_player_id"].as_str() == Some(host_id.as_str()) {
            break;
        }
        let msg = tokio::time::timeout(Duration::from_secs(5), ws_recv_text(&mut ws))
            .await
            .expect("timed out waiting for state");
        if msg["type"] == "state" {
            view = msg;
        }
    }
    assert_eq!(
        view["current_player_id"].as_str(),
        Some(host_id.as_str()),
        "host should be up in a two-player table"
    );

    ws_send(
        &mut ws,
        &ClientMessage::Roll {
            indices: Vec::new(),
        },
    )
    .await;

    let after_roll = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let msg = ws_recv_text(&mut ws).await;
            if msg["type"] == "state"
                && (msg["dice"].as_array().is_some_and(|d| !d.is_empty()) || msg["bust"] == true)
            {
                return msg;
            }
            if msg["type"] == "error" {
                panic!("roll failed: {msg}");
            }
        }
    })
    .await
    .expect("timed out waiting for roll state");
    assert_eq!(after_roll["phase"], "playing");
}

#[tokio::test]
async fn ws_reclaim_mid_game_and_roll() {
    let (addr, _bevy) = start_test_server().await;
    let url = format!("ws://{addr}/ws");
    let seat_key = Uuid::new_v4();

    let (mut ws, _) = connect_async(&url).await.expect("connect");
    let welcome = ws_recv_text(&mut ws).await;
    assert_eq!(welcome["type"], "welcome");

    ws_send(
        &mut ws,
        &ClientMessage::CreateGame {
            name: "Host".into(),
            seat_key,
        },
    )
    .await;
    let created = ws_recv_text(&mut ws).await;
    assert_eq!(created["type"], "game_created");
    let code = created["code"].as_str().expect("code").to_string();

    let _lobby = ws_recv_text(&mut ws).await;
    ws_send(&mut ws, &ClientMessage::AddBot).await;
    let _with_bot = ws_recv_text(&mut ws).await;
    ws_send(&mut ws, &ClientMessage::StartGame).await;

    let _playing = loop {
        let msg = ws_recv_text(&mut ws).await;
        if msg["type"] == "state" && msg["phase"] == "playing" {
            break msg;
        }
        assert_ne!(msg["type"], "error", "unexpected error: {msg}");
    };
    drop(ws);

    let (mut ws2, _) = connect_async(&url).await.expect("reconnect");
    let welcome2 = ws_recv_text(&mut ws2).await;
    assert_eq!(welcome2["type"], "welcome");
    let reclaimed_id: Uuid = welcome2["player_id"]
        .as_str()
        .expect("player_id")
        .parse()
        .expect("uuid");

    ws_send(
        &mut ws2,
        &ClientMessage::JoinGame {
            code: code.clone(),
            name: "Host".into(),
            seat_key,
        },
    )
    .await;

    let mut view = loop {
        let msg = ws_recv_text(&mut ws2).await;
        if msg["type"] == "state" && msg["phase"] == "playing" {
            break msg;
        }
        if msg["type"] == "error" {
            panic!("rejoin failed: {msg}");
        }
    };
    assert_eq!(
        view["you_are"]
            .as_str()
            .and_then(|s| Uuid::parse_str(s).ok()),
        Some(reclaimed_id),
        "reclaim must bind the new socket to the reclaimed seat"
    );

    for _ in 0..60 {
        if view["current_player_id"]
            .as_str()
            .and_then(|s| Uuid::parse_str(s).ok())
            == Some(reclaimed_id)
        {
            break;
        }
        view = ws_recv_text(&mut ws2).await;
        assert_eq!(view["type"], "state");
    }

    ws_send(
        &mut ws2,
        &ClientMessage::Roll {
            indices: Vec::new(),
        },
    )
    .await;

    let after_roll = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let msg = ws_recv_text(&mut ws2).await;
            if msg["type"] == "state"
                && (msg["dice"].as_array().is_some_and(|d| !d.is_empty()) || msg["bust"] == true)
            {
                return msg;
            }
            if msg["type"] == "error" {
                panic!("roll after reclaim failed: {msg}");
            }
        }
    })
    .await
    .expect("timed out waiting for roll state");
    assert_eq!(after_roll["phase"], "playing");
}

#[tokio::test]
async fn report_unconfigured_returns_service_unavailable() {
    let state = fresh_state(web_dir());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let app = router(state);
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .expect("serve");
    });

    let client = reqwest::Client::new();
    let response = client
        .post(format!("http://{addr}/report"))
        .json(&serde_json::json!({
            "message": "Dice froze after a steal."
        }))
        .send()
        .await
        .expect("post");
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body: serde_json::Value = response.json().await.expect("json");
    assert!(
        body["error"]
            .as_str()
            .is_some_and(|s| s.contains("not configured"))
    );
}
