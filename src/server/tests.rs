use super::*;
use crate::game;
use crate::store::Store;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use tower::ServiceExt;
use uuid::Uuid;

fn web_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web")
}

fn fresh_state(web_dir: PathBuf) -> AppState {
    state_with_store(web_dir, None)
}

fn state_with_store(web_dir: PathBuf, store: Option<Store>) -> AppState {
    let channels = new_channels(store);
    channels
        .bevy_tick_ms
        .store(game::now_ms(), Ordering::Relaxed);
    AppState {
        channels,
        web_dir,
        pushover: None,
        pushover_required: false,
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
async fn readyz_unavailable_when_pushover_required_but_missing() {
    let mut state = fresh_state(web_dir());
    state.pushover_required = true;
    let (status, body, _) = get(router(state), "/readyz").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body, "pushover");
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
