//! Unified PlayerWarps + Server Warps engine (1:1 AxPlayerWarps integration inside `adminsuite`).
//!
//! Directly reads sibling `../AxPlayerWarps/` YAML configuration and all 9 `guis/*.yml`
//! templates (falling back to `data_dir()`), stores both Server Warps (`is_server_warp = true`)
//! and Player Warps in SQLite WAL (`playerwarps.db`), supports multi-currency (`Vault`,
//! `PlayerPoints`, `Level`, `Experience`, custom placeholders), exports `playerwarps.v1` C-ABI
//! service and `%axplayerwarps_*%` placeholders.

pub mod commands;
pub mod config;
pub mod economy;
pub mod error;
pub mod gui;
pub mod model;
pub mod service;
pub mod storage;
pub mod teleport;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use abi_support::ffi::read_str;
use parking_lot::RwLock;
use soulshale_plugin::prelude::*;
use soulshale_plugin::OfflinePlayer;

use self::config::PluginConfigBundle;
use self::error::PwResult;
use self::gui::GuiManager;
use self::model::format_uuid;
use self::storage::{NewWarp, WarpStorage};
use self::teleport::TeleportManager;

/// Legacy identifier preserved for `playerwarps` compatibility.
pub const PLUGIN_ID: &str = "playerwarps";

/// Shared concurrent runtime state for unified player & server warps.
#[derive(Debug)]
pub struct PluginState {
    /// Plugin data directory (`plugins/adminsuite`).
    pub data_dir: PathBuf,
    /// Active YAML config, currencies, hooks, input, lang, and 9 GUI templates.
    pub bundle: RwLock<PluginConfigBundle>,
    /// SQLite WAL database (`playerwarps.db`).
    pub storage: WarpStorage,
    /// Active Chest GUI sessions & chat prompts.
    pub gui: GuiManager,
    /// Pending confirmations and warmup teleports.
    pub teleports: TeleportManager,
}

impl PluginState {
    /// Initializes unified warp state, loading sibling `../AxPlayerWarps/` YAML configs
    /// and opening `playerwarps.db` (preferring existing `../playerwarps/playerwarps.db` if present,
    /// else `data_dir/playerwarps.db`).
    pub fn init(data_dir: PathBuf) -> PwResult<Self> {
        let _ = std::fs::create_dir_all(&data_dir);
        let config_dir = PluginConfigBundle::resolve_config_dir(&data_dir);
        let bundle = PluginConfigBundle::load_from_dir(&config_dir)?;
        let db_path = resolve_db_path(&data_dir);
        let storage = WarpStorage::open(&db_path)?;
        Ok(Self {
            data_dir,
            bundle: RwLock::new(bundle),
            storage,
            gui: GuiManager::new(),
            teleports: TeleportManager::new(),
        })
    }

    /// Reloads all AxPlayerWarps YAML configs and GUI templates from disk.
    pub fn reload_config(&self) -> PwResult<Vec<String>> {
        let config_dir = PluginConfigBundle::resolve_config_dir(&self.data_dir);
        let reloaded = PluginConfigBundle::load_from_dir(&config_dir)?;
        let warnings = reloaded.warnings.clone();
        *self.bundle.write() = reloaded;
        Ok(warnings)
    }

    /// Idempotently imports legacy CMI `Saves/Warps.yml` entries as Server Warps
    /// (`is_server_warp = true`, category `"server"`).
    pub fn import_cmi_warps(&self, cmi_warps: &BTreeMap<String, crate::model::WarpEntry>) -> usize {
        let mut imported = 0usize;
        for entry in cmi_warps.values() {
            if self
                .storage
                .get_warp_by_name(&entry.name, false)
                .ok()
                .flatten()
                .is_some()
            {
                continue;
            }
            let input = NewWarp {
                name: entry.name.clone(),
                owner_uuid: "00000000-0000-0000-0000-000000000000".to_owned(),
                owner_name: entry
                    .creator
                    .clone()
                    .unwrap_or_else(|| "Server".to_owned()),
                world: entry.location.world.clone(),
                x: entry.location.x,
                y: entry.location.y,
                z: entry.location.z,
                yaw: entry.location.yaw,
                pitch: entry.location.pitch,
                currency: String::new(),
                is_server_warp: true,
            };
            if let Ok(created) = self.storage.create_warp(&input, false) {
                let _ = self.storage.update_category(created.id, "server");
                let _ = self.storage.update_icon(created.id, "BEACON");
                imported += 1;
            }
        }
        imported
    }
}

fn resolve_db_path(data_dir: &std::path::Path) -> PathBuf {
    let local = data_dir.join("playerwarps.db");
    if local.is_file() {
        return local;
    }
    if let Some(parent) = data_dir.parent() {
        let sibling = parent.join("playerwarps").join("playerwarps.db");
        if sibling.is_file() {
            return sibling;
        }
    }
    local
}

/// Extracts a world's folder name from its [`WorldHandle`].
#[must_use]
pub fn world_folder_name(handle: WorldHandle) -> Option<String> {
    let mut name = None;
    let _ = World(handle).info(|wi| {
        // SAFETY: Host guarantees `wi.folder` is valid for the duration of the `info` callback.
        if let Ok(folder) = unsafe { read_str(wi.folder) }
            && !folder.is_empty()
        {
            name = Some(folder.to_owned());
        }
    });
    name
}

/// Resolves a player username into `(canonical_uuid_string, real_name)` via online players,
/// Soulshale's `OfflinePlayer` cache, or existing database records.
#[must_use]
pub fn resolve_player_identity(state: &PluginState, name: &str) -> Option<(String, String)> {
    if let Ok(p) = Player::find(name) {
        let real = p.name().unwrap_or_else(|_| name.to_owned());
        return Some((format_uuid(p.uuid()), real));
    }
    if let Ok((op, real)) = OfflinePlayer::find(name) {
        return Some((format_uuid(op.uuid), real));
    }
    state.storage.lookup_known_player(name).ok().flatten()
}

/// Registers `playerwarps.v1` and `%axplayerwarps_*%` placeholders.
pub fn register_services(state: Arc<PluginState>) {
    service::register_all(state);
}

/// Withdraws `playerwarps.v1` and `%axplayerwarps_*%` placeholders.
pub fn withdraw_services() {
    service::withdraw_all();
}
