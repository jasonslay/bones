const $ = (id) => document.getElementById(id);

function adminConfig() {
  try {
    const el = document.getElementById("bones-admin-config");
    return el ? JSON.parse(el.textContent) : {};
  } catch {
    return {};
  }
}

function adminTimeZone() {
  const tz = adminConfig().timeZone;
  if (!tz || typeof tz !== "string") return "UTC";
  try {
    new Intl.DateTimeFormat("en-GB", { timeZone: tz });
    return tz;
  } catch {
    return "UTC";
  }
}

function formatAdminTime(date = new Date()) {
  return date.toLocaleTimeString("en-GB", {
    timeZone: adminTimeZone(),
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hour12: false,
    timeZoneName: "short",
  });
}

async function api(path) {
  const res = await fetch(path, { credentials: "same-origin" });
  if (res.status === 401) throw new Error("unauthorized");
  if (!res.ok) throw new Error(`${res.status} ${res.statusText}`);
  return res.json();
}

function formatKind(kind) {
  return String(kind || "")
    .replace(/_/g, " ")
    .replace(/\b\w/g, (c) => c.toUpperCase());
}

const PIP_XY = {
  1: [[50, 50]],
  2: [
    [28, 28],
    [72, 72],
  ],
  3: [
    [28, 28],
    [50, 50],
    [72, 72],
  ],
  4: [
    [28, 28],
    [72, 28],
    [28, 72],
    [72, 72],
  ],
  5: [
    [28, 28],
    [72, 28],
    [50, 50],
    [28, 72],
    [72, 72],
  ],
  6: [
    [28, 28],
    [72, 28],
    [28, 50],
    [72, 50],
    [28, 72],
    [72, 72],
  ],
};

function dieFaceMarkup(face) {
  const f = Number(face);
  const pips = PIP_XY[f];
  if (!pips) return "";
  const circles = pips
    .map(([x, y]) => `<circle cx="${x}" cy="${y}" r="11"/>`)
    .join("");
  return `<span class="log-die"><svg viewBox="0 0 100 100" aria-hidden="true" focusable="false">${circles}</svg></span>`;
}

function formatDiceFaces(dice) {
  if (!dice?.length) return "";
  const faces = dice.map((d) => dieFaceMarkup(d)).join("");
  return faces ? `<span class="log-dice">${faces}</span>` : "";
}

function formatDiceRow(diceBefore, dice) {
  const before = diceBefore?.length ? formatDiceFaces(diceBefore) : "";
  const after = dice?.length ? formatDiceFaces(dice) : "";
  if (!before && !after) return "";
  const arrow = before && after ? '<span class="log-arrow">→</span>' : "";
  const label = before && !after ? '<span class="log-muted">discarded</span> ' : "";
  return `<div class="log-dice-row">${label}${before}${arrow}${after}</div>`;
}

function logEntryDescription(e) {
  const name = escapeHtml(e.player || "");
  switch (e.kind) {
    case "game_started":
      return `${name} starts the game`;
    case "new_round":
      return `New round — ${name} opens the lap`;
    default:
      return null;
  }
}

function renderLog(entries) {
  if (!entries?.length) {
    return "<p class='muted'>No log entries yet.</p>";
  }
  const ordered = [...entries].sort((a, b) => Number(b.seq || 0) - Number(a.seq || 0));
  const items = ordered
    .map((e) => {
      const diceRow = formatDiceRow(e.dice_before, e.dice);
      const summary = logEntryDescription(e);
      if (summary) {
        return `<li class="log-entry"><div><span class="muted">#${e.seq}</span> <span class="log-kind">${formatKind(e.kind)}</span> ${summary}</div>${diceRow}</li>`;
      }
      const bits = [
        `<span class="log-kind">${formatKind(e.kind)}</span>`,
        `<strong>${escapeHtml(e.player || "")}</strong>`,
      ];
      if (e.points != null) bits.push(`+${e.points}`);
      if (e.total != null) bits.push(`→ ${e.total}`);
      if (e.note) bits.push(`<em>${escapeHtml(e.note)}</em>`);
      return `<li class="log-entry"><div><span class="muted">#${e.seq}</span> ${bits.join(" ")}</div>${diceRow}</li>`;
    })
    .join("");
  return `<ul id="admin-room-log" class="log-list">${items}</ul>`;
}

const LOG_SCROLL_TOP_PX = 28;

function readLogScrollState() {
  const list = $("admin-room-log");
  if (!list) return null;
  const { scrollTop } = list;
  const atTop = scrollTop <= LOG_SCROLL_TOP_PX;
  return { scrollTop, atTop };
}

function restoreLogScrollState(state) {
  if (!state) return;
  const list = $("admin-room-log");
  if (!list) return;
  requestAnimationFrame(() => {
    if (state.atTop) list.scrollTop = 0;
    else list.scrollTop = state.scrollTop;
  });
}

/** Room detail JSON flattens summary fields at the top level (see RoomDetail in Rust). */
function roomDetailMeta(d) {
  const s = d?.summary;
  return {
    code: d?.code ?? s?.code ?? "",
    phase: String(d?.phase ?? s?.phase ?? ""),
    mode: String(d?.mode ?? s?.mode ?? ""),
    status: d?.message || d?.status || s?.status || "",
  };
}

function escapeHtml(s) {
  return String(s)
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

let selectedCode = null;
let rooms = [];

function renderRooms() {
  const body = $("rooms-body");
  const empty = $("rooms-empty");
  body.innerHTML = "";
  if (!rooms.length) {
    empty.classList.remove("hidden");
    return;
  }
  empty.classList.add("hidden");
  for (const r of rooms) {
    const tr = document.createElement("tr");
    if (r.code === selectedCode) tr.classList.add("selected");
    tr.innerHTML = `
      <td><code>${escapeHtml(r.code)}</code></td>
      <td class="phase">${escapeHtml(r.phase)}</td>
      <td>${escapeHtml(r.mode)}</td>
      <td>${r.connected}/${r.players}</td>
      <td>${r.log_entries}</td>`;
    tr.addEventListener("click", () => selectRoom(r.code));
    body.appendChild(tr);
  }
}

async function selectRoom(code, { preserveScroll = false } = {}) {
  const sameRoom = preserveScroll && code === selectedCode;
  const scrollState = sameRoom ? readLogScrollState() : null;
  selectedCode = code;
  renderRooms();
  $("detail-hint").classList.add("hidden");
  const el = $("detail");
  el.classList.remove("hidden");
  if (!sameRoom) el.innerHTML = "<p class='muted'>Loading…</p>";
  try {
    const d = await api(`/admin/api/rooms/${encodeURIComponent(code)}`);
    const meta = roomDetailMeta(d);
    const players = (Array.isArray(d.players) ? d.players : [])
      .map(
        (p) =>
          `<li>${escapeHtml(p.name)} — ${p.score}${p.on_board ? " on" : " off"}${p.host ? " host" : ""}${p.is_bot ? " bot" : ""}${!p.connected ? " away" : ""}${p.forfeited ? " out" : ""}</li>`,
      )
      .join("");
    el.innerHTML = `
      <p class="detail-meta"><code>${escapeHtml(meta.code)}</code> · ${escapeHtml(meta.phase)} · ${escapeHtml(meta.mode)}<br/>
      ${escapeHtml(meta.status)}</p>
      <ul class="players-list">${players}</ul>
      <h3>Play log</h3>
      ${renderLog(d.event_log)}`;
    restoreLogScrollState(scrollState);
  } catch (err) {
    el.innerHTML = `<p class="muted">Failed to load: ${escapeHtml(err.message)}</p>`;
  }
}

async function refresh() {
  $("status").textContent = "Refreshing…";
  try {
    rooms = await api("/admin/api/rooms");
    renderRooms();
    if (selectedCode && rooms.some((r) => r.code === selectedCode)) {
      await selectRoom(selectedCode, { preserveScroll: true });
    } else {
      selectedCode = null;
      $("detail").classList.add("hidden");
      $("detail-hint").classList.remove("hidden");
    }
    $("status").textContent = `Updated ${formatAdminTime()}`;
  } catch (err) {
    $("status").textContent =
      err.message === "unauthorized"
        ? "Cloudflare Access required"
        : "Refresh failed";
  }
}

$("refresh").addEventListener("click", () => refresh());
let timer = null;
function syncAuto() {
  clearInterval(timer);
  timer = null;
  if ($("auto-refresh").checked) {
    timer = setInterval(refresh, 5000);
  }
}
$("auto-refresh").addEventListener("change", syncAuto);

refresh();
syncAuto();