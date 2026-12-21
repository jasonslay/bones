use crate::game::Room;
use crate::plugin::NetChannels;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::sync::watch;
use uuid::Uuid;
use valkey::AsyncCommands;
use valkey::Client;
use valkey::RedisError as ValkeyError;
use valkey::RedisResult as ValkeyResult;
use valkey::aio::ConnectionManager;
use valkey::{ErrorKind, Script, cmd};

/// Room and seat keys expire this long after the last Valkey write.
pub(crate) const ROOM_TTL_SECS: u64 = 3_600;
const CHANNEL: &str = "bones:rooms";

#[cfg(test)]
mod memory;
#[cfg(test)]
pub use memory::MemoryStoreHandle;

#[derive(Clone)]
pub enum StoreRef {
    Valkey(Store),
    #[cfg(test)]
    Memory(std::sync::Arc<std::sync::Mutex<memory::MemoryStore>>),
}

impl From<Store> for StoreRef {
    fn from(store: Store) -> Self {
        Self::Valkey(store)
    }
}

impl StoreRef {
    pub fn get(&self, code: &str) -> Result<Option<Room>, String> {
        match self {
            Self::Valkey(store) => store.get(code),
            #[cfg(test)]
            Self::Memory(inner) => memory::memory_get(inner, code),
        }
    }

    pub fn create(&self, room: &Room) -> Result<bool, String> {
        match self {
            Self::Valkey(store) => store.create(room),
            #[cfg(test)]
            Self::Memory(inner) => memory::memory_create(inner, room),
        }
    }

    pub fn update(&self, room: &mut Room) -> Result<bool, String> {
        match self {
            Self::Valkey(store) => store.update(room),
            #[cfg(test)]
            Self::Memory(inner) => memory::memory_update(inner, room),
        }
    }

    pub fn delete(&self, code: &str) -> Result<(), String> {
        match self {
            Self::Valkey(store) => store.delete(code),
            #[cfg(test)]
            Self::Memory(inner) => memory::memory_delete(inner, code),
        }
    }

    pub fn get_seat(&self, seat_key: Uuid) -> Result<Option<String>, String> {
        match self {
            Self::Valkey(store) => store.get_seat(seat_key),
            #[cfg(test)]
            Self::Memory(inner) => memory::memory_get_seat(inner, seat_key),
        }
    }

    pub fn set_seat(&self, seat_key: Uuid, code: &str) -> Result<(), String> {
        match self {
            Self::Valkey(store) => store.set_seat(seat_key, code),
            #[cfg(test)]
            Self::Memory(inner) => memory::memory_set_seat(inner, seat_key, code),
        }
    }

    pub fn del_seat(&self, seat_key: Uuid) -> Result<(), String> {
        match self {
            Self::Valkey(store) => store.del_seat(seat_key),
            #[cfg(test)]
            Self::Memory(inner) => memory::memory_del_seat(inner, seat_key),
        }
    }

    pub fn scan_all(&self) -> Result<Vec<Room>, String> {
        match self {
            Self::Valkey(store) => store.scan_all(),
            #[cfg(test)]
            Self::Memory(inner) => memory::memory_scan_all(inner),
        }
    }

    pub async fn scan_all_async(&self) -> ValkeyResult<Vec<Room>> {
        match self {
            Self::Valkey(store) => store.scan_all_async().await,
            #[cfg(test)]
            Self::Memory(inner) => memory::memory_scan_all(inner)
                .map_err(|e| ValkeyError::from((ErrorKind::Client, "memory store", e))),
        }
    }

    pub async fn ping_async(&self) -> ValkeyResult<()> {
        match self {
            Self::Valkey(store) => store.ping_async().await,
            #[cfg(test)]
            Self::Memory(_) => Ok(()),
        }
    }

    pub async fn room_async(&self, code: &str) -> ValkeyResult<Option<Room>> {
        match self {
            Self::Valkey(store) => store.room_async(code).await,
            #[cfg(test)]
            Self::Memory(inner) => memory::memory_get(inner, code)
                .map_err(|e| ValkeyError::from((ErrorKind::Client, "memory store", e))),
        }
    }

    pub async fn subscribe(
        &self,
        channels: NetChannels,
        shutdown: watch::Receiver<bool>,
        ready: Option<tokio::sync::oneshot::Sender<()>>,
    ) -> ValkeyResult<()> {
        match self {
            Self::Valkey(store) => store.subscribe(channels, shutdown, ready).await,
            #[cfg(test)]
            Self::Memory(_) => Ok(()),
        }
    }
}

// Valkey Lua scripts use `redis.call` (compatibility API).
const SAVE_LUA: &str = r#"
local incoming = cjson.decode(ARGV[1])
local ttl = tonumber(ARGV[3])
if ARGV[2] == 'new' then
  if redis.call('EXISTS', KEYS[1]) == 1 then return 0 end
else
  local raw = redis.call('GET', KEYS[1])
  if not raw then return 0 end
  local obj = cjson.decode(raw)
  if tostring(obj.version) ~= ARGV[2] then return 0 end
  if obj.log_token and obj.log_token ~= incoming.log_token then return 0 end
end
if #incoming.players == 0 then
  redis.call('DEL', KEYS[1])
else
  redis.call('SET', KEYS[1], ARGV[1], 'EX', ttl)
  for i = 2, #KEYS do
    redis.call('SET', KEYS[i], incoming.code, 'EX', ttl)
  end
end
redis.call('PUBLISH', ARGV[4], ARGV[5])
return 1
"#;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum StoreEvent {
    Upsert { room: Box<Room> },
    Delete { code: String },
}

#[derive(Clone)]
pub struct Store {
    client: Client,
    conn: ConnectionManager,
    handle: tokio::runtime::Handle,
}

impl Store {
    pub async fn connect(url: &str, handle: tokio::runtime::Handle) -> ValkeyResult<Self> {
        let client = Client::open(url)?;
        let conn = ConnectionManager::new(client.clone()).await?;
        Ok(Self {
            client,
            conn,
            handle,
        })
    }

    pub async fn ping_async(&self) -> ValkeyResult<()> {
        let mut conn = self.conn.clone();
        let _: String = cmd("PING").query_async(&mut conn).await?;
        Ok(())
    }

    pub fn get(&self, code: &str) -> Result<Option<Room>, String> {
        self.handle
            .block_on(self.get_async(code))
            .map_err(|e| e.to_string())
    }

    pub fn create(&self, room: &Room) -> Result<bool, String> {
        self.handle
            .block_on(self.save_async(room, None))
            .map_err(|e| e.to_string())
    }

    pub fn update(&self, room: &mut Room) -> Result<bool, String> {
        let expected = room.version;
        room.version += 1;
        match self.handle.block_on(self.save_async(room, Some(expected))) {
            Ok(true) => Ok(true),
            Ok(false) => {
                room.version = expected;
                Ok(false)
            }
            Err(err) => {
                room.version = expected;
                Err(err.to_string())
            }
        }
    }

    pub fn delete(&self, code: &str) -> Result<(), String> {
        self.handle
            .block_on(self.delete_async(code))
            .map_err(|e| e.to_string())
    }

    pub fn get_seat(&self, seat_key: Uuid) -> Result<Option<String>, String> {
        self.handle
            .block_on(self.get_seat_async(seat_key))
            .map_err(|e| e.to_string())
    }

    pub fn set_seat(&self, seat_key: Uuid, code: &str) -> Result<(), String> {
        self.handle
            .block_on(self.set_seat_async(seat_key, code))
            .map_err(|e| e.to_string())
    }

    pub fn del_seat(&self, seat_key: Uuid) -> Result<(), String> {
        self.handle
            .block_on(self.del_seat_async(seat_key))
            .map_err(|e| e.to_string())
    }

    pub fn scan_all(&self) -> Result<Vec<Room>, String> {
        self.handle
            .block_on(self.scan_all_async())
            .map_err(|e| e.to_string())
    }

    pub async fn subscribe(
        &self,
        channels: NetChannels,
        mut shutdown: watch::Receiver<bool>,
        ready: Option<tokio::sync::oneshot::Sender<()>>,
    ) -> ValkeyResult<()> {
        if *shutdown.borrow() {
            return Ok(());
        }
        let mut pubsub = self.client.get_async_pubsub().await?;
        pubsub.subscribe(CHANNEL).await?;
        tracing::info!("subscribed to {CHANNEL}");
        if let Some(ready) = ready {
            let _ = ready.send(());
        }
        let mut messages = pubsub.on_message();
        loop {
            tokio::select! {
                _ = shutdown.changed() => {
                    if *shutdown.borrow() {
                        break;
                    }
                }
                msg = messages.next() => {
                    let Some(msg) = msg else {
                        break;
                    };
                    let payload: String = msg.get_payload()?;
                    match serde_json::from_str::<StoreEvent>(&payload) {
                        Ok(event) => {
                            if let Ok(mut q) = channels.remote_events.lock() {
                                q.push(event);
                            }
                            channels.notify_bevy();
                        }
                        Err(err) => tracing::warn!("bad store event: {err}"),
                    }
                }
            }
        }
        Ok(())
    }

    fn room_key(code: &str) -> String {
        format!("bones:room:{code}")
    }

    fn seat_key(seat: Uuid) -> String {
        format!("bones:seat:{seat}")
    }

    pub async fn room_async(&self, code: &str) -> ValkeyResult<Option<Room>> {
        self.get_async(code).await
    }

    async fn get_async(&self, code: &str) -> ValkeyResult<Option<Room>> {
        let mut conn = self.conn.clone();
        let raw: Option<String> = conn.get(Self::room_key(code)).await?;
        raw.map(|s| {
            serde_json::from_str(&s)
                .map_err(|e| ValkeyError::from((ErrorKind::Client, "room json", e.to_string())))
        })
        .transpose()
    }

    async fn save_async(&self, room: &Room, expected: Option<u64>) -> ValkeyResult<bool> {
        let json = serde_json::to_string(room)
            .map_err(|e| ValkeyError::from((ErrorKind::Client, "room json", e.to_string())))?;
        // Publish within the compare-and-set, in commit order. Reuse the room JSON.
        let event = if room.players.is_empty() {
            serde_json::to_string(&StoreEvent::Delete {
                code: room.code.clone(),
            })
            .map_err(|e| ValkeyError::from((ErrorKind::Client, "event json", e.to_string())))?
        } else {
            format!(r#"{{"op":"upsert","room":{json}}}"#)
        };
        let expected = match expected {
            None => "new".to_string(),
            Some(v) => v.to_string(),
        };
        let mut conn = self.conn.clone();
        let script = Script::new(SAVE_LUA);
        let mut invoke = script.prepare_invoke();
        invoke.key(Self::room_key(&room.code));
        for player in &room.players {
            invoke.key(Self::seat_key(player.seat_key));
        }
        invoke.arg(&json);
        invoke.arg(expected);
        invoke.arg(ROOM_TTL_SECS);
        invoke.arg(CHANNEL);
        invoke.arg(event);
        let saved: i32 = invoke.invoke_async(&mut conn).await?;
        Ok(saved == 1)
    }

    async fn delete_async(&self, code: &str) -> ValkeyResult<()> {
        let event = serde_json::to_string(&StoreEvent::Delete {
            code: code.to_string(),
        })
        .map_err(|e| ValkeyError::from((ErrorKind::Client, "event json", e.to_string())))?;
        let mut conn = self.conn.clone();
        let _: () = conn.del(Self::room_key(code)).await?;
        let _: i32 = conn.publish(CHANNEL, event).await?;
        Ok(())
    }

    async fn get_seat_async(&self, seat: Uuid) -> ValkeyResult<Option<String>> {
        let mut conn = self.conn.clone();
        conn.get(Self::seat_key(seat)).await
    }

    async fn set_seat_async(&self, seat: Uuid, code: &str) -> ValkeyResult<()> {
        let mut conn = self.conn.clone();
        conn.set_ex(Self::seat_key(seat), code, ROOM_TTL_SECS).await
    }

    async fn del_seat_async(&self, seat: Uuid) -> ValkeyResult<()> {
        let mut conn = self.conn.clone();
        conn.del(Self::seat_key(seat)).await
    }

    pub async fn scan_all_async(&self) -> ValkeyResult<Vec<Room>> {
        let mut conn = self.conn.clone();
        let mut cursor: u64 = 0;
        let mut rooms = Vec::new();
        loop {
            let (next, keys): (u64, Vec<String>) = cmd("SCAN")
                .arg(cursor)
                .arg("MATCH")
                .arg("bones:room:*")
                .arg("COUNT")
                .arg(64)
                .query_async(&mut conn)
                .await?;
            for key in keys {
                let raw: Option<String> = conn.get(key).await?;
                if let Some(raw) = raw
                    && let Ok(room) = serde_json::from_str(&raw)
                {
                    rooms.push(room);
                }
            }
            cursor = next;
            if cursor == 0 {
                break;
            }
        }
        Ok(rooms)
    }
}

pub async fn connect_with_retry(url: &str, handle: tokio::runtime::Handle) -> Store {
    let mut delay = Duration::from_millis(200);
    loop {
        match Store::connect(url, handle.clone()).await {
            Ok(store) => {
                tracing::info!("connected to valkey");
                return store;
            }
            Err(err) => {
                tracing::warn!("valkey connect failed: {err}; retrying");
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(Duration::from_secs(5));
            }
        }
    }
}

#[cfg(test)]
mod tests;
