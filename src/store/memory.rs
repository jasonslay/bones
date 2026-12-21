use super::StoreRef;
use crate::game::Room;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

/// In-process Valkey stand-in for unit tests (no network).
#[derive(Default)]
pub struct MemoryStore {
    rooms: HashMap<String, Room>,
    seats: HashMap<Uuid, String>,
    /// Codes for which `get` pretends the room is missing (simulates read lag).
    lagging_reads: HashSet<String>,
    fail_updates: bool,
}

#[derive(Clone)]
pub struct MemoryStoreHandle {
    inner: Arc<Mutex<MemoryStore>>,
}

impl MemoryStoreHandle {
    pub fn new() -> (StoreRef, Self) {
        let inner = Arc::new(Mutex::new(MemoryStore::default()));
        let handle = Self {
            inner: Arc::clone(&inner),
        };
        (StoreRef::Memory(inner), handle)
    }

    /// After create, hide the room from `get` until `clear_lagging_read` (Valkey lag).
    pub fn lag_read_for(&self, code: &str) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.lagging_reads.insert(code.to_uppercase());
    }

    pub fn clear_lagging_read(&self, code: &str) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.lagging_reads.remove(&code.to_uppercase());
    }

    pub fn fail_updates(&self, fail: bool) {
        self.inner.lock().unwrap().fail_updates = fail;
    }
}

pub(super) fn memory_get(inner: &Mutex<MemoryStore>, code: &str) -> Result<Option<Room>, String> {
    let g = inner.lock().unwrap_or_else(|e| e.into_inner());
    let code = code.to_uppercase();
    if g.lagging_reads.contains(&code) {
        return Ok(None);
    }
    Ok(g.rooms.get(&code).cloned())
}

pub(super) fn memory_create(inner: &Mutex<MemoryStore>, room: &Room) -> Result<bool, String> {
    let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
    let code = room.code.to_uppercase();
    if g.rooms.contains_key(&code) {
        return Ok(false);
    }
    g.rooms.insert(code, room.clone());
    Ok(true)
}

pub(super) fn memory_update(inner: &Mutex<MemoryStore>, room: &mut Room) -> Result<bool, String> {
    let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
    if g.fail_updates {
        return Err("test store unavailable".into());
    }
    let code = room.code.to_uppercase();
    let Some(existing) = g.rooms.get(&code) else {
        return Ok(false);
    };
    if existing.version != room.version || existing.log_token != room.log_token {
        return Ok(false);
    }
    room.version += 1;
    if room.players.is_empty() {
        g.rooms.remove(&code);
    } else {
        g.rooms.insert(code, room.clone());
    }
    Ok(true)
}

pub(super) fn memory_delete(inner: &Mutex<MemoryStore>, code: &str) -> Result<(), String> {
    let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
    g.rooms.remove(&code.to_uppercase());
    Ok(())
}

pub(super) fn memory_get_seat(
    inner: &Mutex<MemoryStore>,
    seat: Uuid,
) -> Result<Option<String>, String> {
    let g = inner.lock().unwrap_or_else(|e| e.into_inner());
    Ok(g.seats.get(&seat).cloned())
}

pub(super) fn memory_set_seat(
    inner: &Mutex<MemoryStore>,
    seat: Uuid,
    code: &str,
) -> Result<(), String> {
    let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
    g.seats.insert(seat, code.to_uppercase());
    Ok(())
}

pub(super) fn memory_del_seat(inner: &Mutex<MemoryStore>, seat: Uuid) -> Result<(), String> {
    let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
    g.seats.remove(&seat);
    Ok(())
}

pub(super) fn memory_scan_all(inner: &Mutex<MemoryStore>) -> Result<Vec<Room>, String> {
    let g = inner
        .lock()
        .map_err(|_| "memory store lock poisoned".to_string())?;
    Ok(g.rooms.values().cloned().collect())
}
