//! `bluemap` — 1:1 native Rust interactive web map plugin replacing BlueMap.
//!
//! Features:
//! - HOCON `*.conf` parser compatible with `core.conf`, `plugin.conf`, `webapp.conf`,
//!   `webserver.conf`, and `maps/*.conf`
//! - Embedded `axum` + Tokio HTTP/WS server with auto-port (`bind = "auto"` / `"0"`) support
//! - Zero-CDN embedded interactive HTML5 Canvas map SPA (`web/index.html`) with Dark/Light
//!   theme, VI/EN toggle, live player pins, marker CRUD panel, world switcher, zoom/pan
//! - Throttled `PlayerMove` listener writing into `DashMap` with zero-alloc unchanged fast path
//! - `/bm` and `/bluemap` command suite + `permcore` bilingual metadata

pub mod commands;
pub mod config;
pub mod engine;
pub mod tiles;
pub mod web;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;

use abi_support::i18n::I18n;
use parking_lot::Mutex;
use soulshale_plugin::prelude::*;

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

use crate::config::BlueMapConfig;
use crate::engine::{BlueMapEngine, Position3D, Rotation3D};
use crate::web::WebServerHandle;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "bluemap";

/// Minimum interval between `PlayerMove` updates propagated to the engine (milliseconds).
const MOVE_THROTTLE_MS: i64 = 250;

/// Concurrent plugin state for `bluemap`.
#[derive(Debug)]
pub struct BlueMapPlugin {
    pub engine: Arc<BlueMapEngine>,
    pub i18n: Arc<I18n>,
    webserver: Mutex<Option<WebServerHandle>>,
}

impl ConcurrentPlugin for BlueMapPlugin {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/bluemap"));
        let _ = BlueMapConfig::ensure_default_files(&data_dir);
        let cfg = BlueMapConfig::load_from_dir(&data_dir);
        let i18n = Arc::new(I18n::load(&data_dir, "vi", &[("en", EN_YML), ("vi", VI_YML)]));
        let engine = Arc::new(BlueMapEngine::new(data_dir, cfg));

        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        register_listeners(load)?;

        Ok(Self {
            engine,
            i18n,
            webserver: Mutex::new(None),
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        commands::register_perm_meta();

        let cfg = self.engine.config();
        for warn in &cfg.warnings {
            soulshale_plugin::warn!("{PLUGIN_ID}: {warn}");
        }
        if cfg.webserver.enabled {
            let bind_addr = cfg.webserver.bind_addr();
            match WebServerHandle::start(Arc::clone(&self.engine), bind_addr) {
                Ok(handle) => {
                    soulshale_plugin::info!(
                        "{PLUGIN_ID} v{} web server listening at http://{} ({} maps)",
                        env!("CARGO_PKG_VERSION"),
                        handle.local_addr(),
                        cfg.maps.len()
                    );
                    *self.webserver.lock() = Some(handle);
                }
                Err(err) => {
                    soulshale_plugin::warn!(
                        "{PLUGIN_ID}: failed binding webserver on {bind_addr}: {err}"
                    );
                }
            }
        } else {
            soulshale_plugin::info!(
                "{PLUGIN_ID} v{} enabled with webserver disabled ({} maps)",
                env!("CARGO_PKG_VERSION"),
                cfg.maps.len()
            );
        }
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        if let Some(handle) = self.webserver.lock().take() {
            handle.shutdown();
        }
        soulshale_plugin::info!("{PLUGIN_ID} disabled cleanly");
        Ok(())
    }
}

fn register_listeners(load: &mut Load<BlueMapPlugin, soulshale_plugin::Concurrent>) -> Result<()> {
    load.on::<event::PlayerJoin>().handle(|plugin, _ctx, ev| {
        let uuid = ev.player();
        let uuid_str = format_uuid(uuid);
        let name = ev.name().to_owned();
        let (world, pos, rot) = match Player::new(uuid).position() {
            Ok(loc) => (
                world_name(loc.world),
                Position3D {
                    x: loc.pos.x,
                    y: loc.pos.y,
                    z: loc.pos.z,
                },
                Rotation3D {
                    pitch: f64::from(loc.pitch),
                    yaw: f64::from(loc.yaw),
                    roll: 0.0,
                },
            ),
            Err(_) => (
                "Overworld".to_owned(),
                Position3D {
                    x: 0.0,
                    y: 64.0,
                    z: 0.0,
                },
                Rotation3D {
                    pitch: 0.0,
                    yaw: 0.0,
                    roll: 0.0,
                },
            ),
        };
        plugin.engine.upsert_player_join(
            uuid.to_u128(),
            uuid_str,
            name,
            world.clone(),
            pos,
            rot,
            "survival".to_owned(),
        );
        if let Ok(loc) = Player::new(uuid).position() {
            let map_id = plugin.engine.config().map_id_for_world(&world);
            crate::tiles::schedule_region_snapshot(
                Arc::clone(&plugin.engine),
                loc.world,
                map_id,
                (loc.pos.x.floor() as i32) >> 4,
                (loc.pos.z.floor() as i32) >> 4,
                3,
            );
        }
        Ok(())
    })?;

    load.on::<event::PlayerLeave>().handle(|plugin, _ctx, ev| {
        plugin.engine.remove_player(ev.player().to_u128());
        Ok(())
    })?;

    load.on::<event::PlayerMove>().handle(|plugin, _ctx, ev| {
        let from = ev.from();
        let to = ev.to();
        if (from.pos.x - to.pos.x).abs() < 0.05
            && (from.pos.y - to.pos.y).abs() < 0.05
            && (from.pos.z - to.pos.z).abs() < 0.05
        {
            return Ok(());
        }
        let uuid = ev.player();
        let world = world_name(to.world);
        plugin.engine.update_player_move(
            uuid.to_u128(),
            &world,
            Position3D {
                x: to.pos.x,
                y: to.pos.y,
                z: to.pos.z,
            },
            Rotation3D {
                pitch: f64::from(to.pitch),
                yaw: f64::from(to.yaw),
                roll: 0.0,
            },
            MOVE_THROTTLE_MS,
        );
        let from_cx = (from.pos.x.floor() as i32) >> 4;
        let from_cz = (from.pos.z.floor() as i32) >> 4;
        let to_cx = (to.pos.x.floor() as i32) >> 4;
        let to_cz = (to.pos.z.floor() as i32) >> 4;
        if from_cx != to_cx || from_cz != to_cz {
            let map_id = plugin.engine.config().map_id_for_world(&world);
            crate::tiles::schedule_region_snapshot(
                Arc::clone(&plugin.engine),
                to.world,
                map_id,
                to_cx,
                to_cz,
                2,
            );
        }
        Ok(())
    })?;

    load.on::<event::PlayerGameModeChange>()
        .handle(|plugin, _ctx, ev| {
            let gm = match ev.to() {
                1 => "creative",
                2 => "adventure",
                3 => "spectator",
                _ => "survival",
            };
            plugin.engine.update_player_gamemode(ev.player().to_u128(), gm);
            Ok(())
        })?;

    Ok(())
}

fn world_name(handle: WorldHandle) -> String {
    let mut name = String::from("Overworld");
    let _ = World(handle).info(|info| {
        // SAFETY: Host string slice is valid for the duration of the callback.
        if let Ok(folder) = unsafe { abi_support::ffi::read_str(info.folder) }
            && !folder.is_empty()
        {
            name = folder.to_owned();
        }
    });
    name
}

fn format_uuid(u: Uuid) -> String {
    uuid::Uuid::from_u128(u.to_u128()).hyphenated().to_string()
}

soulshale_plugin::export_plugin!(concurrent BlueMapPlugin);
