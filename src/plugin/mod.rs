use crate::game::{GameRooms, Player, Room, generate_code};
use crate::protocol::{ClientMessage, GamePhase, ServerMessage, invite_path};
use crate::store::{StoreEvent, StoreRef};
use bevy::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

pub type OutboundMap = Arc<Mutex<HashMap<Uuid, mpsc::UnboundedSender<ServerMessage>>>>;
pub type PlayerRooms = Arc<Mutex<HashMap<Uuid, String>>>;

/// How long the Bevy thread may sleep while still refreshing `/readyz`.
pub const BEVY_IDLE_WAKE: Duration = Duration::from_millis(400);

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
            world
                .get::<Room>(*entity)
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
            world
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
            room.action_deadline_ms.or(room.bot_action_at_ms)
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
        app.init_resource::<GameRooms>().add_systems(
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
    pull_store_updates(world, &channels);

    let mut batch = Vec::new();
    if let Ok(mut guard) = channels.commands.lock() {
        batch.append(&mut *guard);
    }

    let mut disconnected = Vec::new();
    if let Ok(mut guard) = channels.disconnects.lock() {
        disconnected.append(&mut *guard);
    }
    for player_id in disconnected {
        mark_disconnected(world, &channels, player_id);
    }

    for cmd in batch {
        handle_command(world, &channels, cmd.player_id, cmd.msg);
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
        ClientMessage::Sync => {
            resync_player(world, channels, player_id);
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

    let mut empty = Vec::new();
    let mut dirty = Vec::new();
    for (code, entity) in targets {
        let (old_id, _is_empty) = {
            let Some(mut room) = world.get_mut::<Room>(entity) else {
                continue;
            };
            let Some(pair) = room.vacate_seat(seat_key) else {
                continue;
            };
            if pair.1 {
                empty.push((code.clone(), entity));
            } else {
                dirty.push(code.clone());
            }
            pair
        };
        if let Ok(mut map) = channels.player_rooms.lock()
            && map.get(&old_id).is_some_and(|c| c == &code)
        {
            map.remove(&old_id);
        }
        if let Some(store) = &channels.store {
            let _ = store.del_seat(seat_key);
        }
    }

    if !empty.is_empty() {
        let mut rooms = world.resource_mut::<GameRooms>();
        for (code, _) in &empty {
            rooms.by_code.remove(code);
        }
    }
    for (code, entity) in &empty {
        if let Some(store) = &channels.store
            && let Err(err) = store.delete(code)
        {
            tracing::warn!("valkey delete {code}: {err}");
        }
        world.despawn(*entity);
    }
    for code in dirty {
        persist_existing(world, channels, &code);
        broadcast_room(world, channels, &code);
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

    let result = {
        let mut room = world.get_mut::<Room>(entity).unwrap();
        let mut next = room.clone();
        let applied = if next.seat_index(seat_key).is_some() {
            next.reclaim_seat(seat_key, player_id, name).map(|old_id| {
                if let Ok(mut map) = channels.player_rooms.lock() {
                    map.remove(&old_id);
                }
            })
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
        if applied.is_ok() {
            *room = next;
        }
        applied
    };

    if let Err(message) = result {
        send(channels, player_id, ServerMessage::Error { message });
        return;
    }

    vacate_seat(world, channels, seat_key, Some(code));
    if let Some(store) = &channels.store
        && let Err(err) = store.set_seat(seat_key, code)
    {
        tracing::warn!("valkey seat: {err}");
    }
    persist_existing(world, channels, code);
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

    let result = {
        let mut room = world.get_mut::<Room>(entity).unwrap();
        let mut next = room.clone();
        match f(&mut next) {
            Ok(()) => {
                next.schedule_bot_turn(crate::bot::schedule_delay_ms(&next));
                *room = next;
                Ok(())
            }
            Err(message) => Err(message),
        }
    };

    if let Err(message) = result {
        send(channels, player_id, ServerMessage::Error { message });
        return;
    }
    persist_existing(world, channels, &code);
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
        let entity = world.spawn(room).id();
        world
            .resource_mut::<GameRooms>()
            .by_code
            .insert(code.clone(), entity);
        return Some(code);
    }
    None
}

fn upsert_room(world: &mut World, room: Room) -> Entity {
    let code = room.code.clone();
    if let Some(entity) = world.resource::<GameRooms>().by_code.get(&code).copied() {
        if let Some(mut existing) = world.get_mut::<Room>(entity) {
            *existing = room;
        }
        entity
    } else {
        let entity = world.spawn(room).id();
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
}

fn load_store_room(
    world: &mut World,
    store: &StoreRef,
    code: &str,
) -> Result<Option<Entity>, String> {
    match store.get(code)? {
        Some(room) => Ok(Some(upsert_room(world, room))),
        None => {
            delete_local_room(world, code);
            Ok(None)
        }
    }
}

fn persist_existing(world: &mut World, channels: &NetChannels, code: &str) {
    let Some(store) = &channels.store else {
        return;
    };
    let Some(entity) = world.resource::<GameRooms>().by_code.get(code).copied() else {
        return;
    };
    let reload = {
        let Some(mut room) = world.get_mut::<Room>(entity) else {
            return;
        };
        match store.update(&mut room) {
            Ok(true) => false,
            Ok(false) => true,
            Err(err) => {
                tracing::warn!("valkey update {code}: {err}");
                false
            }
        }
    };
    if reload {
        tracing::debug!("valkey conflict on {code}; reloading");
        let _ = load_store_room(world, store, code);
    }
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
                let incoming = room.version;
                let skip = world
                    .resource::<GameRooms>()
                    .by_code
                    .get(&code)
                    .and_then(|e| world.get::<Room>(*e))
                    .is_some_and(|local| local.version >= incoming);
                upsert_room(world, *room);
                if !skip {
                    broadcast_room(world, channels, &code);
                }
            }
            StoreEvent::Delete { code } => delete_local_room(world, &code),
        }
    }
}

fn pull_store_updates(world: &mut World, channels: &NetChannels) {
    let Some(store) = &channels.store else {
        return;
    };
    let mut codes = Vec::new();
    if let Ok(map) = channels.player_rooms.lock() {
        for code in map.values() {
            if !codes.iter().any(|c| c == code) {
                codes.push(code.clone());
            }
        }
    }
    for code in codes {
        let Ok(Some(incoming)) = store.get(&code) else {
            continue;
        };
        let newer = world
            .resource::<GameRooms>()
            .by_code
            .get(&code)
            .and_then(|entity| world.get::<Room>(*entity))
            .map(|local| incoming.version > local.version)
            .unwrap_or(true);
        if !newer {
            continue;
        }
        let code = incoming.code.clone();
        upsert_room(world, incoming);
        broadcast_room(world, channels, &code);
    }
}

fn player_room_code(channels: &NetChannels, player_id: Uuid) -> Option<String> {
    channels
        .player_rooms
        .lock()
        .ok()
        .and_then(|m| m.get(&player_id).cloned())
}

fn resync_player(world: &mut World, channels: &NetChannels, player_id: Uuid) {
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
    send(
        channels,
        player_id,
        ServerMessage::State(Box::new(room.view_for(player_id))),
    );
}

fn send(channels: &NetChannels, player_id: Uuid, msg: ServerMessage) {
    if let Ok(map) = channels.outbound.lock()
        && let Some(tx) = map.get(&player_id)
    {
        let _ = tx.send(msg);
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
    let mut players: HashSet<Uuid> = room.players.iter().map(|p| p.id).collect();
    if let Ok(map) = channels.player_rooms.lock() {
        for (pid, room_code) in map.iter() {
            if room_code == code {
                players.insert(*pid);
            }
        }
    }
    for pid in players {
        let view = room.view_for(pid);
        send(channels, pid, ServerMessage::State(Box::new(view)));
    }
}

fn run_bot_turns(world: &mut World) {
    let channels = world.resource::<NetChannels>().clone();
    let now = crate::game::now_ms();
    let rooms: Vec<(String, Entity)> = world
        .resource::<GameRooms>()
        .by_code
        .iter()
        .map(|(code, entity)| (code.clone(), *entity))
        .collect();
    let mut dirty = Vec::new();
    for (code, entity) in rooms {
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
        let changed = {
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
            room.bot_action_at_ms = None;
            crate::bot::act_with_context(&mut room, Some(&code), actor);
            if room.acting_player().is_some_and(|p| p.is_bot) {
                let delay = crate::bot::schedule_delay_ms(&room);
                room.schedule_bot_turn(delay);
            }
            true
        };
        if changed {
            persist_existing(world, &channels, &code);
            dirty.push(code);
        }
    }
    for code in dirty {
        broadcast_room(world, &channels, &code);
    }
}

fn check_forfeit_timeouts(world: &mut World) {
    let channels = world.resource::<NetChannels>().clone();
    let now = crate::game::now_ms();
    let rooms: Vec<(String, Entity)> = world
        .resource::<GameRooms>()
        .by_code
        .iter()
        .map(|(code, entity)| (code.clone(), *entity))
        .collect();
    let mut dirty = Vec::new();
    for (code, entity) in rooms {
        let timed_out = {
            let Some(mut room) = world.get_mut::<Room>(entity) else {
                continue;
            };
            room.check_timeout(now)
        };
        if timed_out {
            persist_existing(world, &channels, &code);
            dirty.push(code);
        }
    }
    for code in dirty {
        broadcast_room(world, &channels, &code);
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
            .and_then(|m| m.get(&player_id).cloned())
    };
    let Some(code) = code else {
        return;
    };
    let entity = {
        let rooms = world.resource::<GameRooms>();
        rooms.by_code.get(&code).copied()
    };
    let Some(entity) = entity else {
        return;
    };
    let changed = if let Some(mut room) = world.get_mut::<Room>(entity) {
        if let Some(idx) = room.player_index(player_id) {
            if room.players[idx].connected {
                room.players[idx].connected = false;
                room.status_message = format!("{} disconnected", room.players[idx].name);
                true
            } else {
                false
            }
        } else {
            false
        }
    } else {
        false
    };
    if !changed {
        return;
    }
    persist_existing(world, channels, &code);
    broadcast_room(world, channels, &code);
}

#[cfg(test)]
mod tests;
