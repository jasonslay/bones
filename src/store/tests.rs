use super::*;

use super::*;
use crate::game::Player;

fn player(name: &str) -> Player {
    Player {
        id: Uuid::new_v4(),
        seat_key: Uuid::new_v4(),
        name: name.into(),
        score: 0,
        on_board: false,
        connected: true,
        forfeited: false,
    }
}

#[test]
#[ignore = "needs Valkey; run with VALKEY_URL=redis://127.0.0.1:6379/"]
fn create_update_and_conflict() {
    let url = match std::env::var("VALKEY_URL") {
        Ok(url) if !url.is_empty() => url,
        _ => return,
    };
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let handle = rt.handle().clone();
    let store = rt.block_on(Store::connect(&url, handle)).expect("valkey");
    let mut room = Room::new("TSTRS".into(), player("Host"));
    assert!(store.create(&room).unwrap());
    assert!(!store.create(&room).unwrap());
    assert!(store.update(&mut room).unwrap());
    assert_eq!(room.version, 1);
    let mut stale = store.get("TSTRS").unwrap().unwrap();
    stale.version = 0;
    assert!(!store.update(&mut stale).unwrap());
    store.delete("TSTRS").unwrap();
    assert!(store.get("TSTRS").unwrap().is_none());
}
