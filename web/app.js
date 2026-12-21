import {
  canKeepDie,
  ofAKindWinLabel,
  scoreHeld,
  selectionPlayable as heldPlayableUnderCap,
} from "/scoring.js?v=0";

const PIP_XY = {
  1: [[50, 50]],
  2: [[28, 28], [72, 72]],
  3: [[28, 28], [50, 50], [72, 72]],
  4: [[28, 28], [72, 28], [28, 72], [72, 72]],
  5: [[28, 28], [72, 28], [50, 50], [28, 72], [72, 72]],
  6: [[28, 28], [72, 28], [28, 50], [72, 50], [28, 72], [72, 72]],
};

function dieFaceSvg(face) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("viewBox", "0 0 100 100");
  svg.setAttribute("width", "100");
  svg.setAttribute("height", "100");
  svg.setAttribute("preserveAspectRatio", "xMidYMid meet");
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("focusable", "false");
  for (const [x, y] of PIP_XY[face] || []) {
    const c = document.createElementNS("http://www.w3.org/2000/svg", "circle");
    c.setAttribute("cx", String(x));
    c.setAttribute("cy", String(y));
    c.setAttribute("r", "11");
    svg.appendChild(c);
  }
  return svg;
}

const MAX_PLAYERS = 8;

const state = {
  ws: null,
  playerId: null,
  playerName: localStorage.getItem("bones-name") || "",
  seatKey: null,
  game: null,
  boundCode: null,
  selected: new Set(),
  reconnecting: false,
  /** True after Create/Join until we render table state (avoids dropping early `state`). */
  pendingTable: false,
  /** Ignore stale `joined` from auto-rejoin while opening a new table via Create. */
  awaitingGameCreated: false,
  reportLog: [],
  lastReportSnapshot: null,
};

const $ = (id) => document.getElementById(id);

function makeUuid() {
  if (globalThis.crypto?.randomUUID) {
    try {
      return crypto.randomUUID();
    } catch {
      /* insecure http origins */
    }
  }
  const bytes = new Uint8Array(16);
  if (globalThis.crypto?.getRandomValues) crypto.getRandomValues(bytes);
  else for (let i = 0; i < 16; i++) bytes[i] = (Math.random() * 256) | 0;
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  const hex = [...bytes].map((b) => b.toString(16).padStart(2, "0")).join("");
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

function seatKey() {
  if (state.seatKey) return state.seatKey;
  let key = localStorage.getItem("bones-seat");
  if (!key) {
    key = makeUuid();
    localStorage.setItem("bones-seat", key);
  }
  state.seatKey = key;
  return key;
}

function rotateSeatKey() {
  const key = makeUuid();
  localStorage.setItem("bones-seat", key);
  state.seatKey = key;
  return key;
}

function toast(msg) {
  const el = $("toast");
  el.textContent = msg;
  el.classList.remove("hidden");
  clearTimeout(toast._t);
  toast._t = setTimeout(() => el.classList.add("hidden"), 3200);
}

async function copyText(text) {
  if (navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      /* http LAN */
    }
  }
  const ta = document.createElement("textarea");
  ta.value = text;
  ta.setAttribute("readonly", "");
  ta.style.cssText = "position:fixed;left:-9999px;top:0";
  document.body.appendChild(ta);
  ta.focus();
  ta.select();
  ta.setSelectionRange(0, text.length);
  let ok = false;
  try {
    ok = document.execCommand("copy");
  } catch {
    ok = false;
  }
  ta.remove();
  return ok;
}

/** Always `/g/{CODE}` — never origin alone. */
function inviteUrlFor(code) {
  if (!code) return "";
  return `${location.origin}/g/${encodeURIComponent(String(code).toUpperCase())}`;
}

function applyInvite(code, invitePath) {
  if (!code) return;
  const path = invitePath && invitePath.startsWith("/g/")
    ? invitePath
    : `/g/${String(code).toUpperCase()}`;
  const url = `${location.origin}${path}`;
  history.replaceState(null, "", path);
  const input = $("invite-url");
  if (input) input.value = url;
  const room = $("room-code");
  if (room) room.textContent = String(code).toUpperCase();
  renderInviteQr(url);
}

function renderInviteQr(url) {
  const frame = $("invite-qr");
  const renderSVG = window.renderInviteQrSvg;
  if (!frame || typeof renderSVG !== "function" || frame.dataset.url === url) return;
  frame.dataset.url = url;
  let svgMarkup;
  try {
    svgMarkup = renderSVG(url, {
    ecc: "M",
    border: 2,
    pixelSize: 4,
    whiteColor: "#f3ead7",
    blackColor: "#1a1410",
    });
  } catch (err) {
    console.error(err);
    return;
  }
  frame.innerHTML = svgMarkup;
  const svg = frame.querySelector("svg");
  if (svg) {
    svg.setAttribute("aria-hidden", "true");
    svg.setAttribute("focusable", "false");
  }
  const large = $("invite-qr-large");
  if (large) large.innerHTML = frame.innerHTML;
}

function pathCode() {
  const fromPath = location.pathname.match(/^\/g\/([A-Za-z0-9]+)/i);
  if (fromPath) return fromPath[1].toUpperCase();
  const fromQuery = new URLSearchParams(location.search).get("code");
  return fromQuery ? fromQuery.trim().toUpperCase() : "";
}

function storedRoomCode() {
  return (localStorage.getItem("bones-room") || "").trim().toUpperCase();
}

/** Invite URL wins; otherwise the last table this phone was sitting at. */
function lastRoomCode() {
  return pathCode() || storedRoomCode();
}

function rememberRoom(code) {
  if (!code) return;
  localStorage.setItem("bones-room", String(code).toUpperCase());
}

function forgetRoom() {
  localStorage.removeItem("bones-room");
}

function socketLooksAlive() {
  return (
    !!state.ws &&
    state.ws.readyState === WebSocket.OPEN &&
    !!state.playerId &&
    Date.now() - (state.lastServerAt || 0) < 35_000
  );
}

let connectEpoch = 0;

function dropSocket() {
  connectEpoch += 1;
  connecting = null;
  const ws = state.ws;
  state.ws = null;
  state.playerId = null;
  if (!ws) return;
  try {
    ws.close();
  } catch {
    /* already closed */
  }
}

function wsUrl() {
  const proto = location.protocol === "https:" ? "wss" : "ws";
  return `${proto}://${location.host}/ws`;
}

let connecting = null;
let connectingEpoch = null;
let createWatchdogTimer = null;

function clearCreateWatchdog() {
  if (createWatchdogTimer) {
    clearTimeout(createWatchdogTimer);
    createWatchdogTimer = null;
  }
}

function createWatchdogMs() {
  const fromWindow = globalThis.__BONES_CREATE_WATCHDOG_MS;
  return typeof fromWindow === "number" && fromWindow >= 500 ? fromWindow : 12_000;
}

function armCreateWatchdog() {
  clearCreateWatchdog();
  createWatchdogTimer = setTimeout(() => {
    createWatchdogTimer = null;
    if (!state.awaitingGameCreated) return;
    if (state.boundCode || state.game?.code) return;
    state.awaitingGameCreated = false;
    state.pendingTable = false;
    goHome("Could not create a game — try again");
  }, createWatchdogMs());
}

function connect() {
  if (
    state.ws?.readyState === WebSocket.OPEN &&
    state.playerId &&
    connectingEpoch === connectEpoch
  ) {
    return Promise.resolve(state.ws);
  }
  if (connecting && connectingEpoch === connectEpoch) return connecting;
  const epoch = connectEpoch;
  connectingEpoch = epoch;
  connecting = new Promise((resolve, reject) => {
    const ws = new WebSocket(wsUrl());
    state.ws = ws;
    state.playerId = null;
    let settled = false;

    const timer = setTimeout(() => {
      fail(new Error("Server did not welcome the connection"));
      try {
        ws.close();
      } catch {
        /* already closed */
      }
    }, 8_000);

    function succeed(value) {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve(value);
    }

    function fail(err) {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      reject(err);
    }

    ws.addEventListener("open", () => {
      startHeartbeat(ws);
    });
    ws.addEventListener("error", () => fail(new Error("Could not connect")));
    ws.addEventListener("message", (ev) => {
      let msg;
      try {
        msg = JSON.parse(ev.data);
      } catch (e) {
        console.error(e);
        return;
      }
      try {
        onServer(msg);
      } catch (e) {
        console.error(e);
        toast("Something went wrong updating the table — try refresh");
      }
      if (msg.type === "welcome") {
        if (connectEpoch !== epoch) return;
        succeed(ws);
      }
    });
    ws.addEventListener("close", () => {
      if (!settled) {
        fail(new Error("Disconnected"));
        return;
      }
      if (state.ws !== ws || connectEpoch !== epoch) return;
      if (lastRoomCode() || state.boundCode || state.game?.code) {
        if (!state.awaitingGameCreated) {
          scheduleReconnect("Connection lost — reclaiming your seat…");
        }
      } else {
        toast("Disconnected — refresh to rejoin");
      }
    });
  }).finally(() => {
    if (connectingEpoch === epoch) {
      connecting = null;
      connectingEpoch = null;
    }
  });
  return connecting;
}

const PING_STALE_MS = 45_000;

function startHeartbeat(ws) {
  state.lastServerAt = Date.now();
  const timer = setInterval(() => {
    if (state.ws !== ws || ws.readyState !== WebSocket.OPEN) {
      clearInterval(timer);
      return;
    }
    if (Date.now() - state.lastServerAt > PING_STALE_MS) {
      clearInterval(timer);
      ws.close();
    }
  }, 5_000);
}

async function joinLastRoom() {
  const code = (state.boundCode || state.game?.code || lastRoomCode() || "").trim().toUpperCase();
  if (!code) return false;
  const name = (state.playerName || localStorage.getItem("bones-name") || "").trim();
  if (!name) return false;
  state.playerName = name;
  applyInvite(code);
  rememberRoom(code);
  if (!socketLooksAlive()) {
    dropSocket();
    await connect();
  }
  send({ type: "join_game", code, name, seat_key: seatKey() });
  return true;
}

function scheduleReconnect(message) {
  if (state.reconnecting) return;
  if (state.awaitingGameCreated) return;
  const code = state.boundCode || state.game?.code || lastRoomCode();
  if (!code) return;
  state.reconnecting = true;
  toast(message || "Rejoining your table…");
  const attempt = async (n) => {
    try {
      if (!state.reconnecting) return;
      const ok = await joinLastRoom();
      if (!ok) {
        state.reconnecting = false;
        return;
      }
      state.reconnecting = false;
    } catch {
      if (!state.reconnecting) return;
      setTimeout(() => attempt(n + 1), Math.min(1000 * 2 ** n, 15000));
    }
  };
  setTimeout(() => attempt(0), 400);
}

function resumeIfNeeded() {
  if (state.awaitingGameCreated) return;
  const code = (state.boundCode || state.game?.code || lastRoomCode() || "").trim().toUpperCase();
  if (!code) return;
  if (!(state.playerName || localStorage.getItem("bones-name") || "").trim()) return;
  if (socketLooksAlive()) {
    const bound = (state.boundCode || state.game?.code || "").trim().toUpperCase();
    if (!bound || bound === code) return;
  } else if (state.ws?.readyState === WebSocket.OPEN) {
    try {
      state.ws.close();
    } catch {
      /* half-open; close handler will reclaim */
    }
    return;
  }
  scheduleReconnect("Rejoining your table…");
}

function send(msg) {
  if (state.ws?.readyState === WebSocket.OPEN) {
    state.ws.send(JSON.stringify(msg));
    return;
  }
  const atTable = Boolean(state.boundCode || state.game?.code || lastRoomCode());
  if (atTable && !state.awaitingGameCreated && msg.type !== "join_game") {
    scheduleReconnect("Connection lost — reclaiming your seat…");
  }
}

function requireSend(msg) {
  if (state.ws?.readyState !== WebSocket.OPEN) {
    throw new Error("Not connected — try again");
  }
  state.ws.send(JSON.stringify(msg));
}

function requestSync() {
  const code = state.boundCode || state.game?.code;
  if (!code) return;
  if (!socketLooksAlive()) {
    scheduleReconnect();
    return;
  }
  send({ type: "sync" });
}

function onServer(msg) {
  state.lastServerAt = Date.now();
  switch (msg.type) {
    case "welcome":
      state.playerId = msg.player_id;
      break;
    case "ping":
      send({ type: "pong" });
      requestSync();
      break;
    case "error":
      if (msg.message === "Game not found") {
        // Stale auto-rejoin can finish after create/join; never tear down a live table.
        if (state.game?.code || state.boundCode || state.pendingTable) {
          break;
        }
        const wasAtTable = Boolean(state.reconnecting || storedRoomCode());
        goHome(wasAtTable ? "That table is gone" : msg.message);
        break;
      }
      if (state.pendingTable && !state.game) {
        state.pendingTable = false;
      }
      showHomeError(msg.message);
      toast(msg.message);
      break;
    case "joined":
      if (state.awaitingGameCreated) {
        break;
      }
      // fall through with game_created handling
      /* falls through */
    case "game_created": {
      if (msg.type === "game_created") {
        state.awaitingGameCreated = false;
      }
      const joinedCode = String(msg.code || "").toUpperCase();
      state.boundCode = joinedCode;
      state.reconnecting = false;
      applyInvite(msg.code, msg.invite_path);
      rememberRoom(msg.code);
      const alreadySeated =
        state.game && String(state.game.code || "").toUpperCase() === joinedCode;
      if (alreadySeated) {
        state.pendingTable = false;
      } else {
        state.pendingTable = true;
        openTableShell(msg.code, msg.invite_path);
      }
      queueMicrotask(() => requestSync());
      break;
    }
    case "state": {
      const code = String(msg.code || "").toUpperCase();
      if (!code) break;
      if (state.boundCode && code !== state.boundCode) break;
      if (!state.boundCode) {
        const expected = lastRoomCode();
        if (expected) {
          if (code !== expected) break;
        } else if (!state.reconnecting && !state.pendingTable) {
          break;
        }
      }
      state.boundCode = code;
      state.pendingTable = false;
      {
        const facesKey = (msg.dice || []).join(",");
        const syncMode = msg.mode === "farkle" ? "farkle" : "bones";
        const kept = (msg.selected || []).filter((i) =>
          canKeepDie(syncMode, msg.dice || [], i),
        );
        const facesChanged = state._facesKey !== facesKey;
        state._facesKey = facesKey;
        if (facesChanged || !isPickingKeep(msg)) {
          state.selected = new Set(kept);
        }
      }
      rememberReportEvent(msg);
      maybeAnnounceMulligan(msg);
      state.lastReportSnapshot = snapshotFromGame(msg);
      state.game = msg;
      state.reconnecting = false;
      applyInvite(msg.code, msg.invite_path);
      rememberRoom(msg.code);
      renderGame();
      renderTimer();
      break;
    }
    default:
      break;
  }
}

function leaveTable() {
  send({ type: "leave_game" });
  goHome("");
}

function rememberReportEvent(g) {
  if (!g) return;
  const code = String(g.code || "").toUpperCase();
  if (code && state._reportCode !== code) {
    state.reportLog = [];
    state._reportCode = code;
    state._reportPhase = "";
  }
  const phase = g.phase || "";
  const msg = String(g.message || "").trim();
  const line = [phase, msg].filter(Boolean).join(" · ");
  if (!line) return;
  const log = state.reportLog;
  if (log[log.length - 1] === line) return;
  log.push(line);
  if (log.length > 10) log.splice(0, log.length - 10);
}

function snapshotFromGame(g) {
  if (!g) return null;
  const players = (g.players || []).map((p) => ({
    name: p.name || "",
    score: Number(p.score) || 0,
    on_board: !!p.on_board,
    connected: p.connected !== false,
    forfeited: !!p.forfeited,
    you: p.id === g.you_are,
    host: p.id === g.host_id,
    current: p.id === g.current_player_id,
    bot: !!p.is_bot,
  }));
  const banker = g.pending_bank
    ? (g.players || []).find((p) => p.id === g.pending_bank.player_id)
    : null;
  const winner = (g.players || []).find((p) => p.id === g.winner_id);
  const selected = [...state.selected].sort((a, b) => a - b);
  return {
    code: g.code || "",
    phase: g.phase || "",
    mode: g.mode || "",
    board_threshold: g.board_threshold,
    win_score: g.win_score,
    idle_timeout_secs: g.idle_timeout_secs ?? null,
    players,
    dice: Array.isArray(g.dice) ? g.dice : [],
    selected: selected.length ? selected : g.selected || [],
    turn_points: Number(g.turn_points) || 0,
    awaiting_keep: !!g.awaiting_keep,
    bust: !!g.bust,
    mulligan: !!g.mulligan,
    mulligan_dice: Array.isArray(g.mulligan_dice) ? g.mulligan_dice : [],
    steal_available: !!g.steal_available,
    you_can_act: !!g.you_can_act,
    pending_bank: g.pending_bank
      ? {
          points: Number(g.pending_bank.points) || 0,
          leftover: Number(g.pending_bank.leftover) || 0,
          name: banker?.name || "",
        }
      : null,
    status: g.message || "",
    history: (state.reportLog || []).slice(-10),
    event_log: Array.isArray(g.event_log) ? g.event_log.slice(-40) : [],
    winner: winner?.name || "",
    reconnecting: !!state.reconnecting,
    game_log_path: g.log_path || "",
  };
}

function reportContext() {
  const g = state.game;
  const snapshot = snapshotFromGame(g) || state.lastReportSnapshot;
  return {
    name: state.playerName || "",
    code: g?.code || snapshot?.code || lastRoomCode() || "",
    phase: g?.phase || snapshot?.phase || "home",
    url: location.href,
    game_log_path: g?.log_path || snapshot?.game_log_path || "",
    snapshot,
  };
}

async function submitBugReport(ev) {
  ev.preventDefault();
  const field = $("report-message");
  const sendBtn = $("report-send");
  const message = field?.value || "";
  if (sendBtn) sendBtn.disabled = true;
  try {
    const res = await fetch("/report", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ message, ...reportContext() }),
    });
    const data = await res.json().catch(() => ({}));
    if (!res.ok) {
      toast(data.error || "Could not send the report");
      return;
    }
    if (field) field.value = "";
    $("report-dialog")?.close?.();
    toast("Thanks — report sent");
  } catch {
    toast("Could not send the report");
  } finally {
    if (sendBtn) sendBtn.disabled = false;
  }
}

function goHome(message) {
  if (state.game) state.lastReportSnapshot = snapshotFromGame(state.game);
  state.game = null;
  state.boundCode = null;
  state.selected = new Set();
  state.reconnecting = false;
  state.pendingTable = false;
  state.awaitingGameCreated = false;
  forgetRoom();
  history.replaceState(null, "", "/");
  const wrap = $("join-code-wrap");
  if (wrap) wrap.classList.add("hidden");
  const codeInput = $("join-code");
  if (codeInput) codeInput.value = "";
  showScreen("home");
  if (message) {
    showHomeError(message);
    toast(message);
  }
}

function showHomeError(text) {
  $("home-error").textContent = text || "";
}

function showScreen(id) {
  if (id !== "game") $("invite-qr-dialog")?.close?.();
  $("screen-home").classList.toggle("hidden", id !== "home");
  $("screen-game").classList.toggle("hidden", id !== "game");
}

function openTableShell(code, invite_path) {
  showScreen("game");
  applyInvite(code, invite_path);
  const status = $("status");
  if (status) status.textContent = "Opening table…";
}

function beginTableIntent() {
  state.reconnecting = false;
  state.pendingTable = true;
}

function renderGame() {
  const g = state.game;
  if (!g) return;
  showScreen("game");
  applyInvite(g.code, g.invite_path);
  const showInvite = g.phase === "lobby";
  document.querySelectorAll(".invite-bar").forEach((el) => {
    el.classList.toggle("hidden", !showInvite);
  });
  if (!showInvite) $("invite-qr-dialog")?.close?.();
  $("screen-game")?.classList.toggle("in-play", !showInvite);
  $("status").textContent = g.message || "";
  const brand = document.querySelector(".brand-inline");
  if (brand) {
    const modeLabel = gameMode(g) === "farkle" ? "Farkle" : "Bones";
    brand.textContent = modeLabel;
  }
  const diceRoot = $("dice");
  if (diceRoot) {
    diceRoot.style.setProperty("--die-slots", String(g.dice_count || (gameMode(g) === "farkle" ? 6 : 5)));
  }
  renderTurnBanner(g);
  renderScoreboard(g);
  updateTurnScore(g);
  renderDice(g);
  renderActions(g);
  renderLobbySettings(g);
  renderLobbyBots(g);
  renderGameLog(g);
  renderRules(g);
  renderSettings(g);
}

function formatLogPoints(n) {
  const v = Number(n);
  if (!Number.isFinite(v)) return "";
  return formatScore(v);
}

function logDiceFaces(dice) {
  const wrap = document.createElement("span");
  wrap.className = "log-dice";
  for (const face of dice || []) {
    const f = Number(face);
    if (!Number.isFinite(f) || f < 1 || f > 6) continue;
    const el = document.createElement("span");
    el.className = "log-die";
    el.appendChild(dieFaceSvg(f));
    wrap.appendChild(el);
  }
  return wrap;
}

function logEntryLabel(entry) {
  const kind = entry?.kind || "";
  const name = entry?.player || "Player";
  const pts = formatLogPoints(entry?.points);
  const total = formatLogPoints(entry?.total);
  switch (kind) {
    case "game_started":
      return `${name} starts the game`;
    case "new_round":
      return `New round — ${name} opens the lap`;
    case "roll":
      return entry.note === "steal" ? `${name} rolled on a steal` : `${name} rolled`;
    case "mulligan":
      return `${name} mulligan — blank opening re-roll`;
    case "keep":
      return `${name} kept ${pts} (turn ${total})`;
    case "hot_dice":
      return `${name} hot dice — turn at ${total}`;
    case "on_board":
      return `${name} on the board with ${pts}`;
    case "bank":
      return `${name} banked ${pts} → ${total}`;
    case "steal_offer":
      return `${name} banked ${pts}; ${entry.note || "next player"} may steal`;
    case "steal":
      return `${name} steals with ${pts} pending`;
    case "steal_decline":
      return `${name} passed on the steal`;
    case "bust": {
      if (entry.note === "steal") return `${name} busted the steal`;
      if (entry.note === "over") return `${name} busted — over the limit`;
      return `${name} busted`;
    }
    case "win": {
      if (entry.note === "exact") return `${name} hits ${total} and wins`;
      if (entry.note) return `${name} wins — ${entry.note}`;
      return `${name} wins`;
    }
    case "forfeit":
      return entry.note === "timeout"
        ? `${name} forfeited (idle)`
        : `${name} forfeited`;
    case "end_game":
      return entry.note
        ? `Host ended the game — ${entry.note} wins`
        : "Host ended the game";
    default:
      return name;
  }
}

function logEntryTag(kind) {
  const tags = {
    game_started: "Start",
    new_round: "Round",
    roll: "Roll",
    mulligan: "Mulligan",
    keep: "Keep",
    hot_dice: "Hot",
    on_board: "Board",
    bank: "Bank",
    steal_offer: "Steal?",
    steal: "Steal",
    steal_decline: "Pass",
    bust: "Bust",
    win: "Win",
    forfeit: "Out",
    end_game: "End",
  };
  return tags[kind] || "Play";
}

function renderGameLog(g) {
  const panel = $("game-log");
  const list = $("game-log-list");
  const empty = $("game-log-empty");
  const count = $("game-log-count");
  if (!panel || !list) return;
  const inLobby = g.phase === "lobby";
  panel.classList.toggle("hidden", inLobby);
  if (inLobby) return;

  const entries = Array.isArray(g.event_log) ? g.event_log : [];
  const ordered = [...entries].sort(
    (a, b) => Number(b.seq || 0) - Number(a.seq || 0),
  );
  if (count) {
    count.textContent = entries.length ? `(${entries.length})` : "";
  }
  if (empty) {
    empty.classList.toggle("hidden", entries.length > 0);
  }

  const lastSeq = ordered.length ? Number(ordered[0].seq) : 0;
  const wasOpen = panel.open;
  const scrollTopBefore = list.scrollTop;
  const atTop = list.scrollTop <= 48;

  if (Number(list.dataset.lastSeq) === lastSeq && list.childElementCount === ordered.length) {
    return;
  }

  list.replaceChildren(
    ...ordered.map((entry) => {
      const li = document.createElement("li");
      li.className = `log-entry log-${entry.kind || "play"}`;
      li.dataset.seq = String(entry.seq || "");

      const tag = document.createElement("span");
      tag.className = "log-tag";
      tag.textContent = logEntryTag(entry.kind);
      li.appendChild(tag);

      const body = document.createElement("div");
      body.className = "log-body";
      const main = document.createElement("p");
      main.className = "log-line";
      main.textContent = logEntryLabel(entry);
      body.appendChild(main);

      const before = entry.dice_before?.length ? entry.dice_before : null;
      const dice = entry.dice?.length ? entry.dice : null;
      if (before || dice) {
        const diceRow = document.createElement("div");
        diceRow.className = "log-dice-row";
        if (before) {
          const from = document.createElement("span");
          from.className = "log-dice-group";
          from.appendChild(logDiceFaces(before));
          diceRow.appendChild(from);
          if (dice) {
            const arrow = document.createElement("span");
            arrow.className = "log-arrow";
            arrow.textContent = "→";
            diceRow.appendChild(arrow);
          }
        }
        if (dice) {
          const to = document.createElement("span");
          to.className = "log-dice-group";
          to.appendChild(logDiceFaces(dice));
          diceRow.appendChild(to);
        }
        body.appendChild(diceRow);
      }

      li.appendChild(body);
      return li;
    }),
  );

  list.dataset.lastSeq = String(lastSeq);
  if (wasOpen) {
    requestAnimationFrame(() => {
      list.scrollTop = atTop ? 0 : scrollTopBefore;
    });
  }
}

function rulesForGame(g) {
  const mode = gameMode(g);
  const idle = idleForfeitRule(g.idle_timeout_secs);
  const limit = formatScore(winScore(g));
  const sharedTail = [
    "Seat order and who opens each round are set when the game starts (shuffle optional); play goes around the table in that order",
    "Not on the board yet? A blank opening roll gets one automatic mulligan re-roll that turn",
    `First to <strong>exactly ${limit}</strong> wins`,
    `On the board? You can always steal leftover dice — even if it would go over ${limit} (roll a scoring die to bust and burn the points; otherwise they keep the bank)`,
    idle,
  ];
  if (mode === "farkle") {
    return [
      boardRule(g),
      "1s score 100",
      "5s score 50",
      "3× 1s = 1,000",
      "3 of a kind = face × 100",
      "4 of a kind = 2× three of a kind",
      "5 of a kind = 3× three of a kind",
      "6 of a kind wins instantly",
      "Three pairs = 1,500",
      "Straight 1–6 = 1,500",
      "Two triplets = 2,500",
      ...sharedTail,
    ];
  }
  return [
    boardRule(g),
    "1s score 100",
    "5s score 50",
    "3× 1s = 1,000",
    "3 of a kind = face × 100",
    "4 of a kind = 2× three of a kind",
    "5 of a kind wins instantly",
    ...sharedTail,
  ];
}

function boardRule(g) {
  const n = Number(g.board_threshold);
  if (!Number.isFinite(n) || n <= 0) {
    return "No minimum — bank any scoring turn to get on the board";
  }
  return `Get <strong>${formatScore(n)}</strong> in one turn to get on the board`;
}

function idleForfeitRule(secs) {
  if (secs == null) return "Idle forfeit is off — take your time";
  return `Forfeit anytime, or automatically if you don’t play within ${formatIdleLabel(secs)}`;
}

function formatIdleLabel(secs) {
  const n = Number(secs);
  if (!Number.isFinite(n) || n <= 0) return "the time limit";
  if (n < 60) {
    return n === 1 ? "1 second" : `${n} seconds`;
  }
  const mins = Math.round(n / 60);
  return mins === 1 ? "1 minute" : `${mins} minutes`;
}

function renderRules(g) {
  const list = $("rules-list");
  if (!list) return;
  const mode = gameMode(g);
  const idleKey = g.idle_timeout_secs == null ? "off" : String(g.idle_timeout_secs);
  const boardKey = g.board_threshold == null ? "default" : String(g.board_threshold);
  const winKey = g.win_score == null ? "default" : String(g.win_score);
  const shuffleKey = g.shuffle_player_order ? "1" : "0";
  const key = `${mode}:${idleKey}:${boardKey}:${winKey}:${shuffleKey}`;
  if (list.dataset.rulesKey === key) return;
  list.dataset.rulesKey = key;
  list.innerHTML = rulesForGame(g).map((item) => `<li>${item}</li>`).join("");
}

function renderLobbySettings(g) {
  const panel = $("lobby-settings");
  if (!panel) return;
  const inLobby = g.phase === "lobby";
  panel.classList.toggle("hidden", !inLobby);
  if (!inLobby) return;

  const isHost = g.you_are === g.host_id;
  panel.classList.toggle("readonly", !isHost);
  const note = $("lobby-settings-note");
  if (note) note.classList.toggle("hidden", isHost);

  lobbySettingsSyncing = true;
  const mode = gameMode(g);
  document.querySelectorAll('input[name="game-mode"]').forEach((input) => {
    input.checked = input.value === mode;
    input.disabled = !isHost;
  });
  const idle = $("idle-timeout");
  if (idle) {
    idle.disabled = !isHost;
    if (document.activeElement !== idle) {
      idle.value = g.idle_timeout_secs == null ? "off" : String(g.idle_timeout_secs);
    }
  }
  const board = $("board-threshold");
  if (board) {
    board.disabled = !isHost;
    if (document.activeElement !== board) {
      const threshold = Number(g.board_threshold);
      setBoardThresholdValue(
        board,
        Number.isFinite(threshold) ? threshold : defaultBoardThreshold(mode),
      );
    }
  }
  const win = $("win-score");
  if (win) {
    win.disabled = !isHost;
    if (document.activeElement !== win) {
      setWinScoreValue(win, winScore(g));
    }
  }
  const shuffle = $("shuffle-player-order");
  if (shuffle) {
    shuffle.disabled = !isHost;
    if (document.activeElement !== shuffle) {
      shuffle.checked = !!g.shuffle_player_order;
    }
  }
  lobbySettingsSyncing = false;
}

const BOT_DIFFICULTIES = [
  { id: "easy", label: "Easy" },
  { id: "normal", label: "Normal" },
  { id: "hard", label: "Hard" },
];

function normalizeBotDifficulty(value) {
  return value === "easy" || value === "hard" ? value : "normal";
}

function botDifficultyLabel(value) {
  const d = normalizeBotDifficulty(value);
  if (d === "easy") return "Easy";
  if (d === "hard") return "Hard";
  return "Normal";
}

function botDifficultyBadge(value) {
  const d = normalizeBotDifficulty(value);
  if (d === "normal") return "";
  return ` · ${botDifficultyLabel(value)}`;
}

function ensureLobbyBotRow(list, botId) {
  let li = list.querySelector(`[data-bot-id="${botId}"]`);
  if (li) return li;
  li = document.createElement("li");
  li.className = "lobby-bot-row";
  li.dataset.botId = botId;
  const head = document.createElement("div");
  head.className = "lobby-bot-head";
  const name = document.createElement("span");
  name.className = "lobby-bot-name";
  head.appendChild(name);
  const rm = document.createElement("button");
  rm.type = "button";
  rm.className = "btn tiny ghost lobby-bot-remove";
  rm.textContent = "×";
  rm.title = "Remove bot";
  rm.setAttribute("aria-label", "Remove bot");
  head.appendChild(rm);
  li.appendChild(head);
  const controls = document.createElement("div");
  controls.className = "lobby-bot-controls";
  const seg = document.createElement("div");
  seg.className = "bot-difficulty";
  seg.setAttribute("role", "group");
  seg.setAttribute("aria-label", "Difficulty");
  for (const d of BOT_DIFFICULTIES) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "bot-difficulty-btn";
    btn.dataset.difficulty = d.id;
    btn.textContent = d.label;
    btn.setAttribute("aria-label", d.label);
    seg.appendChild(btn);
  }
  controls.appendChild(seg);
  li.appendChild(controls);
  list.appendChild(li);
  return li;
}

function renderLobbyBots(g) {
  const panel = $("lobby-bots");
  const list = $("lobby-bot-list");
  const addBtn = $("add-bot");
  if (!panel || !list || !addBtn) return;
  const inLobby = g.phase === "lobby";
  const isHost = g.you_are === g.host_id;
  panel.classList.toggle("hidden", !inLobby);
  if (!inLobby) return;

  const bots = (g.players || []).filter((p) => p.is_bot);
  const seen = new Set();
  for (const bot of bots) {
    seen.add(bot.id);
    const li = ensureLobbyBotRow(list, bot.id);
    li.querySelector(".lobby-bot-name").textContent = bot.name;
    const diff = normalizeBotDifficulty(bot.bot_difficulty);
    li.querySelectorAll(".bot-difficulty-btn").forEach((btn) => {
      const on = btn.dataset.difficulty === diff;
      btn.setAttribute("aria-pressed", on ? "true" : "false");
      btn.disabled = !isHost;
    });
    li.querySelector(".lobby-bot-remove")?.classList.toggle("hidden", !isHost);
  }
  list.querySelectorAll("[data-bot-id]").forEach((li) => {
    if (!seen.has(li.dataset.botId)) li.remove();
  });

  const atCap = (g.players || []).length >= MAX_PLAYERS;
  addBtn.classList.toggle("hidden", !isHost);
  addBtn.disabled = atCap;
  addBtn.title = atCap ? `Table is full (${MAX_PLAYERS} players)` : "";
}

let lobbySettingsSyncing = false;

function currentLobbyMode() {
  const checked = document.querySelector('input[name="game-mode"]:checked');
  return checked?.value === "farkle" ? "farkle" : "bones";
}

function currentIdleTimeoutSecs() {
  const value = $("idle-timeout")?.value;
  if (!value || value === "off") return null;
  const n = Number(value);
  return Number.isFinite(n) ? n : null;
}

const BOARD_THRESHOLD_NUDGE = 50;
const WIN_SCORE_NUDGE = 1000;
const DEFAULT_WIN_SCORE = 10000;

function defaultBoardThreshold(mode = currentLobbyMode()) {
  return mode === "farkle" ? 500 : 1000;
}

function winScore(g) {
  const n = Number(g?.win_score);
  return Number.isFinite(n) && n > 0 ? n : DEFAULT_WIN_SCORE;
}

function parseBoardThreshold(raw, fallback = defaultBoardThreshold()) {
  if (raw == null || String(raw).trim() === "") return fallback;
  const n = Number(raw);
  if (!Number.isFinite(n) || n < 0) return fallback;
  return Math.round(n);
}

function currentBoardThreshold() {
  return parseBoardThreshold($("board-threshold")?.value);
}

function parseWinScore(raw, fallback = DEFAULT_WIN_SCORE) {
  if (raw == null || String(raw).trim() === "") return fallback;
  const n = Number(raw);
  if (!Number.isFinite(n) || n < 1) return fallback;
  return Math.round(n);
}

function currentWinScore() {
  return parseWinScore($("win-score")?.value);
}

function setBoardThresholdValue(el, value) {
  if (!el) return;
  el.value = String(value);
  el.dataset.boardLast = el.value;
}

function setWinScoreValue(el, value) {
  if (!el) return;
  el.value = String(value);
  el.dataset.winLast = el.value;
}

function snapBoardThresholdForMode(mode) {
  const el = $("board-threshold");
  if (!el) return;
  setBoardThresholdValue(el, defaultBoardThreshold(mode));
}

function nudgeBoardThreshold(delta) {
  const el = $("board-threshold");
  if (!el || el.disabled) return;
  const next = parseBoardThreshold(el.value) + delta;
  setBoardThresholdValue(el, Math.max(0, next));
}

function nudgeWinScore(delta) {
  const el = $("win-score");
  if (!el || el.disabled) return;
  const next = parseWinScore(el.value) + delta;
  setWinScoreValue(el, Math.max(1, next));
}

function isTypedBoardInput(e) {
  const t = e.inputType;
  if (!t) return false;
  return (t.startsWith("insert") && t !== "insertReplacementText") || t.startsWith("delete");
}

function sendLobbySettings() {
  if (lobbySettingsSyncing) return;
  const g = state.game;
  if (!g || g.phase !== "lobby" || g.you_are !== g.host_id) return;
  const mode = currentLobbyMode();
  const idle_timeout_secs = currentIdleTimeoutSecs();
  const board_threshold = currentBoardThreshold();
  const win_score = currentWinScore();
  const shuffle_player_order = !!$("shuffle-player-order")?.checked;
  const sameIdle =
    (g.idle_timeout_secs == null && idle_timeout_secs == null) ||
    g.idle_timeout_secs === idle_timeout_secs;
  if (
    g.mode === mode &&
    sameIdle &&
    g.board_threshold === board_threshold &&
    winScore(g) === win_score &&
    !!g.shuffle_player_order === shuffle_player_order
  ) {
    return;
  }
  send({
    type: "update_settings",
    mode,
    idle_timeout_secs,
    board_threshold,
    win_score,
    shuffle_player_order,
  });
}

function renderScoreboard(g) {
  const board = $("scoreboard");
  const actor = actingPlayer(g);
  const players = g.players || [];
  const seen = new Set();
  players.forEach((p, i) => {
    seen.add(p.id);
    let chip = board.querySelector(`[data-player-id="${p.id}"]`);
    if (!chip) {
      chip = document.createElement("div");
      chip.dataset.playerId = p.id;
      chip.innerHTML = `
        <span class="pinfo">
          <span class="pname"></span>
          <span class="pscore"></span>
        </span>
        <span class="badges"></span>
      `;
    }
    if (board.children[i] !== chip) {
      board.insertBefore(chip, board.children[i] || null);
    }
    const isActing = !!(actor && p.id === actor.id && !p.forfeited);
    chip.className = "player-chip";
    if (isActing) chip.classList.add("active");
    if (p.on_board && !p.forfeited) chip.classList.add("on-board");
    if (!p.on_board) chip.classList.add("off-board");
    if (p.forfeited) chip.classList.add("forfeited");
    const you = p.id === g.you_are ? " (you)" : "";
    const nameEl = chip.querySelector(".pname");
    const scoreEl = chip.querySelector(".pscore");
    const nameText = `${p.name}${you}`;
    if (nameEl.textContent !== nameText) nameEl.textContent = nameText;
    const scoreText = Number(p.score).toLocaleString("en-US");
    if (scoreEl.textContent !== scoreText) scoreEl.textContent = scoreText;
    const badges = [
      p.is_bot
        ? `<span class="badge bot">bot${botDifficultyBadge(p.bot_difficulty)}</span>`
        : "",
      p.forfeited ? '<span class="badge forfeit">forfeited</span>' : "",
      !p.is_bot && !p.connected ? '<span class="badge">away</span>' : "",
      g.winner_id === p.id ? '<span class="badge winner">winner</span>' : "",
    ].join("");
    const badgesEl = chip.querySelector(".badges");
    if (badgesEl.innerHTML !== badges) badgesEl.innerHTML = badges;
  });
  [...board.children].forEach((el) => {
    if (!seen.has(el.dataset.playerId)) el.remove();
  });
}

function gameMode(g = state.game) {
  return g?.mode === "farkle" ? "farkle" : "bones";
}

function formatScore(n) {
  return Number(n).toLocaleString("en-US");
}

function currentPlayer(g) {
  return g.players?.find((p) => p.id === g.you_are) || null;
}

/** Selection is usable for roll/bank (scores, and won't go over the limit if on the board). */
function selectionPlayable(g, held) {
  const me = currentPlayer(g);
  return heldPlayableUnderCap(
    held,
    me?.score ?? 0,
    g.turn_points,
    !!me?.on_board,
    winScore(g),
  );
}

function updateTurnScore(g) {
  const tp = $("turn-points");
  if (g.phase !== "playing" && g.phase !== "steal_window") {
    tp.classList.add("hidden");
    return;
  }
  tp.classList.remove("hidden");
  let shown = g.turn_points;
  if (g.awaiting_keep && !g.bust) {
    const mode = gameMode(g);
    const held = scoreHeld(mode, g.dice || [], [...state.selected]);
    if (held?.autoWin) {
      tp.innerHTML = `Turn: <strong>${formatScore(g.turn_points)}</strong> · ${ofAKindWinLabel(mode)} wins`;
      return;
    }
    shown += held?.points ?? 0;
    if (held && held.points > 0 && !selectionPlayable(g, held)) {
      tp.innerHTML = `Turn: <strong>${formatScore(shown)}</strong> · over ${formatScore(winScore(g))} — unselect`;
      return;
    }
  }
  tp.innerHTML = `Turn: <strong>${formatScore(shown)}</strong>`;
  if (g.pending_bank) {
    tp.innerHTML += ` · pending bank <strong>${formatScore(g.pending_bank.points)}</strong>`;
  }
}

function diceSelectable(g) {
  const dice = g?.dice;
  return (
    g?.you_can_act &&
    g.phase === "playing" &&
    g.awaiting_keep &&
    !g.bust &&
    Array.isArray(dice) &&
    dice.length > 0
  );
}

function isPickingKeep(g) {
  return diceSelectable(g);
}

function selectedSet(g) {
  if (isPickingKeep(g)) return state.selected;
  const mode = gameMode(g);
  return new Set((g.selected || []).filter((i) => canKeepDie(mode, g.dice || [], i)));
}

function syncDieAppearance(g) {
  const selectable = diceSelectable(g);
  const selected = selectedSet(g);
  const mode = gameMode(g);
  const root = $("dice");
  [...root.children].forEach((btn, i) => {
    const keepable = canKeepDie(mode, g.dice, i);
    btn.classList.toggle("selected", selected.has(i) && keepable);
    btn.classList.toggle("bust", !!g.bust);
    btn.classList.toggle("dead", !!g.bust || (!keepable && !selected.has(i)));
    btn.disabled = !selectable || (!keepable && !selected.has(i));
  });
}

function mulliganFlashKey(g) {
  if (!g?.mulligan) return "";
  const discarded = (g.mulligan_dice || []).join(",");
  const kept = (g.dice || []).join(",");
  if (!discarded) return "";
  return `${g.code || ""}:${discarded}>${kept}`;
}

function maybeAnnounceMulligan(g) {
  const key = mulliganFlashKey(g);
  if (!key || state._mulliganKey === key) return;
  state._mulliganKey = key;
  const msg = String(g.message || "");
  toast(msg.includes("Still nothing") ? "Mulligan! Still nothing" : "Mulligan! Re-rolling");
  state._mulliganFlashUntil = Date.now() + 900;
}

function renderDice(g) {
  if (!g) return;
  const root = $("dice");
  if (!root) return;
  const flashKey = mulliganFlashKey(g);
  const flashing =
    flashKey &&
    state._mulliganKey === flashKey &&
    Date.now() < (state._mulliganFlashUntil || 0) &&
    Array.isArray(g.mulligan_dice) &&
    g.mulligan_dice.length > 0;
  const faces = flashing ? g.mulligan_dice : g.dice || [];
  const facesKey = flashing ? `mulligan:${faces.join(",")}` : faces.join(",");
  const facesChanged = state._renderedFaces !== facesKey;

  if (facesChanged) {
    const hadDice = state._renderedFaces != null && state._renderedFaces !== "";
    const land = hadDice || (state._renderedFaces != null && facesKey !== "");
    root.replaceChildren();
    faces.forEach((face, i) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className =
        "die" +
        (land && facesKey ? " land" : "") +
        (flashing ? " mulligan" : "");
      btn.dataset.face = String(face);
      btn.setAttribute(
        "aria-label",
        flashing ? `Mulligan die showing ${face}` : `Die showing ${face}`
      );
      const faceEl = document.createElement("span");
      faceEl.className = "die-face";
      faceEl.appendChild(dieFaceSvg(face));
      btn.appendChild(faceEl);
      if (!flashing) {
        btn.addEventListener("click", () => {
          if (state.selected.has(i)) {
            state.selected.delete(i);
          } else {
            if (btn.disabled) return;
            if (!canKeepDie(gameMode(g), g.dice, i)) return;
            state.selected.add(i);
          }
          syncDieAppearance(state.game);
          renderActions(state.game);
          updateTurnScore(state.game);
          send({
            type: "select",
            indices: [...state.selected].sort((a, b) => a - b),
          });
        });
      }
      root.appendChild(btn);
    });
    state._renderedFaces = facesKey;
    if (flashing) {
      clearTimeout(state._mulliganTimer);
      state._mulliganTimer = setTimeout(() => {
        if (state.game) renderDice(state.game);
      }, Math.max(0, (state._mulliganFlashUntil || 0) - Date.now()));
    }
  }

  if (flashing) {
    [...root.children].forEach((btn) => {
      btn.classList.add("mulligan", "dead");
      btn.disabled = true;
    });
    return;
  }

  syncDieAppearance(g);
}

function renderActions(g) {
  const root = $("actions");
  const specs = actionSpecs(g);
  const existing = new Map([...root.children].map((el) => [el.dataset.key, el]));
  const used = new Set();
  specs.forEach((spec, i) => {
    used.add(spec.key);
    let el = existing.get(spec.key);
    if (!el) {
      el = spec.kind === "note" ? document.createElement("p") : document.createElement("button");
      el.dataset.key = spec.key;
      if (spec.kind === "button") {
        el.type = "button";
        el.addEventListener("click", onActionClick);
      }
    }
    if (spec.kind === "note") {
      if (el.textContent !== spec.text) el.textContent = spec.text;
    } else {
      el.dataset.type = spec.type;
      el.className = "btn " + spec.className;
      if (el.textContent !== spec.label) el.textContent = spec.label;
      el.disabled = spec.disabled;
    }
    if (root.children[i] !== el) {
      root.insertBefore(el, root.children[i] || null);
    }
  });
  for (const [key, el] of existing) {
    if (!used.has(key)) el.remove();
  }
}

function actionSpecs(g) {
  const specs = [];
  const btn = (key, label, type, opts = {}) => {
    specs.push({
      key,
      kind: "button",
      label,
      type,
      className: opts.className || "primary",
      disabled: !!opts.disabled,
    });
  };
  const note = (key, text) => {
    specs.push({ key, kind: "note", text });
  };

  if (g.phase === "lobby") {
    if (g.you_are === g.host_id) {
      const need = Math.max(0, 2 - g.players.length);
      if (need > 0) {
        note(
          "need-players",
          need === 1
            ? "Add a bot or invite someone, then start."
            : `Need ${need} more players to start.`,
        );
      }
      btn("start", "Start game", "start_game", { disabled: g.players.length < 2 });
    } else {
      note("wait-host", "Waiting for host to start…");
    }
    return specs;
  }

  if (g.phase === "finished") {
    if (g.you_are === g.host_id) btn("rematch", "Rematch", "rematch");
    btn("leave", "Leave table", "leave_table", { className: "ghost" });
    return specs;
  }

  const me = g.players.find((p) => p.id === g.you_are);
  if (me?.forfeited) {
    note("forfeit", "You forfeited — watching.");
    btn("leave", "Leave table", "leave_table", { className: "ghost" });
    return specs;
  }

  if (g.phase === "steal_window") {
    if (g.steal_available) {
      const me = currentPlayer(g);
      const pending = Number(g.pending_bank?.points) || 0;
      const limit = winScore(g);
      const wouldBust =
        !!me?.on_board && pending > 0 && me.score + pending > limit;
      if (wouldBust) {
        note(
          "steal-bust-warn",
          `Stealing ${formatScore(pending)} would go over ${formatScore(limit)} — roll a scoring die to bust and burn those points; a bust lets them keep the bank.`,
        );
      }
      btn("steal", wouldBust ? "Steal & bust" : "Steal!", "steal");
      btn("decline", "Let them keep it", "decline_steal", { className: "ghost" });
    } else {
      note("wait-steal", "Waiting on the next player…");
    }
  } else if (!g.you_can_act) {
    note("wait-turn", "Waiting for your turn…");
  } else if (g.awaiting_keep) {
    const mode = gameMode(g);
    const held = scoreHeld(mode, g.dice || [], [...state.selected]);
    const canScore = held && selectionPlayable(g, held);
    btn("roll", "Roll", "roll", { disabled: !canScore });
    btn("bank", "Bank", "bank", { className: "ghost", disabled: !canScore });
  } else {
    btn("roll", "Roll", "roll");
  }
  return specs;
}

async function onActionClick(ev) {
  const type = ev.currentTarget.dataset.type;
  if (!type || ev.currentTarget.disabled) return;
  if (type === "leave_table") {
    leaveTable();
    return;
  }
  if (!socketLooksAlive() && (state.boundCode || state.game?.code || lastRoomCode())) {
    scheduleReconnect("Connection lost — reclaiming your seat…");
    toast("Reconnecting…");
    return;
  }
  const indices = [...state.selected].sort((a, b) => a - b);
  if (type === "roll" || type === "bank") {
    send({ type, indices });
  } else if (type === "keep") {
    send({ type: "keep", indices });
  } else {
    send({ type });
  }
}

function renderSettings(g) {
  const menu = $("game-settings");
  const endBtn = $("settings-end-game");
  const forfeitBtn = $("settings-forfeit");
  if (!menu || !endBtn || !forfeitBtn) return;
  const me = g.players.find((p) => p.id === g.you_are);
  const inPlay = g.phase === "playing" || g.phase === "steal_window";
  const canEnd = inPlay && g.you_are === g.host_id;
  const canForfeit = inPlay && !me?.forfeited;
  endBtn.classList.toggle("hidden", !canEnd);
  forfeitBtn.classList.toggle("hidden", !canForfeit);
  menu.classList.toggle("hidden", !canEnd && !canForfeit);
  if (!canEnd && !canForfeit) menu.open = false;
}

function actingPlayer(g) {
  if (!g?.players?.length) return null;
  if (g.phase === "steal_window") {
    const cur = g.players.findIndex((p) => p.id === g.current_player_id);
    const start = cur >= 0 ? cur : 0;
    for (let step = 1; step <= g.players.length; step++) {
      const p = g.players[(start + step) % g.players.length];
      if (p && !p.forfeited) return p;
    }
  }
  if (g.phase === "playing") {
    return g.players.find((p) => p.id === g.current_player_id && !p.forfeited) || null;
  }
  return null;
}

function possessive(name) {
  const n = String(name || "Player");
  return n.endsWith("s") || n.endsWith("S") ? `${n}'` : `${n}'s`;
}

function renderTurnBanner(g) {
  const el = $("turn-banner");
  if (!el) return;
  const actor = actingPlayer(g);
  if (!actor || (g.phase !== "playing" && g.phase !== "steal_window")) {
    el.classList.add("hidden");
    return;
  }
  const yours = actor.id === g.you_are;
  el.classList.remove("hidden");
  el.classList.toggle("yours", yours);
  el.classList.toggle("theirs", !yours);
  if (g.phase === "steal_window") {
    el.textContent = yours ? "Your steal" : `${actor.name} may steal`;
  } else {
    el.textContent = yours ? "Your turn" : `${possessive(actor.name)} turn`;
  }
}

function renderTimer() {
  const el = $("turn-timer");
  if (!el) return;
  const g = state.game;
  if (!g || !g.action_deadline_ms || (g.phase !== "playing" && g.phase !== "steal_window")) {
    el.classList.add("hidden");
    return;
  }
  const secs = Math.max(0, Math.ceil((g.action_deadline_ms - Date.now()) / 1000));
  const m = Math.floor(secs / 60);
  const s = String(secs % 60).padStart(2, "0");
  const actor = actingPlayer(g);
  const yours = actor && actor.id === g.you_are;
  el.classList.remove("hidden");
  el.classList.toggle("urgent", secs <= 15);
  if (yours) {
    el.textContent = `You have ${m}:${s}`;
  } else if (actor) {
    el.textContent = `${actor.name} has ${m}:${s}`;
  } else {
    el.textContent = `${m}:${s}`;
  }
}

async function boot() {
  seatKey();
  $("player-name").value = state.playerName;

  const code = lastRoomCode();
  if (code) {
    $("join-code-wrap").classList.remove("hidden");
    $("join-code").value = code;
    applyInvite(code);
  }

  $("home-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    showHomeError("");
    const name = $("player-name").value.trim();
    if (!name) return;
    state.playerName = name;
    localStorage.setItem("bones-name", name);

    const intent = e.submitter?.value || "create";
    try {
      if (intent === "create") {
        history.replaceState(null, "", "/");
        forgetRoom();
        state.game = null;
        state.boundCode = null;
        beginTableIntent();
        state.awaitingGameCreated = true;
        dropSocket();
      }
      await connect();
      if (state.ws?.readyState !== WebSocket.OPEN || !state.playerId) {
        throw new Error("Not connected — try again");
      }
      if (intent === "create") {
        requireSend({ type: "create_game", name, seat_key: rotateSeatKey() });
        return;
      }
      let joinCode = ($("join-code").value || pathCode()).trim().toUpperCase();
      if (!joinCode) {
        $("join-code-wrap").classList.remove("hidden");
        $("join-code").focus();
        showHomeError("Enter a game code");
        return;
      }
      beginTableIntent();
      send({ type: "join_game", code: joinCode, name, seat_key: seatKey() });
      rememberRoom(joinCode);
      applyInvite(joinCode);
    } catch (err) {
      state.awaitingGameCreated = false;
      state.pendingTable = false;
      showHomeError(err.message || "Connection failed");
    }
  });

  $("leave-table")?.addEventListener("click", leaveTable);

  const reportDialog = $("report-dialog");
  $("report-bug")?.addEventListener("click", () => {
    if (!reportDialog) return;
    if (typeof reportDialog.showModal === "function") reportDialog.showModal();
    else reportDialog.setAttribute("open", "");
    $("report-message")?.focus();
  });
  $("report-cancel")?.addEventListener("click", () => reportDialog?.close?.());
  reportDialog?.addEventListener("click", (e) => {
    if (e.target === e.currentTarget) e.currentTarget.close();
  });
  $("report-form")?.addEventListener("submit", submitBugReport);

  $("settings-end-game")?.addEventListener("click", () => {
    if (!window.confirm("End the game now? Highest score on the board wins.")) return;
    send({ type: "end_game" });
    const menu = $("game-settings");
    if (menu) menu.open = false;
  });
  $("settings-forfeit")?.addEventListener("click", () => {
    if (!window.confirm("Forfeit this game? You will be out for the rest of the match.")) return;
    send({ type: "forfeit" });
    const menu = $("game-settings");
    if (menu) menu.open = false;
  });

  $("invite-qr-btn")?.addEventListener("click", () => {
    const dialog = $("invite-qr-dialog");
    if (!dialog || !$("invite-qr")?.querySelector("svg")) {
      toast("No room code yet");
      return;
    }
    if (typeof dialog.showModal === "function") dialog.showModal();
    else dialog.setAttribute("open", "");
  });
  $("invite-qr-dialog")?.addEventListener("click", (e) => {
    if (e.target === e.currentTarget) e.currentTarget.close();
  });

  $("add-bot")?.addEventListener("click", () => {
    send({ type: "add_bot" });
  });

  $("copy-link").addEventListener("click", async () => {
    const code = state.game?.code || $("room-code").textContent;
    const url =
      $("invite-url").value ||
      inviteUrlFor(code);
    if (!url.includes("/g/")) {
      toast("No room code yet");
      return;
    }
    const ok = await copyText(url);
    if (ok) toast(`Copied ${url}`);
    else {
      $("invite-url").focus();
      $("invite-url").select();
      toast("Select and copy the invite link");
    }
  });

  document.querySelectorAll('input[name="game-mode"]').forEach((input) => {
    input.addEventListener("change", () => {
      snapBoardThresholdForMode(currentLobbyMode());
      sendLobbySettings();
    });
  });
  $("idle-timeout")?.addEventListener("change", sendLobbySettings);
  $("shuffle-player-order")?.addEventListener("change", sendLobbySettings);
  $("lobby-bot-list")?.addEventListener("click", (e) => {
    const g = state.game;
    if (!g || g.phase !== "lobby" || g.you_are !== g.host_id) return;
    const li = e.target.closest("[data-bot-id]");
    if (!li) return;
    const botId = li.dataset.botId;
    const diffBtn = e.target.closest(".bot-difficulty-btn");
    if (diffBtn && !diffBtn.disabled) {
      const bot_difficulty = diffBtn.dataset.difficulty;
      const current = g.players?.find((p) => p.id === botId);
      if (normalizeBotDifficulty(current?.bot_difficulty) === normalizeBotDifficulty(bot_difficulty)) {
        return;
      }
      li.querySelectorAll(".bot-difficulty-btn").forEach((btn) => {
        btn.setAttribute(
          "aria-pressed",
          btn.dataset.difficulty === bot_difficulty ? "true" : "false",
        );
      });
      send({ type: "set_bot_difficulty", player_id: botId, bot_difficulty });
      return;
    }
    const rmBtn = e.target.closest(".lobby-bot-remove");
    if (rmBtn && !rmBtn.classList.contains("hidden")) {
      send({ type: "remove_bot", player_id: botId });
    }
  });
  const boardThreshold = $("board-threshold");
  if (boardThreshold) {
    boardThreshold.dataset.boardLast = boardThreshold.value;
    boardThreshold.addEventListener("keydown", (e) => {
      if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
      e.preventDefault();
      nudgeBoardThreshold(e.key === "ArrowUp" ? BOARD_THRESHOLD_NUDGE : -BOARD_THRESHOLD_NUDGE);
      sendLobbySettings();
    });
    boardThreshold.addEventListener("input", (e) => {
      if (!isTypedBoardInput(e)) {
        const prev = Number(boardThreshold.dataset.boardLast);
        const next = Number(boardThreshold.value);
        if (Number.isFinite(prev) && Number.isFinite(next) && Math.abs(next - prev) === 1) {
          const nudged = prev + (next - prev) * BOARD_THRESHOLD_NUDGE;
          setBoardThresholdValue(boardThreshold, Math.max(0, nudged));
        }
      }
      boardThreshold.dataset.boardLast = boardThreshold.value;
    });
    boardThreshold.addEventListener("change", () => {
      if (String(boardThreshold.value).trim() === "") {
        setBoardThresholdValue(boardThreshold, defaultBoardThreshold());
      } else {
        boardThreshold.dataset.boardLast = boardThreshold.value;
      }
      sendLobbySettings();
    });
  }
  const winScoreInput = $("win-score");
  if (winScoreInput) {
    winScoreInput.dataset.winLast = winScoreInput.value;
    winScoreInput.addEventListener("keydown", (e) => {
      if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
      e.preventDefault();
      nudgeWinScore(e.key === "ArrowUp" ? WIN_SCORE_NUDGE : -WIN_SCORE_NUDGE);
      sendLobbySettings();
    });
    winScoreInput.addEventListener("input", (e) => {
      if (!isTypedBoardInput(e)) {
        const prev = Number(winScoreInput.dataset.winLast);
        const next = Number(winScoreInput.value);
        if (Number.isFinite(prev) && Number.isFinite(next) && Math.abs(next - prev) === 1) {
          const nudged = prev + (next - prev) * WIN_SCORE_NUDGE;
          setWinScoreValue(winScoreInput, Math.max(1, nudged));
        }
      }
      winScoreInput.dataset.winLast = winScoreInput.value;
    });
    winScoreInput.addEventListener("change", () => {
      if (String(winScoreInput.value).trim() === "") {
        setWinScoreValue(winScoreInput, DEFAULT_WIN_SCORE);
      } else {
        winScoreInput.dataset.winLast = winScoreInput.value;
      }
      sendLobbySettings();
    });
  }

  setInterval(renderTimer, 250);
  setInterval(requestSync, 1_000);

  const onForeground = () => {
    if (document.visibilityState === "visible") resumeIfNeeded();
  };
  document.addEventListener("visibilitychange", onForeground);
  window.addEventListener("pageshow", (ev) => {
    if (ev.persisted) dropSocket();
    onForeground();
  });
  window.addEventListener("online", onForeground);

  if (code && state.playerName) resumeIfNeeded();
}

boot();
