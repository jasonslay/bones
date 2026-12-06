use crate::server::AppState;
use axum::Json;
use axum::extract::State;
use axum::extract::connect_info::ConnectInfo;
use axum::http::{HeaderMap, StatusCode, header};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PUSHOVER_URL: &str = "https://api.pushover.net/1/messages.json";
const MIN_LEN: usize = 8;
const MAX_LEN: usize = 1000;
const COOLDOWN: Duration = Duration::from_secs(60);
const PUSHOVER_MAX: usize = 1024;
const USER_MAX: usize = 400;

#[derive(Clone)]
pub struct Pushover {
    token: String,
    user: String,
    http: reqwest::Client,
    limiter: Arc<Mutex<HashMap<String, Instant>>>,
}

impl Pushover {
    pub fn from_env() -> Option<Self> {
        let token = match env_nonempty("PUSHOVER_API_TOKEN") {
            Some(value) => value,
            None => {
                tracing::warn!("bug reports disabled: PUSHOVER_API_TOKEN unset or empty");
                return None;
            }
        };
        let user = match env_nonempty("PUSHOVER_USER_KEY") {
            Some(value) => value,
            None => {
                tracing::warn!("bug reports disabled: PUSHOVER_USER_KEY unset or empty");
                return None;
            }
        };
        let http = match build_http_client() {
            Ok(client) => client,
            Err(err) => {
                tracing::warn!("bug reports disabled: pushover HTTP client: {err}");
                return None;
            }
        };
        Some(Self {
            token,
            user,
            http,
            limiter: Arc::new(Mutex::new(HashMap::new())),
        })
    }
}

fn env_nonempty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub(crate) fn build_http_client() -> Result<reqwest::Client, reqwest::Error> {
    let roots: Vec<reqwest::Certificate> = webpki_root_certs::TLS_SERVER_ROOT_CERTS
        .iter()
        .map(|cert| reqwest::Certificate::from_der(cert.as_ref()))
        .collect::<Result<Vec<_>, _>>()?;
    reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .tls_certs_only(roots)
        .build()
}

#[derive(Debug, Deserialize)]
pub struct ReportRequest {
    pub message: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub phase: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub snapshot: Option<ReportSnapshot>,
    /// Read-only game log URL path, e.g. `/games/ABC12/log/<uuid>`.
    #[serde(default)]
    pub game_log_path: String,
}

#[derive(Debug, Default, Deserialize)]
pub struct ReportSnapshot {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub phase: String,
    #[serde(default)]
    pub mode: String,
    pub board_threshold: Option<u32>,
    pub win_score: Option<u32>,
    pub idle_timeout_secs: Option<u64>,
    #[serde(default)]
    pub players: Vec<ReportPlayer>,
    #[serde(default)]
    pub dice: Vec<u8>,
    #[serde(default)]
    pub selected: Vec<usize>,
    #[serde(default)]
    pub turn_points: u32,
    #[serde(default)]
    pub awaiting_keep: bool,
    #[serde(default)]
    pub bust: bool,
    #[serde(default)]
    pub mulligan: bool,
    #[serde(default)]
    pub steal_available: bool,
    #[serde(default)]
    pub you_can_act: bool,
    pub pending_bank: Option<ReportPendingBank>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub history: Vec<String>,
    #[serde(default)]
    pub winner: String,
    #[serde(default)]
    pub reconnecting: bool,
    #[serde(default)]
    pub game_log_path: String,
}

#[derive(Debug, Default, Deserialize)]
pub struct ReportPlayer {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub score: u32,
    #[serde(default)]
    pub on_board: bool,
    #[serde(default)]
    pub connected: bool,
    #[serde(default)]
    pub forfeited: bool,
    #[serde(default)]
    pub you: bool,
    #[serde(default)]
    pub host: bool,
    #[serde(default)]
    pub current: bool,
    #[serde(default)]
    pub bot: bool,
}

#[derive(Debug, Default, Deserialize)]
pub struct ReportPendingBank {
    #[serde(default)]
    pub points: u32,
    #[serde(default)]
    pub leftover: usize,
    #[serde(default)]
    pub name: String,
}

pub fn sanitize_message(raw: &str) -> Result<String, &'static str> {
    let cleaned: String = raw
        .chars()
        .filter(|c| *c == '\n' || *c == '\t' || !c.is_control())
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.chars().count() < MIN_LEN {
        return Err("Say a bit more — at least a short sentence.");
    }
    if trimmed.chars().count() > MAX_LEN {
        return Err("Keep it under 1,000 characters.");
    }
    Ok(trimmed.to_string())
}

fn clip(s: &str, max: usize) -> String {
    s.trim().chars().take(max).collect()
}

fn idle_label(secs: Option<u64>) -> String {
    match secs {
        None => "idle off".into(),
        Some(s) if s.is_multiple_of(60) => {
            let mins = s / 60;
            if mins == 1 {
                "idle 1m".into()
            } else {
                format!("idle {mins}m")
            }
        }
        Some(s) => format!("idle {s}s"),
    }
}

fn format_player(p: &ReportPlayer) -> String {
    let name = clip(&p.name, 20);
    let mut tags = Vec::new();
    if p.you {
        tags.push("you");
    }
    if p.host {
        tags.push("host");
    }
    if p.current {
        tags.push("turn");
    }
    if p.bot {
        tags.push("bot");
    }
    if p.forfeited {
        tags.push("out");
    } else if !p.bot && !p.connected {
        tags.push("away");
    }
    let board = if p.on_board { "on" } else { "off" };
    if tags.is_empty() {
        format!("{name} {} {board}", p.score)
    } else {
        format!("{name} {} {board} ({})", p.score, tags.join(" "))
    }
}

fn format_snapshot(snap: &ReportSnapshot) -> String {
    let mode = match snap.mode.as_str() {
        "farkle" => "Farkle",
        "bones" => "Bones",
        other if !other.is_empty() => other,
        _ => "",
    };
    if mode.is_empty()
        && snap.players.is_empty()
        && snap.dice.is_empty()
        && snap.status.is_empty()
        && snap.history.is_empty()
    {
        return String::new();
    }

    let mut lines = Vec::new();
    let mut settings = Vec::new();
    if !mode.is_empty() {
        settings.push(mode.to_string());
    }
    if let Some(n) = snap.board_threshold {
        settings.push(format!("board {n}"));
    }
    if let Some(n) = snap.win_score {
        settings.push(format!("limit {n}"));
    }
    settings.push(idle_label(snap.idle_timeout_secs));
    if snap.reconnecting {
        settings.push("reconnecting".into());
    }
    if !settings.is_empty() {
        lines.push(settings.join(" · "));
    }
    if !snap.players.is_empty() {
        lines.push(
            snap.players
                .iter()
                .map(format_player)
                .collect::<Vec<_>>()
                .join("; "),
        );
    }
    let mut table = Vec::new();
    if !snap.dice.is_empty() {
        table.push(format!(
            "dice {}",
            snap.dice
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(" ")
        ));
    }
    if !snap.selected.is_empty() {
        table.push(format!(
            "sel {}",
            snap.selected
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(",")
        ));
    }
    if snap.turn_points > 0 {
        table.push(format!("turn {}", snap.turn_points));
    }
    if snap.bust {
        table.push("bust".into());
    }
    if snap.mulligan {
        table.push("mulligan".into());
    }
    if snap.awaiting_keep {
        table.push("keep".into());
    }
    if snap.you_can_act {
        table.push("can act".into());
    }
    if snap.steal_available {
        table.push("steal open".into());
    }
    if !table.is_empty() {
        lines.push(table.join(" · "));
    }
    if let Some(bank) = &snap.pending_bank {
        let who = clip(&bank.name, 20);
        let mut line = format!("pending {} leftover {}", bank.points, bank.leftover);
        if !who.is_empty() {
            line.push_str(" (");
            line.push_str(&who);
            line.push(')');
        }
        lines.push(line);
    }
    let winner = clip(&snap.winner, 20);
    if !winner.is_empty() {
        lines.push(format!("winner {winner}"));
    }
    let status = clip(&snap.status, 160);
    if !status.is_empty() {
        lines.push(format!("now {status}"));
    }
    let mut history: Vec<String> = snap
        .history
        .iter()
        .rev()
        .take(8)
        .map(|line| clip(line, 100))
        .filter(|line| !line.is_empty() && *line != status)
        .collect();
    history.reverse();
    if !history.is_empty() {
        lines.push("recent:".into());
        for line in history {
            lines.push(format!("- {line}"));
        }
    }
    lines.join("\n")
}

fn assemble_body(
    user: &str,
    name: &str,
    code: &str,
    phase: &str,
    url: &str,
    game_log_url: &str,
    snapshot: Option<&ReportSnapshot>,
) -> String {
    let user = clip(user, USER_MAX);
    let mut header = String::from("— ");
    header.push_str(if name.is_empty() { "someone" } else { name });
    if !code.is_empty() {
        header.push_str(" · room ");
        header.push_str(code);
    }
    if !phase.is_empty() {
        header.push_str(" · ");
        header.push_str(phase);
    }
    if !url.is_empty() {
        header.push('\n');
        header.push_str(url);
    }
    if !game_log_url.is_empty() {
        header.push_str("\ngame log: ");
        header.push_str(game_log_url);
    }
    let mut body = user;
    body.push_str("\n\n");
    body.push_str(&header);
    if let Some(snap) = snapshot {
        let formatted = format_snapshot(snap);
        let used = body.chars().count() + 2;
        let budget = PUSHOVER_MAX.saturating_sub(used);
        let formatted = clip(&formatted, budget);
        if !formatted.is_empty() {
            body.push_str("\n\n");
            body.push_str(&formatted);
        }
    }
    clip(&body, PUSHOVER_MAX)
}

pub fn client_ip(headers: &HeaderMap, addr: SocketAddr) -> String {
    headers
        .get("cf-connecting-ip")
        .or_else(|| headers.get("x-real-ip"))
        .and_then(|v| v.to_str().ok())
        .map(|s| s.split(',').next().unwrap_or(s).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| addr.ip().to_string())
}

fn allow(limiter: &Mutex<HashMap<String, Instant>>, ip: &str) -> bool {
    let now = Instant::now();
    let mut map = limiter.lock().expect("limiter");
    map.retain(|_, at| now.saturating_duration_since(*at) < Duration::from_secs(3600));
    if let Some(prev) = map.get(ip)
        && now.saturating_duration_since(*prev) < COOLDOWN
    {
        return false;
    }
    map.insert(ip.to_string(), now);
    true
}

#[derive(Serialize)]
struct PushoverPayload<'a> {
    token: &'a str,
    user: &'a str,
    title: &'a str,
    message: String,
}

pub async fn handle(
    State(state): State<AppState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<ReportRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let Some(pushover) = state.pushover.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({
                "error": "Bug reports are not configured on this server."
            })),
        );
    };
    let message = match sanitize_message(&body.message) {
        Ok(m) => m,
        Err(err) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": err })),
            );
        }
    };
    let ip = client_ip(&headers, addr);
    if !allow(&pushover.limiter, &ip) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!({
                "error": "Hang on — try again in a minute."
            })),
        );
    }

    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let name = clip(&body.name, 40);
    let mut code = clip(&body.code, 12).to_uppercase();
    let mut phase = clip(&body.phase, 24);
    if let Some(snap) = body.snapshot.as_ref() {
        if code.is_empty() {
            code = clip(&snap.code, 12).to_uppercase();
        }
        if phase.is_empty() {
            phase = clip(&snap.phase, 24);
        }
    }
    let page = clip(&body.url, 200);
    let mut game_log_path = clip(&body.game_log_path, 120);
    if game_log_path.is_empty()
        && let Some(snap) = body.snapshot.as_ref()
    {
        game_log_path = clip(&snap.game_log_path, 120);
    }
    let game_log_url =
        crate::gamelog::log_url_from_path(&headers, &game_log_path).unwrap_or_default();
    tracing::info!(%code, %phase, %ip, ua, "bug report");
    let full = assemble_body(
        &message,
        &name,
        &code,
        &phase,
        &page,
        &game_log_url,
        body.snapshot.as_ref(),
    );

    let payload = PushoverPayload {
        token: &pushover.token,
        user: &pushover.user,
        title: "Bones bug",
        message: full,
    };
    match pushover.http.post(PUSHOVER_URL).json(&payload).send().await {
        Ok(resp) if resp.status().is_success() => {
            (StatusCode::OK, Json(serde_json::json!({ "ok": true })))
        }
        Ok(resp) => {
            tracing::error!("pushover rejected report: {}", resp.status());
            (
                StatusCode::BAD_GATEWAY,
                Json(serde_json::json!({ "error": "Could not send the report." })),
            )
        }
        Err(err) => {
            tracing::error!("pushover request failed: {err}");
            (
                StatusCode::BAD_GATEWAY,
                Json(serde_json::json!({ "error": "Could not send the report." })),
            )
        }
    }
}

#[cfg(test)]
mod tests;
