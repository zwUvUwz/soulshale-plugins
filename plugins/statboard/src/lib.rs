//! `statboard` — 1:1 native Rust Soulshale replacement for `PlayerStats.jar`.
//!
//! Features:
//! - Exact 5-table SQLite WAL parity with `../PlayerStats/playerstats.db`:
//!   `player_totals`, `player_block_stats`, `player_entity_kills`, `player_interactions`,
//!   `player_item_stats`.
//! - Direct read compatibility with `../PlayerStats/config.yml` (fallback: plugin data dir).
//! - Commands: `/playerstats` & `/ps` `[player] [detail|gui|top|reload|status]`,
//!   `/playerstatshelp` & `/pshelp`.
//! - Interactive 27-slot Chest GUI via `abi_support::menu::OpenMenuTracker`.
//! - `%playerstats_*%` placeholder namespace at `ServicePriority::Highest`.
//! - Versioned `statboard.v1` C-ABI service table for cross-plugin reads.

pub mod abi_service;
pub mod commands;
pub mod config;
pub mod error;
pub mod format;
pub mod gui;
pub mod listeners;
pub mod model;
pub mod placeholders;
pub mod service;
pub mod storage;


/// Submits permission metadata to `permcore.meta.v1` when available.
pub(crate) fn register_permission_meta() {
    const META: &[(&str, &str, &str, &str, u32)] = &[
        ("playerstats.view.self", "Xem thống kê của bản thân", "View own player statistics", "/stb", 1),
        ("playerstats.view.other", "Xem thống kê của người chơi khác", "View other players' statistics", "/stb", 2),
        ("playerstats.admin", "Quản trị và tải lại StatBoard", "Administer and reload StatBoard", "/stb reload", 2),
    ];
    for &(node, desc_vi, desc_en, command, default_val) in META {
        abi_support::perms::register_perm_meta(node, desc_vi, desc_en, command, default_val);
    }
}

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;

use abi_support::ffi::uuid_to_bytes;
use abi_support::i18n::I18n;
use parking_lot::{Mutex, RwLock};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Load, Player, scheduler};
use uuid::Uuid as StdUuid;

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

use crate::config::PluginSettings;
use crate::gui::StatGui;
use crate::service::StatsService;
use crate::storage::StatsStorage;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "statboard";

/// Hot-reloadable runtime configuration snapshot.
#[derive(Clone, Debug)]
pub struct RuntimeState {
    /// Loaded `PlayerStats/config.yml` settings.
    pub settings: PluginSettings,
    /// Resolved SQLite database path.
    pub db_path: PathBuf,
    /// Config file source path, if loaded from disk.
    pub config_source: Option<PathBuf>,
    /// Non-fatal parse/read warning, if any.
    pub warning: Option<String>,
}

impl RuntimeState {
    /// Loads settings from `../PlayerStats/config.yml` (fallback: `data_dir/config.yml`).
    #[must_use]
    pub fn load(data_dir: &std::path::Path) -> Self {
        let (settings, db_path, config_source, warning) =
            PluginSettings::load_with_fallback(data_dir);
        Self {
            settings,
            db_path,
            config_source,
            warning,
        }
    }
}

/// Main concurrent Soulshale plugin struct for `statboard`.
#[derive(Debug)]
pub struct StatBoard {
    data_dir: PathBuf,
    runtime: RwLock<Arc<RuntimeState>>,
    i18n: Arc<I18n>,
    stats: Arc<StatsService>,
    gui: Arc<StatGui>,
    flush_task: Mutex<Option<scheduler::TaskId>>,
}

impl StatBoard {
    /// Returns the shared multi-language catalog.
    #[must_use]
    pub fn i18n(&self) -> &Arc<I18n> {
        &self.i18n
    }

    /// Returns a cheap snapshot of the active runtime configuration.
    #[must_use]
    pub fn runtime(&self) -> Arc<RuntimeState> {
        Arc::clone(&self.runtime.read())
    }

    /// Returns the shared statistics service.
    #[must_use]
    pub fn stats(&self) -> &Arc<StatsService> {
        &self.stats
    }

    /// Returns the Chest GUI session manager.
    #[must_use]
    pub fn gui(&self) -> &Arc<StatGui> {
        &self.gui
    }

    /// Atomically reloads `config.yml` from disk.
    pub fn reload_runtime(&self) -> Arc<RuntimeState> {
        let fresh = Arc::new(RuntimeState::load(&self.data_dir));
        *self.runtime.write() = Arc::clone(&fresh);
        self.i18n.reload();
        fresh
    }
}

impl ConcurrentPlugin for StatBoard {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/statboard"));
        let runtime = Arc::new(RuntimeState::load(&data_dir));
        let i18n = Arc::new(I18n::load(&data_dir, "vi", &[("en", EN_YML), ("vi", VI_YML)]));
        let storage = Arc::new(StatsStorage::open(&runtime.db_path).map_err(|e| {
            Error::msg(format!(
                "failed to open {}: {e}",
                runtime.db_path.display()
            ))
        })?);
        let stats = Arc::new(StatsService::new(storage));
        let gui = Arc::new(StatGui::new());

        abi_service::set_global_stats(Arc::clone(&stats));
        abi_service::provide()?;
        placeholders::register(Arc::clone(&stats))?;
        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        listeners::register_listeners(load)?;

        Ok(Self {
            data_dir,
            runtime: RwLock::new(runtime),
            i18n,
            stats,
            gui,
            flush_task: Mutex::new(None),
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        register_permission_meta();
        let rt = self.runtime();
        if let Some(warn) = &rt.warning {
            soulshale_plugin::warn!("{PLUGIN_ID}: {warn}");
        }

        // Seed already-online players in case of hot reload.
        if let Ok(online) = Player::online() {
            for p in online {
                let uuid = StdUuid::from_bytes(uuid_to_bytes(p.uuid()));
                let name = p.name().unwrap_or_default();
                self.stats.on_join(uuid, &name);
            }
        }

        let flush_ticks = rt.settings.storage.flush_interval_ticks.max(20);
        let stats_for_task = Arc::clone(&self.stats);
        let task_id = scheduler::every(Owner::Global, flush_ticks, flush_ticks, move |_ctx| {
            if let Err(e) = stats_for_task.flush_dirty() {
                soulshale_plugin::warn!("{PLUGIN_ID}: periodic flush failed: {e}");
            }
            Ok(())
        })?;
        *self.flush_task.lock() = Some(task_id);

        let players = self.stats.storage().total_player_count().unwrap_or(0);
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (db={}, players={}, flush_ticks={flush_ticks}, namespace=%{}_*%)",
            env!("CARGO_PKG_VERSION"),
            rt.db_path.display(),
            players,
            placeholders::NAMESPACE,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        if let Some(task_id) = self.flush_task.lock().take() {
            let _ = task_id.cancel();
        }
        placeholders::unregister();
        let _ = abi_service::withdraw();
        abi_service::clear_global_stats();
        self.gui.clear();
        if let Err(e) = self.stats.flush_dirty() {
            soulshale_plugin::warn!("{PLUGIN_ID}: shutdown flush failed: {e}");
        }
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent StatBoard);
