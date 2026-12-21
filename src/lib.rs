//! Bones game server library.

pub mod admin;
pub mod bot;
pub mod game;
pub mod gamelog;
pub mod plugin;
pub mod protocol;
pub mod report;
pub mod scoring;
pub mod server;
pub mod store;

use bevy::app::ScheduleRunnerPlugin;
use bevy::prelude::*;
use plugin::BonesGamePlugin;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use store::{StoreEvent, StoreRef};

pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "bones=info,tower_http=info".into()),
        )
        .init();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let handle = rt.handle().clone();

    let store: Option<StoreRef> = match std::env::var("VALKEY_URL") {
        Ok(url) if !url.is_empty() => {
            Some(rt.block_on(store::connect_with_retry(&url, handle)).into())
        }
        _ => {
            tracing::warn!("VALKEY_URL unset; rooms stay in memory on this process");
            None
        }
    };

    let channels = server::new_channels(store.clone());
    if let Some(store) = store.clone() {
        let sub_channels = channels.clone();
        let shutdown = channels.shutdown.subscribe();
        let subscriber = store.clone();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        rt.spawn(async move {
            let mut ready = Some(ready_tx);
            loop {
                if *shutdown.borrow() {
                    break;
                }
                match subscriber
                    .clone()
                    .subscribe(sub_channels.clone(), shutdown.clone(), ready.take())
                    .await
                {
                    Ok(()) => tracing::warn!("valkey subscriber ended"),
                    Err(err) => tracing::error!("valkey subscriber ended: {err}"),
                }
                if *shutdown.borrow() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
        });
        let _ = rt.block_on(ready_rx);
        match store.scan_all() {
            Ok(rooms) => {
                if let Ok(mut q) = channels.remote_events.lock() {
                    q.extend(rooms.into_iter().map(|room| StoreEvent::Upsert {
                        room: Box::new(room),
                    }));
                }
            }
            Err(err) => tracing::warn!("valkey hydrate failed: {err}"),
        }
        // Pub/sub is the fast path. Repair missed messages after a subscriber
        // outage without blocking the game loop on every room every tick.
        let repair = channels.clone();
        let mut shutdown = channels.shutdown.subscribe();
        rt.spawn(async move {
            loop {
                tokio::select! {
                    _ = shutdown.changed() => break,
                    _ = tokio::time::sleep(std::time::Duration::from_secs(20)) => {}
                }
                let codes: std::collections::HashSet<_> = repair
                    .player_rooms
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .values()
                    .cloned()
                    .collect();
                for code in codes {
                    let event = match store.room_async(&code).await {
                        Ok(Some(room)) => StoreEvent::Upsert {
                            room: Box::new(room),
                        },
                        Ok(None) => StoreEvent::Delete { code },
                        Err(err) => {
                            tracing::warn!("valkey reconciliation: {err}");
                            break;
                        }
                    };
                    if let Ok(mut q) = repair.remote_events.lock() {
                        q.push(event);
                    }
                    repair.notify_bevy();
                }
            }
        });
    }

    let web_dir = web_dir();
    let addr: SocketAddr = std::env::var("BONES_ADDR")
        .unwrap_or_else(|_| "0.0.0.0:8080".into())
        .parse()
        .expect("BONES_ADDR");

    let shutdown = channels.shutdown.clone();
    let bevy_channels = channels.clone();
    let bevy = std::thread::spawn(move || {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins.build().disable::<ScheduleRunnerPlugin>())
            .insert_resource(bevy_channels)
            .add_plugins(BonesGamePlugin);
        loop {
            let channels = app.world().resource::<plugin::NetChannels>().clone();
            channels
                .bevy_tick_ms
                .store(crate::game::now_ms(), Ordering::Relaxed);
            app.update();
            if app.should_exit().is_some() {
                break;
            }
            if channels.has_pending()
                || plugin::timeout_due(app.world())
                || plugin::bot_due(app.world())
            {
                continue;
            }
            let wait = plugin::next_idle_wait(app.world());
            channels.wake.wait_timeout(wait);
        }
    });

    rt.block_on(server::serve(channels, web_dir, addr));

    let _ = shutdown.send(true);
    let _ = bevy.join();
}

fn web_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("BONES_WEB_DIR") {
        return PathBuf::from(dir);
    }
    let candidates = [
        PathBuf::from("web"),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web"),
    ];
    for path in candidates {
        if path.join("index.html").exists() {
            return path;
        }
    }
    PathBuf::from("web")
}
