use super::*;
use crate::game::with_forced_round_starter;
use crate::server::new_channels;
use crate::store::MemoryStoreHandle;
use tokio::sync::mpsc;

fn bind(channels: &NetChannels, id: Uuid) -> mpsc::UnboundedReceiver<ServerMessage> {
    let (tx, rx) = mpsc::unbounded_channel();
    channels.outbound.lock().unwrap().insert(id, tx.into());
    rx
}

fn take(rx: &mut mpsc::UnboundedReceiver<ServerMessage>) -> Vec<ServerMessage> {
    let mut out = Vec::new();
    while let Ok(msg) = rx.try_recv() {
        out.push(msg);
    }
    out
}

fn setup() -> (App, NetChannels) {
    let channels = new_channels(None);
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .insert_resource(channels.clone())
        .add_plugins(BonesGamePlugin);
    (app, channels)
}

fn setup_with_lagging_store() -> (App, NetChannels, MemoryStoreHandle) {
    let (store, handle) = MemoryStoreHandle::new();
    let channels = new_channels(Some(store));
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .insert_resource(channels.clone())
        .add_plugins(BonesGamePlugin);
    (app, channels, handle)
}

fn push(channels: &NetChannels, player_id: Uuid, msg: ClientMessage) {
    channels
        .commands
        .lock()
        .unwrap()
        .push(NetCommand { player_id, msg });
}

#[test]
fn illegal_select_sends_error_without_state() {
    let (mut app, channels) = setup();
    let host = Uuid::new_v4();
    let mut rx = bind(&channels, host);
    push(
        &channels,
        host,
        ClientMessage::CreateGame {
            name: "Host".into(),
            seat_key: Uuid::new_v4(),
        },
    );
    app.update();
    let created = take(&mut rx);
    assert!(
        created
            .iter()
            .any(|m| matches!(m, ServerMessage::GameCreated { .. }))
    );
    assert!(created.iter().any(|m| matches!(m, ServerMessage::State(_))));

    push(&channels, host, ClientMessage::Select { indices: vec![0] });
    app.update();
    let after = take(&mut rx);
    assert!(
        after
            .iter()
            .any(|m| matches!(m, ServerMessage::Error { .. }))
    );
    assert!(
        !after.iter().any(|m| matches!(m, ServerMessage::State(_))),
        "illegal select must not fan out State"
    );
}

#[test]
fn failed_join_does_not_vacate_current_table() {
    let (mut app, channels) = setup();
    let host = Uuid::new_v4();
    let guest = Uuid::new_v4();
    let guest_seat = Uuid::new_v4();
    let mut host_rx = bind(&channels, host);
    let mut guest_rx = bind(&channels, guest);

    push(
        &channels,
        host,
        ClientMessage::CreateGame {
            name: "Host".into(),
            seat_key: Uuid::new_v4(),
        },
    );
    app.update();
    let host_code = take(&mut host_rx)
        .into_iter()
        .find_map(|m| match m {
            ServerMessage::GameCreated { code, .. } => Some(code),
            _ => None,
        })
        .expect("created");

    push(
        &channels,
        guest,
        ClientMessage::JoinGame {
            code: host_code.clone(),
            name: "Guest".into(),
            seat_key: guest_seat,
        },
    );
    app.update();
    let _ = take(&mut host_rx);
    let _ = take(&mut guest_rx);

    push(
        &channels,
        guest,
        ClientMessage::JoinGame {
            code: "ZZZZZ".into(),
            name: "Guest".into(),
            seat_key: guest_seat,
        },
    );
    app.update();
    let guest_msgs = take(&mut guest_rx);
    assert!(
        guest_msgs
            .iter()
            .any(|m| matches!(m, ServerMessage::Error { .. }))
    );
    assert!(
        !guest_msgs
            .iter()
            .any(|m| matches!(m, ServerMessage::State(_)))
    );
    assert!(
        !take(&mut host_rx)
            .iter()
            .any(|m| matches!(m, ServerMessage::State(_))),
        "failed join must not broadcast a leave from the old table"
    );

    let world = app.world();
    let entity = *world
        .resource::<GameRooms>()
        .by_code
        .get(&host_code)
        .expect("room");
    let room = world.get::<Room>(entity).expect("room component");
    assert_eq!(room.players.len(), 2);
}

fn two_player_table() -> (
    App,
    NetChannels,
    Uuid,
    Uuid,
    String,
    mpsc::UnboundedReceiver<ServerMessage>,
    mpsc::UnboundedReceiver<ServerMessage>,
) {
    let (mut app, channels) = setup();
    let host = Uuid::new_v4();
    let guest = Uuid::new_v4();
    let mut host_rx = bind(&channels, host);
    let mut guest_rx = bind(&channels, guest);
    push(
        &channels,
        host,
        ClientMessage::CreateGame {
            name: "Host".into(),
            seat_key: Uuid::new_v4(),
        },
    );
    app.update();
    let code = take(&mut host_rx)
        .into_iter()
        .find_map(|m| match m {
            ServerMessage::GameCreated { code, .. } => Some(code),
            _ => None,
        })
        .expect("created");
    push(
        &channels,
        guest,
        ClientMessage::JoinGame {
            code: code.clone(),
            name: "Guest".into(),
            seat_key: Uuid::new_v4(),
        },
    );
    app.update();
    let _ = take(&mut host_rx);
    let _ = take(&mut guest_rx);
    (app, channels, host, guest, code, host_rx, guest_rx)
}

#[test]
fn guest_receives_live_state_when_host_plays() {
    let (mut app, channels, host, _guest, _code, mut host_rx, mut guest_rx) = two_player_table();
    push(&channels, host, ClientMessage::StartGame);
    with_forced_round_starter(0, || app.update());
    let _ = take(&mut host_rx);
    let started = take(&mut guest_rx);
    assert!(
        started.iter().any(|m| matches!(
            m,
            ServerMessage::State(view) if view.phase == GamePhase::Playing
        )),
        "guest must see the game start without refreshing"
    );

    push(
        &channels,
        host,
        ClientMessage::Roll {
            indices: Vec::new(),
        },
    );
    app.update();
    let _ = take(&mut host_rx);
    let after_roll = take(&mut guest_rx);
    let view = after_roll.iter().find_map(|m| match m {
        ServerMessage::State(view) => Some(view),
        _ => None,
    });
    let view = view.expect("guest must receive state after the host rolls");
    assert!(
        !view.dice.is_empty() || view.bust,
        "guest should see the rolled dice"
    );
}

/// After `game_created`, a client may send `sync` immediately. If Valkey has not
/// caught up yet, `load_store_room` would see a miss and delete the in-memory room;
/// `resync_player` must still answer from the local table.
#[test]
fn sync_after_create_survives_lagging_valkey_read() {
    let (mut app, channels, store) = setup_with_lagging_store();
    let host = Uuid::new_v4();
    let seat_key = Uuid::new_v4();
    let mut rx = bind(&channels, host);

    push(
        &channels,
        host,
        ClientMessage::CreateGame {
            name: "Host".into(),
            seat_key,
        },
    );
    app.update();
    let created = take(&mut rx);
    let code = created
        .iter()
        .find_map(|m| match m {
            ServerMessage::GameCreated { code, .. } => Some(code.clone()),
            _ => None,
        })
        .expect("game_created");
    assert!(
        created.iter().any(|m| matches!(m, ServerMessage::State(_))),
        "create should broadcast lobby state"
    );

    store.lag_read_for(&code);
    assert!(
        app.world()
            .resource::<GameRooms>()
            .by_code
            .contains_key(&code),
        "local room must exist before sync"
    );

    let _ = take(&mut rx);
    push(&channels, host, ClientMessage::Sync { version: None });
    app.update();

    let synced = take(&mut rx);
    assert!(
        synced.iter().any(|m| matches!(
            m,
            ServerMessage::State(view) if view.code == code && view.you_are == host
        )),
        "sync must still send lobby state when valkey read lags"
    );
    assert!(
        app.world()
            .resource::<GameRooms>()
            .by_code
            .contains_key(&code),
        "sync must not delete the local room on a valkey miss"
    );
}

#[test]
fn sync_resends_state_to_the_requester() {
    let (mut app, channels, host, guest, _code, mut host_rx, mut guest_rx) = two_player_table();
    push(&channels, host, ClientMessage::StartGame);
    app.update();
    let _ = take(&mut host_rx);
    let _ = take(&mut guest_rx);

    push(&channels, guest, ClientMessage::Sync { version: None });
    app.update();
    assert!(take(&mut host_rx).is_empty(), "sync is a private snapshot");
    let synced = take(&mut guest_rx);
    assert!(synced.iter().any(|m| matches!(
        m,
        ServerMessage::State(view) if view.you_are == guest && view.phase == GamePhase::Playing
    )));
}

#[test]
fn version_checks_are_quiet_and_deltas_recover_with_full_history() {
    let (mut app, channels, host, guest, code, mut host_rx, mut guest_rx) = two_player_table();
    let entity = app.world().resource::<GameRooms>().by_code[&code];
    let version = app.world().get::<Room>(entity).unwrap().version;
    push(
        &channels,
        guest,
        ClientMessage::Sync {
            version: Some(version),
        },
    );
    app.update();
    assert!(take(&mut guest_rx).is_empty());

    push(&channels, host, ClientMessage::StartGame);
    with_forced_round_starter(0, || app.update());
    assert!(
        matches!(take(&mut guest_rx).as_slice(), [ServerMessage::State(v)]
        if v.log_after == Some(0) && v.event_log.len() == 1)
    );
    take(&mut host_rx);
    push(&channels, host, ClientMessage::Roll { indices: vec![] });
    crate::game::with_forced_rolls(vec![vec![1, 2, 3, 4, 5]], || app.update());
    assert!(
        matches!(take(&mut guest_rx).as_slice(), [ServerMessage::State(v)]
        if v.log_after == Some(1) && v.event_log.len() == 1 && v.event_log[0].seq == 2)
    );
    assert!(
        matches!(take(&mut host_rx).as_slice(), [ServerMessage::State(v)]
        if v.log_after.is_none() && v.event_log.len() == 2)
    );
    push(&channels, host, ClientMessage::Select { indices: vec![0] });
    app.update();
    assert!(
        matches!(take(&mut guest_rx).as_slice(), [ServerMessage::State(v)]
        if v.log_after == Some(2) && v.event_log.is_empty())
    );
    push(
        &channels,
        guest,
        ClientMessage::Sync {
            version: Some(version),
        },
    );
    app.update();
    assert!(
        matches!(take(&mut guest_rx).as_slice(), [ServerMessage::State(v)]
        if v.log_after.is_none() && v.event_log.len() == 2 && v.version == version + 3)
    );
    push(&channels, host, ClientMessage::EndGame);
    push(&channels, host, ClientMessage::Rematch);
    app.update();
    assert!(
        matches!(take(&mut guest_rx).last(), Some(ServerMessage::State(v))
        if v.log_after.is_none() && v.event_log.is_empty())
    );
}

#[test]
fn out_of_order_events_cannot_rewind_the_table() {
    let (mut app, channels, _, _, code, mut rx, _) = two_player_table();
    let entity = app.world().resource::<GameRooms>().by_code[&code];
    let mut incoming = app.world().get::<Room>(entity).unwrap().clone();
    incoming.status_message = "stale".into();
    for version in [incoming.version, incoming.version - 1] {
        incoming.version = version;
        channels
            .remote_events
            .lock()
            .unwrap()
            .push(StoreEvent::Upsert {
                room: Box::new(incoming.clone()),
            });
    }
    app.update();
    assert!(take(&mut rx).is_empty());
    assert_ne!(
        app.world().get::<Room>(entity).unwrap().status_message,
        "stale"
    );
}

#[test]
fn failed_writes_never_publish_or_install_speculative_state() {
    let (mut app, channels, store) = setup_with_lagging_store();
    let host = Uuid::new_v4();
    let mut rx = bind(&channels, host);
    let seat_key = Uuid::new_v4();
    push(
        &channels,
        host,
        ClientMessage::CreateGame {
            name: "Host".into(),
            seat_key,
        },
    );
    app.update();
    let code = player_room_code(&channels, host).unwrap();
    let entity = app.world().resource::<GameRooms>().by_code[&code];
    take(&mut rx);
    store.fail_updates(true);
    push(&channels, host, ClientMessage::AddBot);
    let replacement = Uuid::new_v4();
    let mut other = bind(&channels, replacement);
    push(
        &channels,
        replacement,
        ClientMessage::JoinGame {
            name: "Other".into(),
            code: code.clone(),
            seat_key,
        },
    );
    app.update();
    for messages in [take(&mut rx), take(&mut other)] {
        assert!(matches!(messages.as_slice(), [ServerMessage::Error { .. }]));
    }
    assert_eq!(player_room_code(&channels, host), Some(code.clone()));
    assert_eq!(player_room_code(&channels, replacement), None);
    let room = app.world().get::<Room>(entity).unwrap();
    assert_eq!(room.players.len(), 1);
    assert_eq!(room.host_id, host);
    assert_eq!(room.version, 0);

    mark_disconnected(app.world_mut(), &channels, host);
    assert!(player_room_code(&channels, host).is_none());
    assert!(app.world().get::<Room>(entity).unwrap().players[0].connected);
    store.fail_updates(false);
    maintain_rooms(app.world_mut(), &channels, crate::game::now_ms() + 2_000);
    assert!(!app.world().get::<Room>(entity).unwrap().players[0].connected);
    channels.store.as_ref().unwrap().delete(&code).unwrap();
    maintain_rooms(
        app.world_mut(),
        &channels,
        crate::game::now_ms() + ROOM_TTL_MS,
    );
    assert!(app.world().get::<Room>(entity).is_none());
}

#[test]
fn idle_room_cleanup_preserves_live_seats_until_expiry() {
    let (mut app, channels, host, guest, code, _, mut guest_rx) = two_player_table();
    mark_disconnected(app.world_mut(), &channels, host);
    let now = crate::game::now_ms();
    assert!(player_room_code(&channels, host).is_none());
    assert_eq!(player_room_code(&channels, guest), Some(code.clone()));
    assert!(
        app.world()
            .resource::<GameRooms>()
            .by_code
            .contains_key(&code)
    );
    maintain_rooms(app.world_mut(), &channels, now + ROOM_TTL_MS);
    assert!(channels.player_rooms.lock().unwrap().is_empty());
    assert!(app.world().resource::<GameRooms>().by_code.is_empty());
    assert!(
        take(&mut guest_rx)
            .iter()
            .any(|m| matches!(m, ServerMessage::Error { message } if message == "Game not found"))
    );
}

#[test]
fn host_can_reconnect_during_grace_but_not_take_control_back_after_handoff() {
    let (mut app, channels, host, guest, code, _, _) = two_player_table();
    let entity = app.world().resource::<GameRooms>().by_code[&code];
    let seat_key = app.world().get::<Room>(entity).unwrap().players[0].seat_key;
    let reclaim = |app: &mut App| {
        let id = Uuid::new_v4();
        push(
            &channels,
            id,
            ClientMessage::JoinGame {
                code: code.clone(),
                name: "Host".into(),
                seat_key,
            },
        );
        app.update();
        id
    };
    mark_disconnected(app.world_mut(), &channels, host);
    let deadline = app
        .world()
        .get::<Room>(entity)
        .unwrap()
        .host_grace_until_ms
        .unwrap();
    maintain_rooms(app.world_mut(), &channels, deadline - 2_000);
    assert_eq!(app.world().get::<Room>(entity).unwrap().host_id, host);
    let back = reclaim(&mut app);
    maintain_rooms(app.world_mut(), &channels, deadline);
    assert_eq!(app.world().get::<Room>(entity).unwrap().host_id, back);
    mark_disconnected(app.world_mut(), &channels, back);
    maintain_rooms(app.world_mut(), &channels, deadline + 2_000);
    assert_eq!(app.world().get::<Room>(entity).unwrap().host_id, guest);
    reclaim(&mut app);
    assert_eq!(app.world().get::<Room>(entity).unwrap().host_id, guest);
}
