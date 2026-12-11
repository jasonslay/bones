mod access;

pub use access::CfAccessConfig;

use crate::game::Room;
use crate::plugin::NetChannels;
use crate::protocol::{GameLogEntry, GameMode, GamePhase};
use axum::Json;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;

const ADMIN_WAIT: Duration = Duration::from_secs(2);

#[derive(Debug)]
pub enum AdminOp {
    ListRooms {
        reply: oneshot::Sender<AdminReply>,
    },
    GetRoom {
        code: String,
        reply: oneshot::Sender<AdminReply>,
    },
}

#[derive(Debug)]
pub enum AdminReply {
    List(Vec<RoomSummary>),
    Detail(Box<RoomDetail>),
    NotFound,
}

#[derive(Clone, Default)]
pub struct AdminQueue {
    next_id: Arc<AtomicU64>,
    pending: Arc<Mutex<Vec<(u64, AdminOp)>>>,
}

impl AdminQueue {
    pub fn new() -> Self {
        Self {
            next_id: Arc::new(AtomicU64::new(0)),
            pending: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn has_pending(&self) -> bool {
        self.pending.lock().ok().is_some_and(|q| !q.is_empty())
    }

    pub async fn list_rooms(&self, channels: &NetChannels) -> Result<Vec<RoomSummary>, AdminError> {
        let (tx, rx) = oneshot::channel();
        self.push(AdminOp::ListRooms { reply: tx }, channels)?;
        match tokio::time::timeout(ADMIN_WAIT, rx).await {
            Ok(Ok(AdminReply::List(rooms))) => Ok(rooms),
            Ok(Ok(_)) => Err(AdminError::Internal),
            Ok(Err(_)) => Err(AdminError::Internal),
            Err(_) => Err(AdminError::Timeout),
        }
    }

    pub async fn get_room(
        &self,
        channels: &NetChannels,
        code: &str,
    ) -> Result<Option<RoomDetail>, AdminError> {
        let (tx, rx) = oneshot::channel();
        self.push(
            AdminOp::GetRoom {
                code: code.to_ascii_uppercase(),
                reply: tx,
            },
            channels,
        )?;
        match tokio::time::timeout(ADMIN_WAIT, rx).await {
            Ok(Ok(AdminReply::Detail(detail))) => Ok(Some(*detail)),
            Ok(Ok(AdminReply::NotFound)) => Ok(None),
            Ok(Ok(_)) => Err(AdminError::Internal),
            Ok(Err(_)) => Err(AdminError::Internal),
            Err(_) => Err(AdminError::Timeout),
        }
    }

    fn push(&self, op: AdminOp, channels: &NetChannels) -> Result<(), AdminError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut q = self.pending.lock().map_err(|_| AdminError::Internal)?;
        q.push((id, op));
        drop(q);
        channels.notify_bevy();
        Ok(())
    }
}

pub fn drain_admin_ops(world: &bevy::prelude::World, queue: &AdminQueue) {
    let mut batch = Vec::new();
    if let Ok(mut q) = queue.pending.lock() {
        batch.append(&mut *q);
    }
    if batch.is_empty() {
        return;
    }
    let rooms = world
        .resource::<crate::game::GameRooms>()
        .by_code
        .values()
        .filter_map(|entity| world.get::<Room>(*entity).cloned())
        .collect::<Vec<_>>();

    for (_, op) in batch {
        match op {
            AdminOp::ListRooms { reply } => {
                let mut summaries: Vec<RoomSummary> = rooms.iter().map(room_summary).collect();
                summaries.sort_by(|a, b| a.code.cmp(&b.code));
                let _ = reply.send(AdminReply::List(summaries));
            }
            AdminOp::GetRoom { code, reply } => {
                let found = rooms
                    .iter()
                    .find(|r| r.code.eq_ignore_ascii_case(&code))
                    .cloned();
                let resp = found
                    .as_ref()
                    .map(|room| AdminReply::Detail(Box::new(room_detail(room))))
                    .unwrap_or(AdminReply::NotFound);
                let _ = reply.send(resp);
            }
        }
    }
}

#[derive(Debug)]
pub enum AdminError {
    Timeout,
    Internal,
}

#[derive(Debug, Clone, Serialize)]
pub struct RoomSummary {
    pub code: String,
    pub phase: GamePhase,
    pub mode: GameMode,
    pub players: usize,
    pub connected: usize,
    pub status: String,
    pub log_entries: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct RoomDetail {
    #[serde(flatten)]
    pub summary: RoomSummary,
    pub host_id: String,
    pub win_score: u32,
    pub board_threshold: u32,
    pub idle_timeout_secs: Option<u64>,
    pub dice: Vec<u8>,
    pub turn_points: u32,
    pub message: String,
    pub players: Vec<AdminPlayer>,
    pub event_log: Vec<GameLogEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AdminPlayer {
    pub name: String,
    pub score: u32,
    pub on_board: bool,
    pub connected: bool,
    pub forfeited: bool,
    pub is_bot: bool,
    pub host: bool,
}

pub fn room_summary(room: &Room) -> RoomSummary {
    let connected = room.players.iter().filter(|p| p.connected).count();
    RoomSummary {
        code: room.code.clone(),
        phase: room.phase,
        mode: room.mode,
        players: room.players.len(),
        connected,
        status: room.status_message.clone(),
        log_entries: room.event_log().len(),
    }
}

pub fn room_detail(room: &Room) -> RoomDetail {
    let host_id = room.host_id.to_string();
    RoomDetail {
        summary: room_summary(room),
        host_id,
        win_score: room.win_score,
        board_threshold: room.board_threshold,
        idle_timeout_secs: room.idle_timeout_secs,
        dice: room.dice.clone(),
        turn_points: room.turn_points,
        message: room.status_message.clone(),
        players: room
            .players
            .iter()
            .map(|p| AdminPlayer {
                name: p.name.clone(),
                score: p.score,
                on_board: p.on_board,
                connected: p.connected,
                forfeited: p.forfeited,
                is_bot: p.is_bot,
                host: p.id == room.host_id,
            })
            .collect(),
        event_log: room.event_log().to_vec(),
    }
}

/// When Valkey is configured, read the global room set so admin stays consistent across replicas.
async fn list_rooms(channels: &NetChannels) -> Result<Vec<RoomSummary>, AdminError> {
    if let Some(store) = &channels.store {
        let rooms = store
            .scan_all_async()
            .await
            .map_err(|_| AdminError::Internal)?;
        let mut summaries: Vec<RoomSummary> = rooms.iter().map(room_summary).collect();
        summaries.sort_by(|a, b| a.code.cmp(&b.code));
        return Ok(summaries);
    }
    channels.admin_queue.list_rooms(channels).await
}

async fn get_room(channels: &NetChannels, code: &str) -> Result<Option<RoomDetail>, AdminError> {
    let code = code.to_ascii_uppercase();
    if let Some(store) = &channels.store {
        let room = store
            .room_async(&code)
            .await
            .map_err(|_| AdminError::Internal)?;
        return Ok(room.as_ref().map(room_detail));
    }
    channels.admin_queue.get_room(channels, &code).await
}

pub async fn api_list(
    State(state): State<crate::server::AppState>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let Some(config) = state.admin.as_ref() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !config.authorize(&headers).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match list_rooms(&state.channels).await {
        Ok(rooms) => Json(rooms).into_response(),
        Err(AdminError::Timeout) => StatusCode::GATEWAY_TIMEOUT.into_response(),
        Err(AdminError::Internal) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

pub async fn api_room(
    State(state): State<crate::server::AppState>,
    Path(code): Path<String>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let Some(config) = state.admin.as_ref() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !config.authorize(&headers).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match get_room(&state.channels, &code).await {
        Ok(Some(detail)) => Json(detail).into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(AdminError::Timeout) => StatusCode::GATEWAY_TIMEOUT.into_response(),
        Err(AdminError::Internal) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

pub async fn admin_css(State(state): State<crate::server::AppState>) -> impl IntoResponse {
    serve_static(&state, "admin.css", "text/css; charset=utf-8").await
}

pub async fn admin_js(State(state): State<crate::server::AppState>) -> impl IntoResponse {
    serve_static(&state, "admin.js", "application/javascript; charset=utf-8").await
}

async fn serve_static(
    state: &crate::server::AppState,
    name: &str,
    content_type: &'static str,
) -> Response {
    let path = state.web_dir.join(name);
    match tokio::fs::read(&path).await {
        Ok(bytes) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, content_type)
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::from(bytes))
            .unwrap_or_else(|_| Response::new(Body::empty())),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

pub async fn admin_page(
    State(state): State<crate::server::AppState>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let Some(config) = state.admin.as_ref() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !config.authorize(&headers).await {
        return (
            StatusCode::UNAUTHORIZED,
            Html(
                "<!doctype html><title>Admin</title><p>Sign in with Cloudflare Access to view the Bones admin.</p>"
                    .to_string(),
            ),
        )
            .into_response();
    }
    let ver = crate::server::asset_ver_pub(&state.web_dir);
    let admin_config = serde_json::json!({ "timeZone": config.display_timezone }).to_string();
    let page = std::fs::read_to_string(state.web_dir.join("admin.html"))
        .unwrap_or_else(|_| "<p>admin.html missing</p>".into())
        .replace("__BONES_ADMIN_CONFIG__", &admin_config)
        .replace(
            "href=\"/admin/static/admin.css\"",
            &format!("href=\"/admin/static/admin.css?v={ver}\""),
        )
        .replace(
            "src=\"/admin/static/admin.js\"",
            &format!("src=\"/admin/static/admin.js?v={ver}\""),
        );
    let mut resp_headers = HeaderMap::new();
    resp_headers.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    (resp_headers, Html(page)).into_response()
}

#[cfg(test)]
mod tests;
