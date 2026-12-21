use crate::game::{GameRooms, Player, Room, generate_code};
use crate::protocol::{ClientMessage, GamePhase, ServerMessage, invite_path};
use crate::store::{StoreEvent, StoreRef};
use bevy::prelude::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

pub type OutboundMap = Arc<Mutex<HashMap<Uuid, Outbox>>>;
pub type PlayerRooms = Arc<Mutex<HashMap<Uuid, String>>>;

pub struct Outbox {
    pub tx: mpsc::UnboundedSender<ServerMessage>,
    cursor: Option<LogCursor>,
}

impl From<mpsc::UnboundedSender<ServerMessage>> for Outbox {
    fn from(tx: mpsc::UnboundedSender<ServerMessage>) -> Self {
        Self { tx, cursor: None }
    }
}

struct LogCursor {
    table: Uuid,
    version: u64,
    seq: u64,
}

impl LogCursor {
    fn new(room: &Room) -> Self {
        Self {
            table: room.log_token,
            version: room.version,
            seq: room.event_log().last().map_or(0, |e| e.seq),
        }
    }

    fn advance(&mut self, room: &Room) -> Option<u64> {
        let next = Self::new(room);
        // Send a snapshot at table boundaries, on rematch and across gaps.
        let contiguous = self.table == next.table
            && self.version + 1 == next.version
            && self.seq <= next.seq
            && room
                .event_log()
                .first()
                .is_none_or(|e| e.seq <= self.seq + 1);
        let after = contiguous.then_some(self.seq);
        *self = next;
        after
    }
}

/// How long the Bevy thread may sleep while still refreshing `/readyz`.
pub const BEVY_IDLE_WAKE: Duration = Duration::from_millis(400);
const ROOM_TTL_MS: u64 = crate::store::ROOM_TTL_SECS * 1_000;
const HOST_GRACE_MS: u64 = 60_000;

#[derive(Component)]
struct LastChange(u64);

#[derive(Component)]
struct RetryAt(u64);

fn can_run(world: &World, entity: Entity, now: u64) -> bool {
    world.get::<RetryAt>(entity).is_none_or(|at| now >= at.0)
}

#[derive(Resource, Default)]
struct Maintenance {
    next_sweep_ms: u64,
    pending_disconnects: Vec<(String, Uuid)>,
}

#[derive(Clone)]
pub struct Wake {
    inner: Arc<(Mutex<bool>, Condvar)>,
}

impl Default for Wake {
    fn default() -> Self {
        Self::new()
    }
}

impl Wake {
    pub fn new() -> Self {
        Self {
            inner: Arc::new((Mutex::new(false), Condvar::new())),
        }
    }

    pub fn notify(&self) {
        let (lock, cvar) = &*self.inner;
        let mut signaled = lock.lock().unwrap_or_else(|e| e.into_inner());
        *signaled = true;
        cvar.notify_one();
    }

    pub fn wait_timeout(&self, timeout: Duration) {
        let (lock, cvar) = &*self.inner;
        let mut signaled = lock.lock().unwrap_or_else(|e| e.into_inner());
        if !*signaled {
            signaled = match cvar.wait_timeout(signaled, timeout) {
                Ok((guard, _)) => guard,
                Err(err) => err.into_inner().0,
            };
        }
        *signaled = false;
    }
}

#[derive(Resource, Clone)]
pub struct NetChannels {
    pub commands: Arc<Mutex<Vec<NetCommand>>>,
    pub outbound: OutboundMap,
    pub player_rooms: PlayerRooms,
    pub disconnects: Arc<Mutex<Vec<Uuid>>>,
    pub remote_events: Arc<Mutex<Vec<StoreEvent>>>,
    pub shutdown: watch::Sender<bool>,
    pub store: Option<StoreRef>,
    pub bevy_tick_ms: Arc<AtomicU64>,
    pub wake: Wake,
    pub log_lookups: Arc<Mutex<Vec<crate::gamelog::LogLookup>>>,
    pub admin_queue: crate::admin::AdminQueue,
}

impl NetChannels {
    pub fn notify_bevy(&self) {
        self.wake.notify();
    }

    pub fn has_pending(&self) -> bool {
        if *self.shutdown.borrow() {
            return true;
        }
        self.commands.lock().ok().is_some_and(|q| !q.is_empty())
            || self.disconnects.lock().ok().is_some_and(|q| !q.is_empty())
            || self
                .remote_events
                .lock()
                .ok()
                .is_some_and(|q| !q.is_empty())
            || self.admin_queue.has_pending()
    }
}

pub fn timeout_due(world: &World) -> bool {
    let now = crate::game::now_ms();
    world
        .resource::<GameRooms>()
        .by_code
        .values()
        .any(|entity| {
            can_run(world, *entity, now)
                && world
                    .get::<Room>(*entity)
                    .filter(|r| r.acting_player().is_some_and(|p| !p.is_bot))
                    .and_then(|room| room.action_deadline_ms)
                    .is_some_and(|deadline| now >= deadline)
        })
}

pub fn bot_due(world: &World) -> bool {
    let now = crate::game::now_ms();
    world
        .resource::<GameRooms>()
        .by_code
        .values()
        .any(|entity| {
            can_run(world, *entity, now)
                && world
                    .get::<Room>(*entity)
                    .and_then(|room| room.bot_action_at_ms)
                    .is_some_and(|deadline| now >= deadline)
        })
}

pub fn next_idle_wait(world: &World) -> Duration {
    let now = crate::game::now_ms();
    let remaining = world
        .resource::<GameRooms>()
        .by_code
        .values()
        .filter_map(|entity| {
            let room = world.get::<Room>(*entity)?;
            room.action_deadline_ms
                .into_iter()
                .chain(room.bot_action_at_ms)
                .min()
        })
        .min()
        .map(|deadline| deadline.saturating_sub(now));
    match remaining {
        None | Some(0) => BEVY_IDLE_WAKE,
        Some(ms) => Duration::from_millis(ms.min(BEVY_IDLE_WAKE.as_millis() as u64).max(1)),
    }
}

pub struct NetCommand {
    pub player_id: Uuid,
    pub msg: ClientMessage,
}

pub struct BonesGamePlugin;

impl Plugin for BonesGamePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<GameRooms>()
            .init_resource::<Maintenance>()
            .add_systems(
                Update,
                (
                    touch_heartbeat,
                    process_net_commands,
                    process_log_lookups,
                    run_bot_turns,
                    check_forfeit_timeouts,
                    exit_on_shutdown,
                )
                    .chain(),
            );
    }
}

fn process_log_lookups(world: &mut World) {
    let channels = world.resource::<NetChannels>().clone();
    let mut pending = Vec::new();
    if let Ok(mut q) = channels.log_lookups.lock() {
        pending.append(&mut *q);
    }
    for req in pending {
        let log = lookup_room_log(world, &req.code, req.token);
        let _ = req.reply.send(log);
    }
}

fn lookup_room_log(
    world: &mut World,
    code: &str,
    token: Uuid,
) -> Option<crate::protocol::GameLogPublic> {
    let rooms = world.resource::<GameRooms>();
    let entity = rooms.by_code.get(&code.to_uppercase()).copied()?;
    let room = world.get::<Room>(entity)?;
    if room.log_token != token {
        return None;
    }
    Some(room.public_log())
}

fn process_net_commands(world: &mut World) {
    let channels = world.resource::<NetChannels>().clone();
    crate::admin::drain_admin_ops(world, &channels.admin_queue);
    apply_remote_events(world, &channels);
    maintain_rooms(world, &channels, crate::game::now_ms());

    let mut batch = Vec::new();
    if let Ok(mut guard) = channels.commands.lock() {
        batch.append(&mut *guard);
    }

    let mut disconnected = Vec::new();
    if let Ok(mut guard) = channels.disconnects.lock() {
        disconnected.append(&mut *guard);
    }
    for cmd in batch {
        handle_command(world, &channels, cmd.player_id, cmd.msg);
    }
    // A socket may have queued a join just before closing.
    for player_id in disconnected {
        mark_disconnected(world, &channels, player_id);
    }
}

fn handle_command(world: &mut World, channels: &NetChannels, player_id: Uuid, msg: ClientMessage) {
    match msg {
        ClientMessage::CreateGame { name, seat_key } => {
            let name = sanitize_name(&name);
            let player = Player {
                id: player_id,
                seat_key,
                name,
                score: 0,
                on_board: false,
                connected: true,
                forfeited: false,
                is_bot: false,
                bot_difficulty: crate::protocol::BotDifficulty::Normal,
            };
            let Some(code) = insert_new_room(world, channels, player) else {
                send(
                    channels,
                    player_id,
                    ServerMessage::Error {
                        message: "Could not create a room".into(),
                    },
                );
                return;
            };
            vacate_seat(world, channels, seat_key, Some(&code));
            track_membership(channels, player_id, &code);
            send(
                channels,
                player_id,
                ServerMessage::GameCreated {
                    code: code.clone(),
                    player_id,
                    invite_path: invite_path(&code),
                },
            );
            broadcast_room(world, channels, &code);
        }
        ClientMessage::JoinGame {
            code,
            name,
            seat_key,
        } => {
            let code = code.trim().to_uppercase();
            let name = sanitize_name(&name);
            join_or_reclaim(world, channels, player_id, &code, name, seat_key);
        }
        ClientMessage::StartGame => {
            with_room_mut(world, channels, player_id, |room| {
                if player_id != room.host_id {
                    Err("Only the host can start".into())
                } else {
                    room.start()
                }
            });
        }
        ClientMessage::UpdateSettings {
            mode,
            idle_timeout_secs,
            board_threshold,
            win_score,
            shuffle_player_order,
        } => {
            with_room_mut(world, channels, player_id, |room| {
                if player_id != room.host_id {
                    Err("Only the host can change settings".into())
                } else {
                    let threshold =
                        board_threshold.unwrap_or_else(|| mode.default_board_threshold());
                    room.update_settings(
                        mode,
                        idle_timeout_secs,
                        threshold,
                        win_score,
                        shuffle_player_order,
                    )
                }
            });
        }
        ClientMessage::Roll { indices } => {
            with_room_mut(world, channels, player_id, |room| {
                room.roll(player_id, indices)
            });
        }
        ClientMessage::Select { indices } => {
            with_room_mut(world, channels, player_id, |room| {
                room.select(player_id, indices)
            });
        }
        ClientMessage::Keep { indices } => {
            with_room_mut(world, channels, player_id, |room| {
                room.keep(player_id, indices)
            });
        }
        ClientMessage::Bank { indices } => {
            with_room_mut(world, channels, player_id, |room| {
                room.bank(player_id, indices)
            });
        }
        ClientMessage::Steal => {
            with_room_mut(world, channels, player_id, |room| room.steal(player_id));
        }
        ClientMessage::DeclineSteal => {
            with_room_mut(world, channels, player_id, |room| {
                room.decline_steal(player_id)
            });
        }
        ClientMessage::EndGame => {
            with_room_mut(world, channels, player_id, |room| room.end_game(player_id));
        }
        ClientMessage::Forfeit => {
            with_room_mut(world, channels, player_id, |room| {
                room.forfeit(player_id, crate::game::ForfeitCause::Manual)
            });
        }
        ClientMessage::Rematch => {
            with_room_mut(world, channels, player_id, |room| room.rematch(player_id));
        }
        ClientMessage::LeaveGame => {
            leave_player(world, channels, player_id);
        }
        ClientMessage::Sync { version } => {
            resync_player(world, channels, player_id, version);
        }
        ClientMessage::AddBot => {
            with_room_mut(world, channels, player_id, |room| {
                if player_id != room.host_id {
                    Err("Only the host can add bots".into())
                } else {
                    room.add_bot()
                }
            });
        }
        ClientMessage::RemoveBot { player_id: bot_id } => {
            with_room_mut(world, channels, player_id, |room| {
                room.remove_bot(player_id, bot_id)
            });
        }
        ClientMessage::SetBotDifficulty {
            player_id: bot_id,
            bot_difficulty,
        } => {
            with_room_mut(world, channels, player_id, |room| {
                room.set_bot_difficulty(player_id, bot_id, bot_difficulty)
            });
        }
        ClientMessage::Pong => {}
    }
}

fn leave_player(world: &mut World, channels: &NetChannels, player_id: Uuid) {
    let seat_key = {
        let code = channels
            .player_rooms
            .lock()
            .ok()
            .and_then(|m| m.get(&player_id).cloned());
        let Some(code) = code else {
            return;
        };
        let entity = world.resource::<GameRooms>().by_code.get(&code).copied();
        let Some(entity) = entity else {
            return;
        };
        world.get::<Room>(entity).and_then(|room| {
            room.player_index(player_id)
                .map(|i| room.players[i].seat_key)
        })
    };
    if let Some(seat_key) = seat_key {
        vacate_seat(world, channels, seat_key, None);
    }
}

fn vacate_seat(world: &mut World, channels: &NetChannels, seat_key: Uuid, keep_code: Option<&str>) {
    if let Some(store) = &channels.store
        && let Ok(Some(code)) = store.get_seat(seat_key)
        && keep_code != Some(code.as_str())
    {
        let _ = load_store_room(world, store, &code);
    }

    let targets: Vec<(String, Entity)> = world
        .resource::<GameRooms>()
        .by_code
        .iter()
        .filter(|(code, _)| keep_code != Some(code.as_str()))
        .map(|(code, entity)| (code.clone(), *entity))
        .collect();

    for (code, entity) in targets {
        let Some(room) = world.get::<Room>(entity) else {
            continue;
        };
        if room.seat_index(seat_key).is_none() {
            continue;
        }
        let mut next = room.clone();
        let Some((old_id, empty)) = next.vacate_seat(seat_key) else {
            continue;
        };
        if let Err(message) = commit_room(world, channels, next) {
            send(channels, old_id, ServerMessage::Error { message });
            continue;
        }
        if let Ok(mut map) = channels.player_rooms.lock()
            && map.get(&old_id).is_some_and(|c| c == &code)
        {
            map.remove(&old_id);
        }
        if let Some(store) = &channels.store
            && keep_code.is_none()
        {
            let _ = store.del_seat(seat_key);
        }
        if !empty {
            broadcast_room(world, channels, &code);
        }
    }
}

fn track_membership(channels: &NetChannels, player_id: Uuid, code: &str) {
    if let Ok(mut map) = channels.player_rooms.lock() {
        map.insert(player_id, code.to_string());
    }
}

fn join_or_reclaim(
    world: &mut World,
    channels: &NetChannels,
    player_id: Uuid,
    code: &str,
    name: String,
    seat_key: Uuid,
) {
    if let Some(store) = &channels.store {
        match load_store_room(world, store, code) {
            Ok(Some(_)) => {}
            Ok(None) => {
                send(
                    channels,
                    player_id,
                    ServerMessage::Error {
                        message: "Game not found".into(),
                    },
                );
                return;
            }
            Err(err) => {
                send(channels, player_id, ServerMessage::Error { message: err });
                return;
            }
        }
    }

    let entity = {
        let rooms = world.resource::<GameRooms>();
        rooms.by_code.get(code).copied()
    };
    let Some(entity) = entity else {
        send(
            channels,
            player_id,
            ServerMessage::Error {
                message: "Game not found".into(),
            },
        );
        return;
    };

    let mut next = world.get::<Room>(entity).unwrap().clone();
    let result = if next.seat_index(seat_key).is_some() {
        next.reclaim_seat(seat_key, player_id, name).map(|_| ())
    } else if next.phase == GamePhase::Lobby {
        if next.players.len() >= crate::protocol::MAX_PLAYERS {
            Err("Game is full".into())
        } else {
            next.players.push(Player {
                id: player_id,
                seat_key,
                name,
                score: 0,
                on_board: false,
                connected: true,
                forfeited: false,
                bot_difficulty: crate::protocol::BotDifficulty::Normal,
                is_bot: false,
            });
            next.status_message = format!(
                "{} joined — {} player(s).",
                next.players.last().unwrap().name,
                next.players.len()
            );
            Ok(())
        }
    } else {
        Err("Game already in progress".into())
    };

    if next
        .host_grace_until_ms
        .is_none_or(|t| t <= crate::game::now_ms())
    {
        next.ensure_human_host();
    }
    if let Err(message) = result.and_then(|()| commit_room(world, channels, next)) {
        send(channels, player_id, ServerMessage::Error { message });
        return;
    }

    vacate_seat(world, channels, seat_key, Some(code));
    if let Some(store) = &channels.store
        && let Err(err) = store.set_seat(seat_key, code)
    {
        tracing::warn!("valkey seat: {err}");
    }
    track_membership(channels, player_id, code);
    send(
        channels,
        player_id,
        ServerMessage::Joined {
            code: code.to_string(),
            player_id,
            invite_path: invite_path(code),
        },
    );
    broadcast_room(world, channels, code);
}

fn with_room_mut(
    world: &mut World,
    channels: &NetChannels,
    player_id: Uuid,
    f: impl FnOnce(&mut Room) -> Result<(), String>,
) {
    let code = {
        channels
            .player_rooms
            .lock()
            .ok()
            .and_then(|m| m.get(&player_id).cloned())
    };
    let Some(code) = code else {
        send(
            channels,
            player_id,
            ServerMessage::Error {
                message: "You are not in a game".into(),
            },
        );
        return;
    };
    if let Some(store) = &channels.store {
        match load_store_room(world, store, &code) {
            Ok(Some(_)) => {}
            Ok(None) => {
                send(
                    channels,
                    player_id,
                    ServerMessage::Error {
                        message: "Game not found".into(),
                    },
                );
                return;
            }
            Err(err) => {
                send(channels, player_id, ServerMessage::Error { message: err });
                return;
            }
        }
    }
    let entity = {
        let rooms = world.resource::<GameRooms>();
        rooms.by_code.get(&code).copied()
    };
    let Some(entity) = entity else {
        send(
            channels,
            player_id,
            ServerMessage::Error {
                message: "Game not found".into(),
            },
        );
        return;
    };

    let mut next = world.get::<Room>(entity).unwrap().clone();
    let result = f(&mut next).and_then(|()| {
        next.schedule_bot_turn(crate::bot::schedule_delay_ms(&next));
        commit_room(world, channels, next)
    });

    if let Err(message) = result {
        send(channels, player_id, ServerMessage::Error { message });
        return;
    }
    broadcast_room(world, channels, &code);
}

fn sanitize_name(name: &str) -> String {
    let trimmed: String = name.chars().filter(|c| !c.is_control()).take(20).collect();
    let trimmed = trimmed.trim();
    if trimmed.is_empty() {
        "Player".into()
    } else {
        trimmed.to_string()
    }
}

fn insert_new_room(world: &mut World, channels: &NetChannels, player: Player) -> Option<String> {
    let seat_key = player.seat_key;
    for _ in 0..16 {
        let code = generate_code();
        if world.resource::<GameRooms>().by_code.contains_key(&code) {
            continue;
        }
        let room = Room::new(code.clone(), player.clone());
        if let Some(store) = &channels.store {
            match store.create(&room) {
                Ok(true) => {
                    let _ = store.set_seat(seat_key, &code);
                }
                Ok(false) => continue,
                Err(err) => {
                    tracing::warn!("valkey create: {err}");
                    return None;
                }
            }
        }
        upsert_room(world, room);
        return Some(code);
    }
    None
}

fn upsert_room(world: &mut World, room: Room) -> Entity {
    let code = room.code.clone();
    let changed = LastChange(crate::game::now_ms());
    if let Some(entity) = world.resource::<GameRooms>().by_code.get(&code).copied() {
        // Reclaims replace connection IDs, including on another replica.
        if let Some(previous) = world.get::<Room>(entity)
            && let Ok(mut map) = world.resource::<NetChannels>().player_rooms.lock()
        {
            for player in &previous.players {
                if room.player_index(player.id).is_none() && map.get(&player.id) == Some(&code) {
                    map.remove(&player.id);
                }
            }
        }
        world
            .entity_mut(entity)
            .remove::<RetryAt>()
            .insert((room, changed));
        entity
    } else {
        let entity = world.spawn((room, changed)).id();
        world
            .resource_mut::<GameRooms>()
            .by_code
            .insert(code, entity);
        entity
    }
}

fn delete_local_room(world: &mut World, code: &str) {
    if let Some(entity) = world.resource_mut::<GameRooms>().by_code.remove(code) {
        world.despawn(entity);
    }
    let channels = world.resource::<NetChannels>();
    if let Ok(mut map) = channels.player_rooms.lock() {
        map.retain(|pid, table| {
            if table == code {
                send(
                    channels,
                    *pid,
                    ServerMessage::Error {
                        message: "Game not found".into(),
                    },
                );
                return false;
            }
            true
        });
    }
}

fn load_store_room(
    world: &mut World,
    store: &StoreRef,
    code: &str,
) -> Result<Option<Entity>, String> {
    match store.get(code)? {
        Some(room) => {
            if let Some(&entity) = world.resource::<GameRooms>().by_code.get(code)
                && world.get::<Room>(entity).is_some_and(|local| {
                    local.log_token == room.log_token && local.version >= room.version
                })
            {
                return Ok(Some(entity));
            }
            let entity = upsert_room(world, room);
            broadcast_room(world, world.resource::<NetChannels>(), code);
            Ok(Some(entity))
        }
        None => {
            delete_local_room(world, code);
            Ok(None)
        }
    }
}

/// Never expose a speculative roll, seat, or score. A conflicting command
/// must be reconsidered against the winning state, not silently replayed.
fn commit_room(world: &mut World, channels: &NetChannels, mut next: Room) -> Result<(), String> {
    if let Some(store) = &channels.store {
        match store.update(&mut next) {
            Ok(true) => {}
            Ok(false) => {
                let _ = load_store_room(world, store, &next.code);
                return Err("Table changed — please try again".into());
            }
            Err(err) => {
                tracing::warn!("valkey update {}: {err}", next.code);
                return Err("Could not save to the table — please try again".into());
            }
        }
    } else {
        next.version += 1;
    }
    if next.players.is_empty() {
        // The last player left intentionally; don't report an expired table.
        if let Ok(mut map) = channels.player_rooms.lock() {
            map.retain(|_, code| *code != next.code);
        }
        delete_local_room(world, &next.code);
    } else {
        upsert_room(world, next);
    }
    Ok(())
}

fn apply_remote_events(world: &mut World, channels: &NetChannels) {
    let mut events = Vec::new();
    if let Ok(mut q) = channels.remote_events.lock() {
        events.append(&mut *q);
    }
    for event in events {
        match event {
            StoreEvent::Upsert { room } => {
                let code = room.code.clone();
                let local = world
                    .resource::<GameRooms>()
                    .by_code
                    .get(&code)
                    .and_then(|e| world.get::<Room>(*e));
                if let Some(local) = local {
                    if local.log_token != room.log_token {
                        // Codes are reusable. Ask the store which table is current.
                        if let Some(store) = &channels.store {
                            let _ = load_store_room(world, store, &code);
                        }
                        continue;
                    }
                    if local.version >= room.version {
                        continue;
                    }
                }
                upsert_room(world, *room);
                broadcast_room(world, channels, &code);
            }
            StoreEvent::Delete { code } => {
                if let Some(store) = &channels.store {
                    let _ = load_store_room(world, store, &code);
                } else {
                    delete_local_room(world, &code);
                }
            }
        }
    }
}

fn maintain_rooms(world: &mut World, channels: &NetChannels, now: u64) {
    let mut maintenance = world.resource_mut::<Maintenance>();
    if now < maintenance.next_sweep_ms {
        return;
    }
    maintenance.next_sweep_ms = now + 1_000;
    for (code, id) in std::mem::take(&mut maintenance.pending_disconnects) {
        disconnect_seat(world, channels, code, id);
    }
    let expired: Vec<_> = world
        .query::<(&Room, &LastChange)>()
        .iter(world)
        .filter(|(_, changed)| now.saturating_sub(changed.0) >= ROOM_TTL_MS)
        .map(|(room, _)| room.code.clone())
        .collect();
    for code in expired {
        if let Some(store) = &channels.store {
            // A missed pub/sub event must not evict a live table.
            if let Ok(Some(entity)) = load_store_room(world, store, &code) {
                world.entity_mut(entity).insert(LastChange(now));
            }
        } else {
            delete_local_room(world, &code);
        }
    }
    let handoffs: Vec<_> = world
        .query::<(Entity, &Room)>()
        .iter(world)
        .filter(|(_, room)| {
            room.host_grace_until_ms
                .is_some_and(|deadline| deadline <= now)
                && room
                    .players
                    .iter()
                    .any(|p| !p.is_bot && p.connected && !p.forfeited)
        })
        .map(|(entity, room)| (entity, room.clone()))
        .collect();
    for (entity, mut room) in handoffs {
        if room.ensure_human_host() {
            commit_scheduled(world, channels, entity, room);
        }
    }
}

fn player_room_code(channels: &NetChannels, player_id: Uuid) -> Option<String> {
    channels
        .player_rooms
        .lock()
        .ok()
        .and_then(|m| m.get(&player_id).cloned())
}

fn resync_player(world: &mut World, channels: &NetChannels, player_id: Uuid, version: Option<u64>) {
    let Some(code) = player_room_code(channels, player_id) else {
        return;
    };
    let has_local = world.resource::<GameRooms>().by_code.contains_key(&code);
    if !has_local && let Some(store) = &channels.store {
        match load_store_room(world, store, &code) {
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => return,
        }
    }
    let Some(entity) = world.resource::<GameRooms>().by_code.get(&code).copied() else {
        return;
    };
    let Some(room) = world.get::<Room>(entity) else {
        return;
    };
    if let Ok(mut map) = channels.outbound.lock()
        && let Some(outbox) = map.get_mut(&player_id)
        && (version.is_some() || outbox.cursor.is_some())
    {
        outbox.cursor = Some(LogCursor::new(room));
    }
    if version == Some(room.version) {
        return;
    }
    send(
        channels,
        player_id,
        ServerMessage::State(Box::new(room.view_for(player_id))),
    );
}

fn send(channels: &NetChannels, player_id: Uuid, msg: ServerMessage) {
    if let Ok(map) = channels.outbound.lock()
        && let Some(outbox) = map.get(&player_id)
    {
        let _ = outbox.tx.send(msg);
    }
}

pub fn broadcast_room(world: &World, channels: &NetChannels, code: &str) {
    let entity = {
        let rooms = world.resource::<GameRooms>();
        rooms.by_code.get(code).copied()
    };
    let Some(entity) = entity else {
        return;
    };
    let Some(room) = world.get::<Room>(entity) else {
        return;
    };
    for player in &room.players {
        if player.is_bot || !player.connected {
            continue;
        }
        let pid = player.id;
        if let Some((tx, after)) = channels.outbound.lock().ok().and_then(|mut m| {
            m.get_mut(&pid).map(|outbox| {
                let after = outbox
                    .cursor
                    .as_mut()
                    .and_then(|cursor| cursor.advance(room));
                (outbox.tx.clone(), after)
            })
        }) {
            let _ = tx.send(ServerMessage::State(Box::new(room.view_since(pid, after))));
        }
    }
}

fn commit_scheduled(world: &mut World, channels: &NetChannels, entity: Entity, next: Room) {
    let code = next.code.clone();
    if commit_room(world, channels, next).is_ok() {
        broadcast_room(world, channels, &code);
    } else if let Ok(mut entity) = world.get_entity_mut(entity) {
        // An overdue timer must not spin the game loop when storage is down.
        entity.insert(RetryAt(crate::game::now_ms() + 1_000));
    }
}

fn run_bot_turns(world: &mut World) {
    let channels = world.resource::<NetChannels>().clone();
    let now = crate::game::now_ms();
    let rooms: Vec<Entity> = world
        .resource::<GameRooms>()
        .by_code
        .values()
        .copied()
        .collect();
    for entity in rooms {
        if !can_run(world, entity, now) {
            continue;
        }
        if let Some(mut room) = world.get_mut::<Room>(entity)
            && room.bot_action_at_ms.is_none()
            && room
                .acting_player()
                .is_some_and(|p| p.is_bot && !p.forfeited)
        {
            let delay = crate::bot::schedule_delay_ms(&room);
            room.schedule_bot_turn(delay);
        }
        let should_run = world
            .get::<Room>(entity)
            .and_then(|room| room.bot_action_at_ms)
            .is_some_and(|deadline| now >= deadline);
        if !should_run {
            continue;
        }
        let mut next = {
            let Some(mut room) = world.get_mut::<Room>(entity) else {
                continue;
            };
            let Some(actor) = room.acting_player_id() else {
                room.clear_bot_schedule();
                continue;
            };
            if !room.acting_player().is_some_and(|p| p.is_bot) {
                room.clear_bot_schedule();
                continue;
            }
            let mut next = room.clone();
            next.clear_bot_schedule();
            crate::bot::act(&mut next, actor);
            next
        };
        next.schedule_bot_turn(crate::bot::schedule_delay_ms(&next));
        commit_scheduled(world, &channels, entity, next);
    }
}

fn check_forfeit_timeouts(world: &mut World) {
    let channels = world.resource::<NetChannels>().clone();
    let now = crate::game::now_ms();
    let due: Vec<_> = world
        .query::<(Entity, &Room)>()
        .iter(world)
        .filter(|(e, room)| {
            room.action_deadline_ms.is_some_and(|d| now >= d) && can_run(world, *e, now)
        })
        .map(|(e, room)| (e, room.clone()))
        .collect();
    for (entity, mut next) in due {
        if next.check_timeout(now) {
            commit_scheduled(world, &channels, entity, next);
        }
    }
}

fn touch_heartbeat(channels: Res<NetChannels>) {
    channels
        .bevy_tick_ms
        .store(crate::game::now_ms(), Ordering::Relaxed);
}

fn exit_on_shutdown(channels: Res<NetChannels>, mut exit: MessageWriter<AppExit>) {
    if *channels.shutdown.borrow() {
        exit.write(AppExit::Success);
    }
}

pub fn mark_disconnected(world: &mut World, channels: &NetChannels, player_id: Uuid) {
    let code = {
        channels
            .player_rooms
            .lock()
            .ok()
            .and_then(|mut m| m.remove(&player_id))
    };
    let Some(code) = code else {
        return;
    };
    disconnect_seat(world, channels, code, player_id);
}

fn disconnect_seat(world: &mut World, channels: &NetChannels, code: String, player_id: Uuid) {
    let entity = {
        let rooms = world.resource::<GameRooms>();
        rooms.by_code.get(&code).copied()
    };
    let Some(entity) = entity else {
        return;
    };
    let Some(room) = world.get::<Room>(entity) else {
        return;
    };
    let Some(idx) = room
        .player_index(player_id)
        .filter(|&i| room.players[i].connected)
    else {
        return;
    };
    let mut next = room.clone();
    next.players[idx].connected = false;
    if next.host_id == player_id {
        next.host_grace_until_ms = Some(crate::game::now_ms() + HOST_GRACE_MS);
    }
    next.status_message = format!("{} disconnected", next.players[idx].name);
    if commit_room(world, channels, next).is_ok() {
        broadcast_room(world, channels, &code);
    } else {
        world
            .resource_mut::<Maintenance>()
            .pending_disconnects
            .push((code, player_id));
    }
}

#[cfg(test)]
mod tests;
