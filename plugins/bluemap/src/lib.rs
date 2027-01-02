//! `bluemap` — native Rust interactive web map plugin inspired by BlueMap.
//!
//! Features:
//! - HOCON `*.conf` parser compatible with `core.conf`, `plugin.conf`, `webapp.conf`,
//!  `webserver.conf`, and `maps/*.conf`
//! - Embedded `axum` + Tokio HTTP/WS server with auto-port (`bind = "auto"` / `"0"`) support
//! - Zero-CDN embedded interactive HTML5 Canvas map SPA (`web/index.html`) with Dark/Light
//!  theme, VI/EN toggle, live player pins, marker CRUD panel, world switcher, zoom/pan
//! - Throttled `PlayerMove` listener writing into `DashMap` with zero-alloc unchanged fast path
//! - `/bm` and `/bluemap` command suite + `permcore` bilingual metadata

pub mod assets;
pub mod commands;
pub mod config;
pub mod engine;
pub mod mesh;
pub mod service;
pub mod storage;
pub mod tiles;
pub mod web;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use abi_support::i18n::I18n;
use dashmap::DashMap;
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
/// Minimum interval between live chunk-render triggers per player while exploring (milliseconds).
const LIVE_RENDER_COOLDOWN_MS: i64 = 4_000;
/// Radius around the player for live movement renders (`1` = 9 chunks; prevents TPS spikes).
const LIVE_RENDER_RADIUS: i32 = 1;

/// Concurrent plugin state for `bluemap`.
#[derive(Debug)]
pub struct BlueMapPlugin {
    pub engine: Arc<BlueMapEngine>,
    pub i18n: Arc<I18n>,
    webserver: Mutex<Option<WebServerHandle>>,
    move_gate: DashMap<u128, (i64, i32, i32)>,
    render_gate: DashMap<u128, (i64, i32, i32)>,
    world_name_cache: DashMap<(u32, u32), String>,
    boot: Instant,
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
            move_gate: DashMap::new(),
            render_gate: DashMap::new(),
            world_name_cache: DashMap::new(),
            boot: Instant::now(),
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        commands::register_perm_meta();
        service::set_global_engine(Arc::clone(&self.engine));
        if let Err(err) = service::provide() {
            soulshale_plugin::warn!("{PLUGIN_ID}: failed providing {}: {err}", service::SERVICE_BLUEMAP_V1);
        }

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

        // Build texture atlas & block models off-thread when 3D meshes are enabled,
        // then kick off initial spawn-area terrain + 3D mesh snapshot.
        let eng_boot = Arc::clone(&self.engine);
        let init_radius = cfg.storage.initial_render_radius;
        if cfg.core.enable_3d_meshes {
            let _ = std::thread::Builder::new()
                .name("bluemap-atlas".to_owned())
                .spawn(move || {
                    let core = eng_boot.config().core;
                    match eng_boot.meshes().rebuild_assets(eng_boot.data_dir(), &core) {
                        Ok((tiles, hash, notes)) => {
                            for note in notes {
                                soulshale_plugin::info!("{PLUGIN_ID}: {note}");
                            }
                            if tiles > 0 {
                                soulshale_plugin::info!(
                                    "{PLUGIN_ID}: atlas ready ({tiles} tiles, hash={hash})"
                                );
                            }
                        }
                        Err(err) => {
                            soulshale_plugin::warn!("{PLUGIN_ID}: atlas build failed: {err}");
                        }
                    }
                    if init_radius > 0 {
                        let _ = scheduler::run_on(Owner::Global, 20, move |_ctx| {
                            let _ = tiles::schedule_world_spawn_render(Arc::clone(&eng_boot), None, init_radius);
                            Ok(())
                        });
                    }
                });
        } else if init_radius > 0 {
            let _ = scheduler::run_on(Owner::Global, 40, move |_ctx| {
                let _ = tiles::schedule_world_spawn_render(Arc::clone(&eng_boot), None, init_radius);
                Ok(())
            });
        }

        // Periodic SQLite retention prune & WAL checkpoint to keep bluemap_tiles.db lean.
        let prune_ticks = cfg.storage.prune_interval_secs.max(60).saturating_mul(20);
        let eng_prune = Arc::clone(&self.engine);
        let _ = scheduler::every(Owner::Global, prune_ticks, prune_ticks, move |_ctx| {
            let removed = eng_prune.prune_storage();
            if removed > 0 {
                soulshale_plugin::info!("{PLUGIN_ID}: pruned {removed} old terrain tile(s)");
            }
            Ok(())
        });

        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        let _ = service::withdraw();
        service::clear_global_engine();
        if let Some(handle) = self.webserver.lock().take() {
            handle.shutdown();
        }
        self.engine.tiles().checkpoint_store(true);
        self.engine.meshes().checkpoint(true);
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
                plugin.cached_world_name(loc.world),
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
        let key = ev.player().to_u128();
        plugin.move_gate.remove(&key);
        plugin.render_gate.remove(&key);
        plugin.engine.remove_player(key);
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
        let key = ev.player().to_u128();
        let to_cx = (to.pos.x.floor() as i32) >> 4;
        let to_cz = (to.pos.z.floor() as i32) >> 4;
        let from_cx = (from.pos.x.floor() as i32) >> 4;
        let from_cz = (from.pos.z.floor() as i32) >> 4;
        let chunk_changed = from_cx != to_cx || from_cz != to_cz;
        let now_ms = i64::try_from(plugin.boot.elapsed().as_millis()).unwrap_or(i64::MAX);
        if !chunk_changed
            && let Some(prev) = plugin.move_gate.get(&key)
            && now_ms.saturating_sub(prev.0) < MOVE_THROTTLE_MS
            && prev.1 == to_cx
            && prev.2 == to_cz
        {
            return Ok(());
        }
        plugin.move_gate.insert(key, (now_ms, to_cx, to_cz));
        let world = plugin.cached_world_name(to.world);
        plugin.engine.update_player_move(
            key,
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
        if chunk_changed {
            let rx = to_cx >> 1;
            let rz = to_cz >> 1;
            let should_render = match plugin.render_gate.get(&key) {
                Some(prev) => {
                    (prev.1 != rx || prev.2 != rz)
                        && now_ms.saturating_sub(prev.0) >= LIVE_RENDER_COOLDOWN_MS
                }
                None => true,
            };
            if should_render {
                plugin.render_gate.insert(key, (now_ms, rx, rz));
                let map_id = plugin.engine.config().map_id_for_world(&world);
                crate::tiles::schedule_region_snapshot(
                    Arc::clone(&plugin.engine),
                    to.world,
                    map_id,
                    to_cx,
                    to_cz,
                    LIVE_RENDER_RADIUS,
                );
            }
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

impl BlueMapPlugin {
    fn cached_world_name(&self, handle: WorldHandle) -> String {
        let key = (handle.index, handle.generation);
        if let Some(cached) = self.world_name_cache.get(&key) {
            return cached.clone();
        }
        let name = world_name(handle);
        self.world_name_cache.insert(key, name.clone());
        name
    }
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
