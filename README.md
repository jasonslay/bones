# Bones

A multiplayer web dice table for **Bones** (5 dice) and **Farkle** (6 dice). Create a room, pick a game and board threshold, copy the invite link (`/g/ABC12`), and roll.

## Run

```bash
cargo run --release
```

Binds to `0.0.0.0:8080` by default (`BONES_ADDR` to override). Open that host from other devices on the network.

Set `VALKEY_URL` (e.g. `redis://127.0.0.1:6379/`) so room state is shared across processes; without it, rooms live in memory on that instance only. Production uses Valkey 8 in the `bones` namespace (`valkey/valkey:8-alpine`).

Scoring rules in `src/scoring.rs` and `web/scoring.js` are kept in sync via `fixtures/scoring.json` (`cargo test scoring_fixtures_match_rust`, `node scripts/check-scoring-fixtures.mjs`).

Invite links always include the room code, e.g. `http://10.1.20.28:8080/g/ABC12`.

Production: [https://bones.jtslay.com](https://bones.jtslay.com). Images publish to `ghcr.io/jasonslay/bones`; CI pins the short SHA tag in [jts-pi-cluster](https://github.com/jasonslay/jts-pi-cluster) so Argo CD rolls out on each main build.

## Stack

- Rust 2024, **Bevy 0.19.1** (headless rooms/turns)
- Axum HTTP + WebSocket
- Static UI in `web/`

## Rules (summary)

- Host picks **Bones** or **Farkle** in the lobby, the score needed to get on the board (defaults: 1,000 / 500), and can set or disable idle forfeit (off by default).
- 1s = 100, 5s = 50; 3 of a kind = face × 100 (three 1s = 1000); 4 of a kind = 2× three-of-a-kind; Farkle 5 of a kind = 3×.
- A full set wins instantly: Bones five of a kind, Farkle six of a kind.
- Farkle extras: three pairs = 1500, straight 1–6 = 1500, two triplets = 2500.
- Host sets the game limit (default **10,000**, at least 2× the on-the-board minimum). First to that score **exactly** wins.
- **Mulligan:** If you are not yet on the board and your turn’s opening roll scores nothing, the server automatically re-rolls that hand once. A second blank busts. Players already on the board never get a mulligan, and it does not apply to mid-turn remaining-dice rolls or hot-dice full re-rolls.
- Once on the board, you may always steal leftover dice from the player before you — even if that would go over the limit. An overshooting steal still rolls: a scoring die busts you and burns the bank (so you can block a win); a bust returns the points to the previous player.
