# Bones

[![CI](https://github.com/jasonslay/bones/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/jasonslay/bones/actions/workflows/ci.yml)
[![Build and push to GHCR](https://github.com/jasonslay/bones/actions/workflows/docker-publish.yml/badge.svg?branch=main)](https://github.com/jasonslay/bones/actions/workflows/docker-publish.yml)
[![MIT license](https://img.shields.io/github/license/jasonslay/bones)](LICENSE)
[![Rust 1.100.1](https://img.shields.io/badge/rust-1.100.1-orange?logo=rust)](rust-toolchain.toml)
[![production](https://img.shields.io/website?url=https%3A%2F%2Fbones.jtslay.com&label=bones.jtslay.com)](https://bones.jtslay.com)

A multiplayer web dice table for **Bones** (5 dice) and **Farkle** (6 dice). Create a room, pick a game and board threshold, copy the invite link (`/g/ABC12`), and roll.

## Run

```bash
cargo run --release
```

Binds to `0.0.0.0:8080` by default. Open that host from other devices on the network. Invite links include the room code, e.g. `http://10.1.20.28:8080/g/ABC12`.

Production: [https://bones.jtslay.com](https://bones.jtslay.com). Images publish to `ghcr.io/jasonslay/bones`; CI pins the short SHA tag in [jts-pi-cluster](https://github.com/jasonslay/jts-pi-cluster) so Argo CD rolls out on each main build.

## Configuration

| Variable | Default | Purpose |
|----------|---------|---------|
| `BONES_ADDR` | `0.0.0.0:8080` | HTTP/WebSocket listen address |
| `BONES_WEB_DIR` | `./web` (or crate `web/`) | Static UI root |
| `VALKEY_URL` | *(unset)* | Shared room state, e.g. `valkey://127.0.0.1:6379/`. Without it, rooms live in memory on that process only. Prod uses Valkey 8 (`valkey/valkey:8-alpine`) in the `bones` namespace. |
| `RUST_LOG` | `bones=info,tower_http=info` | Tracing filter |
| `PUSHOVER_API_TOKEN` / `PUSHOVER_USER_KEY` | *(unset)* | Optional in-game bug reports via Pushover |
| `BONES_CF_ACCESS_TEAM` | *(unset)* | Zero Trust **authentication domain** hostname (Zero Trust → Settings → Custom pages: e.g. `blog-3c9-pages` → `https://blog-3c9-pages.cloudflareaccess.com`). Not the zone name. With `BONES_CF_ACCESS_AUD`, enables `/admin` and validates `Cf-Access-Jwt-Assertion`. |
| `BONES_CF_ACCESS_AUD` | *(unset)* | Application Audience (AUD) tag from the Cloudflare Access app that protects `/admin*`. |
| `BONES_ADMIN_EMAIL` | *(required with CF Access vars)* | After JWT validation, only this email may use admin (defense in depth beside the Access policy). |
| `BONES_ADMIN_TIMEZONE` | `America/Denver` | IANA timezone for the admin auto-refresh clock (24-hour, with short zone name). |

Protect **`bones.jtslay.com/admin*`** in Cloudflare Zero Trust with an email (or other) allow policy. Access injects the JWT header; the server verifies signature, `aud`, and that the JWT email matches `BONES_ADMIN_EMAIL`.

The production **scratch** image ships `/etc/ssl/certs/ca-certificates.crt` and sets `SSL_CERT_FILE`; reqwest’s rustls platform verifier loads roots from that file (no extra TLS wiring in app code).
| `BONES_BOT_DELAY_MS` | `900` | Pause between bot actions (server-side) so turns are visible in the UI |

## Develop

Pull requests and pushes to `main` run **CI** (`.github/workflows/ci.yml`): `cargo test`, `cargo clippy -- -D warnings`, `cargo fmt --check`, and the scoring fixture check below. Docker images build on `main` via `.github/workflows/docker-publish.yml`; that workflow bumps **jts-pi-cluster** and polls `https://bones.jtslay.com/readyz` after deploy.

**Git hooks (recommended):** [Lefthook](https://github.com/evilmartians/lefthook) runs `cargo fmt` before each commit (and re-stages formatted `.rs` files) and `cargo fmt --check` before each push. Once per clone:

```bash
./scripts/setup-dev.sh
# or: lefthook install
```

```bash
cargo test
cargo clippy -- -D warnings
cargo fmt --all -- --check
node scripts/check-scoring-fixtures.mjs
node --test tests/turn-controls.test.mjs
```

**Tests:** Unit tests live next to the code as `src/<module>/tests.rs` (e.g. `src/game/tests.rs`). Integration tests are under `tests/` (fixture JSON parity is `tests/scoring_fixtures.rs`).

**Scoring:** The server enforces rules in `src/scoring/mod.rs`. The browser only mirrors them for UI hints in `web/scoring.js`. Both must match `fixtures/scoring.json` — add or change cases there whenever you touch rules, then run `cargo test scoring_fixtures_match_rust` and the Node script (CI runs both).

CI runs the Valkey store integration test against a `valkey/valkey:8-alpine` service container. To run it locally:

```bash
export VALKEY_URL=valkey://127.0.0.1:6379/
cargo test create_update_and_conflict -- --include-ignored
```

## Table recovery and updates

- Reopening a table in the same browser reclaims the saved seat. A disconnected host has 60 seconds to reconnect before another connected, non-forfeited human takes over. Leaving or forfeiting transfers hosting immediately if another eligible human is present. This does not change the idle-forfeit setting.
- Rooms expire after an hour without changes. In Valkey mode, writes use the table identity and version to check for conflicts before broadcasting. Replicas follow published changes and recheck locally occupied rooms every 20 seconds to recover missed updates.
- WebSocket clients receive a full `state` on entry. Sending `{"type":"sync","version":N}` opts into incremental play logs: a matching version needs no reply, otherwise the server sends a snapshot. If `log_after` is present on a subsequent state, append `event_log` to the matching sequence and retain the last 120 entries. If the version or sequence skips, request a full snapshot with `{"type":"sync"}`. Clients that never send a version continue receiving complete logs.

## Stack

- Rust 2024 (toolchain in `rust-toolchain.toml`), **Bevy 0.20** (headless rooms/turns)
- Axum HTTP + WebSocket
- Static UI in `web/` (`app.js`, `scoring.js`)

## Rules (summary)

- Host picks **Bones** or **Farkle** in the lobby, the score needed to get on the board (defaults: 1,000 / 500), and can set or disable idle forfeit (off by default).
- 1s = 100, 5s = 50; 3 of a kind = face × 100 (three 1s = 1000); 4 of a kind = 2× three-of-a-kind; Farkle 5 of a kind = 3×.
- A full set wins instantly: Bones five of a kind, Farkle six of a kind.
- Farkle extras: three pairs = 1500, straight 1–6 = 1500, two triplets = 2500.
- Host sets the game limit (default **10,000**, a positive multiple of 50 and at least 2× the on-the-board minimum). Banking **exactly** that score wins, including on the first bank. If all scoring choices would overshoot, the roll busts.
- Roll shows how many dice you'll throw, and Bank previews the turn total. If you're short of the opening minimum, Bank stays disabled and shows how many more points you need. Turn on **Game settings → Show bust odds** for the chance of busting on the next roll or steal, including the exact-score limit and any opening mulligan. This preference is saved on your device.
- **Mulligan:** If you are not yet on the board and your turn’s opening roll scores nothing, the server automatically re-rolls that hand once. A second blank busts. Players already on the board never get a mulligan, and it does not apply to mid-turn remaining-dice rolls or hot-dice full re-rolls.
- Once on the board, you may always steal leftover dice from the player before you — even if that would go over the limit. An overshooting steal still rolls: a scoring die busts you and burns the bank (so you can block a win); a bust returns the points to the previous player.
- Bots use only the dice and scores on the table. **Easy** keeps the smallest scoring dice and banks early. **Normal** takes the biggest legal score, banks a short or solid turn, and steals when the leftover dice beat a fresh roll. **Hard** chooses keeps with a three-roll lookahead, banks with the next player's steal in mind, and will steal to deny a bank that leaves the leader near the win.