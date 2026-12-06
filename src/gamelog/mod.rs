use crate::protocol::{GameLogPublic, log_path as protocol_log_path};
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use serde::Deserialize;
use std::time::Duration;
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::server::AppState;

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug)]
pub struct LogLookup {
    pub code: String,
    pub token: Uuid,
    pub reply: oneshot::Sender<Option<GameLogPublic>>,
}

pub fn log_path(code: &str, token: Uuid) -> String {
    protocol_log_path(code, token)
}

pub fn log_url(headers: &HeaderMap, code: &str, token: Uuid) -> String {
    let path = log_path(code, token);
    request_origin(headers)
        .map(|origin| format!("{origin}{path}"))
        .unwrap_or(path)
}

pub fn log_url_from_path(headers: &HeaderMap, path: &str) -> Option<String> {
    let path = path.trim();
    if !is_safe_log_path(path) {
        return None;
    }
    request_origin(headers).map(|origin| format!("{origin}{path}"))
}

pub(crate) fn is_safe_log_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/games/") else {
        return false;
    };
    let Some((code, token)) = rest.split_once("/log/") else {
        return false;
    };
    if code.is_empty() || code.len() > 12 || !code.chars().all(|c| c.is_ascii_alphanumeric()) {
        return false;
    }
    Uuid::parse_str(token).is_ok()
}

fn request_origin(headers: &HeaderMap) -> Option<String> {
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.is_empty())?;
    let scheme = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.split(',').next().unwrap_or(s).trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("https");
    Some(format!("{scheme}://{host}"))
}

#[derive(Debug, Default, Deserialize)]
pub struct LogQuery {
    #[serde(default)]
    pub format: String,
}

pub async fn handle(
    State(state): State<AppState>,
    Path((code, token)): Path<(String, String)>,
    Query(query): Query<LogQuery>,
    headers: HeaderMap,
) -> Response {
    let code = code.trim().to_uppercase();
    let Ok(token) = Uuid::parse_str(token.trim()) else {
        return gone_response(&query, &headers);
    };

    let log = match fetch_log(&state, &code, token).await {
        Some(log) if log.code.eq_ignore_ascii_case(&code) => log,
        _ => return gone_response(&query, &headers),
    };

    let want_json = query.format.eq_ignore_ascii_case("json")
        || headers
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|a| a.contains("application/json") && !a.contains("text/html"));

    if want_json {
        return (StatusCode::OK, Json(log)).into_response();
    }
    let json_href = format!(
        "/games/{}/log/{}?format=json",
        log.code.to_uppercase(),
        token
    );
    Html(render_html(&log, &json_href)).into_response()
}

async fn fetch_log(state: &AppState, code: &str, token: Uuid) -> Option<GameLogPublic> {
    if let Some(store) = &state.channels.store {
        match store.room_async(code).await {
            Ok(Some(room)) if room.log_token == token => return Some(room.public_log()),
            Ok(Some(_)) => return None,
            Ok(None) => {}
            Err(err) => tracing::warn!("game log valkey read: {err}"),
        }
    }
    memory_log(state, code, token).await
}

async fn memory_log(state: &AppState, code: &str, token: Uuid) -> Option<GameLogPublic> {
    let (reply_tx, reply_rx) = oneshot::channel();
    {
        let mut q = state.channels.log_lookups.lock().expect("log_lookups");
        q.push(LogLookup {
            code: code.to_string(),
            token,
            reply: reply_tx,
        });
    }
    state.channels.notify_bevy();
    match tokio::time::timeout(LOOKUP_TIMEOUT, reply_rx).await {
        Ok(Ok(log)) => log,
        _ => None,
    }
}

fn gone_response(query: &LogQuery, headers: &HeaderMap) -> Response {
    let want_json = query.format.eq_ignore_ascii_case("json")
        || headers
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|a| a.contains("application/json"));
    let msg = "Game log no longer available";
    if want_json {
        (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": msg })),
        )
            .into_response()
    } else {
        (StatusCode::NOT_FOUND, Html(gone_html(msg))).into_response()
    }
}

pub(crate) fn gone_html(message: &str) -> String {
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Bones — game log</title>
<style>
body {{ font-family: system-ui, sans-serif; margin: 2rem; color: #1a1a1a; }}
h1 {{ font-size: 1.25rem; }}
</style>
</head>
<body>
<h1>Game log</h1>
<p>{message}</p>
<p><a href="/">Back to Bones</a></p>
</body>
</html>"#
    )
}

fn render_html(log: &GameLogPublic, json_href: &str) -> String {
    let json_url = json_href;
    let title = format!("Bones — {} game log", log.mode.label());
    let settings = format!(
        "{} · board {} · limit {}",
        log.mode.label(),
        log.board_threshold,
        log.win_score
    );
    let players: String = log
        .players
        .iter()
        .map(|p| {
            let mut tags = Vec::new();
            if p.is_bot {
                tags.push("bot");
            }
            if p.forfeited {
                tags.push("out");
            }
            let board = if p.on_board { "on" } else { "off" };
            let tag = if tags.is_empty() {
                String::new()
            } else {
                format!(" ({})", tags.join(" "))
            };
            format!(
                "<li>{} — {} {}{}</li>",
                html_escape(&p.name),
                p.score,
                board,
                html_escape(&tag)
            )
        })
        .collect();
    let events: String = log
        .events
        .iter()
        .map(|e| {
            let mut parts = vec![format!("#{}", e.seq), kind_label(e.kind).to_string()];
            if !e.player.is_empty() {
                parts.push(html_escape(&e.player));
            }
            if !e.dice.is_empty() {
                parts.push(format!(
                    "dice {}",
                    e.dice
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(" ")
                ));
            }
            if !e.dice_before.is_empty() {
                parts.push(format!(
                    "from {}",
                    e.dice_before
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(" ")
                ));
            }
            if let Some(p) = e.points {
                parts.push(format!("+{p}"));
            }
            if let Some(t) = e.total {
                parts.push(format!("→ {t}"));
            }
            if !e.note.is_empty() {
                parts.push(html_escape(&e.note));
            }
            format!("<li>{}</li>", parts.join(" · "))
        })
        .collect();
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title}</title>
<style>
body {{ font-family: system-ui, sans-serif; margin: 1.5rem; color: #1a1a1a; max-width: 52rem; }}
h1 {{ font-size: 1.35rem; margin-bottom: 0.25rem; }}
.meta {{ color: #555; margin-bottom: 1rem; }}
ul {{ padding-left: 1.25rem; }}
li {{ margin: 0.35rem 0; }}
.actions {{ margin: 1rem 0 1.5rem; }}
a {{ color: #0b5; }}
</style>
</head>
<body>
<h1>Room {code}</h1>
<p class="meta">{settings} · phase {phase}</p>
<div class="actions"><a href="{json_url}">Download JSON</a> · <a href="/">Back to Bones</a></div>
<h2>Players</h2>
<ul>{players}</ul>
<h2>Event log ({count})</h2>
<ol>{events}</ol>
</body>
</html>"#,
        title = html_escape(&title),
        code = html_escape(&log.code),
        settings = html_escape(&settings),
        phase = html_escape(&format!("{:?}", log.phase).to_lowercase()),
        players = players,
        events = events,
        count = log.events.len(),
        json_url = html_escape(json_url),
    )
}

pub(crate) fn kind_label(kind: crate::protocol::GameLogKind) -> &'static str {
    use crate::protocol::GameLogKind::*;
    match kind {
        GameStarted => "start",
        NewRound => "round",
        Roll => "roll",
        Mulligan => "mulligan",
        Keep => "keep",
        HotDice => "hot",
        OnBoard => "on board",
        Bank => "bank",
        StealOffer => "steal?",
        Steal => "steal",
        StealDecline => "pass steal",
        Bust => "bust",
        Win => "win",
        Forfeit => "forfeit",
        EndGame => "end",
    }
}

pub(crate) fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests;
