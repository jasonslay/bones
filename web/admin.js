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

function formatDice(dice) {
  if (!dice?.length) return "";
  return `[${dice.join(" ")}]`;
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
  const items = entries
    .map((e) => {
      const summary = logEntryDescription(e);
      if (summary) {
        return `<li><span class="muted">#${e.seq}</span> <span class="log-kind">${formatKind(e.kind)}</span> ${summary}</li>`;
      }
      const bits = [
        `<span class="log-kind">${formatKind(e.kind)}</span>`,
        `<strong>${escapeHtml(e.player || "")}</strong>`,
      ];
      if (e.dice_before?.length) bits.push(`discarded <span class="dice">${formatDice(e.dice_before)}</span>`);
      if (e.dice?.length) bits.push(`<span class="dice">${formatDice(e.dice)}</span>`);
      if (e.points != null) bits.push(`+${e.points}`);
      if (e.total != null) bits.push(`total ${e.total}`);
      if (e.note) bits.push(`<em>${escapeHtml(e.note)}</em>`);
      return `<li><span class="muted">#${e.seq}</span> ${bits.join(" ")}</li>`;
    })
    .join("");
  return `<ul id="admin-room-log" class="log-list">${items}</ul>`;
}

const LOG_SCROLL_BOTTOM_PX = 28;

function readLogScrollState() {
  const list = $("admin-room-log");
  if (!list) return null;
  const { scrollTop, scrollHeight, clientHeight } = list;
  const atBottom = scrollHeight - scrollTop - clientHeight <= LOG_SCROLL_BOTTOM_PX;
  return { scrollTop, atBottom };
}

function restoreLogScrollState(state) {
  if (!state) return;
  const list = $("admin-room-log");
  if (!list) return;
  requestAnimationFrame(() => {
    if (state.atBottom) list.scrollTop = list.scrollHeight;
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