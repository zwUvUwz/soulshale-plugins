//! `regionedit` — 1:1 native Rust WorldEdit core replacement for Soulshale.
//!
//! Features:
//! - Direct compatibility with sibling `../WorldEdit/config.yml` (fallback `data_dir()`).
//! - Per-player `EditSession` with cuboid selection, clipboard, and bounded undo/redo history.
//! - Pattern (`stone`, `50%stone,50%cobblestone`, `#clipboard`, blockstates) and Mask
//!   (`air`, `!air`, `stone,dirt`, `#solid`, `#existing`, `#liquid`) parsers.
//! - Tick-budgeted chunked world mutations via `Owner::World` so server TPS remains 20.
//! - Sponge Schematic v2/v3 `.schem` gzipped NBT save/load/list/delete with JSON fallback.
//! - Selection wand (`wooden_axe`), navigation wand (`compass`), and `/thru /jumpto /up /ascend /descend /ceil`.
//! - Versioned C-ABI `regionedit.v1` service exported via `abi_support::service::provide`.

pub mod bulk;
pub mod clipboard;
pub mod commands;
pub mod config;
pub mod editor;
pub mod error;
pub mod geometry;
pub mod listeners;
pub mod pattern;
pub mod schematic;
pub mod service;
pub mod session;
pub mod tools;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use abi_support::i18n::I18n;
use dashmap::DashMap;
use parking_lot::{Mutex, RwLock};
use soulshale_plugin::prelude::*;

use crate::config::{DEFAULT_PLUGIN_CONFIG_TOML, PluginConfig, WorldEditConfig};
use crate::service::RegionEditServiceState;
use crate::session::EditSession;

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "regionedit";

/// Hot-reloadable runtime snapshot (WorldEdit config, native overrides, resolved directories).
#[derive(Clone, Debug)]
pub struct RuntimeSnapshot {
    /// Native `config.toml` tuning overrides.
    pub plugin_cfg: PluginConfig,
    /// Resolved WorldEdit directory (`../WorldEdit` if present, else `data_dir`).
    pub worldedit_dir: PathBuf,
    /// Resolved schematics directory (`<worldedit_dir>/<saving.dir>`).
    pub schematics_dir: PathBuf,
    /// Parsed `config.yml` settings.
    pub config: WorldEditConfig,
    /// Source file loaded for `config.yml`, if any.
    pub config_source: Option<PathBuf>,
    /// Optional non-fatal warning from config load.
    pub load_warning: Option<String>,
}

impl RuntimeSnapshot {
    /// Loads `config.toml` and `config.yml` from disk with sibling `../WorldEdit` preference.
    pub fn load_from_disk(data_dir: &Path) -> Self {
        let plugin_cfg = PluginConfig::load_from_path(&data_dir.join("config.toml"));
        let worldedit_dir = plugin_cfg.resolve_worldedit_dir(data_dir);
        let (config, config_source, load_warning) =
            WorldEditConfig::load_with_fallback(&worldedit_dir, data_dir);
        let schematics_dir = config.schematics_dir(&worldedit_dir);
        Self {
            plugin_cfg,
            worldedit_dir,
            schematics_dir,
            config,
            config_source,
            load_warning,
        }
    }
}

/// Main concurrent Soulshale plugin state for `regionedit`.
#[derive(Debug)]
pub struct RegionEdit {
    data_dir: PathBuf,
    runtime: Arc<RwLock<Arc<RuntimeSnapshot>>>,
    sessions: Arc<DashMap<uuid::Uuid, Arc<Mutex<EditSession>>>>,
    /// Localized message catalog.
    pub i18n: Arc<I18n>,
}

impl RegionEdit {
    /// Returns a cheap clone of the current runtime configuration snapshot.
    pub fn runtime(&self) -> Arc<RuntimeSnapshot> {
        Arc::clone(&*self.runtime.read())
    }

    /// Returns the shared map of all active per-player edit sessions.
    pub fn sessions(&self) -> &Arc<DashMap<uuid::Uuid, Arc<Mutex<EditSession>>>> {
        &self.sessions
    }

    /// Gets or creates the [`EditSession`] for `player`.
    pub fn session(&self, player: uuid::Uuid) -> Arc<Mutex<EditSession>> {
        self.sessions
            .entry(player)
            .or_insert_with(|| Arc::new(Mutex::new(EditSession::new())))
            .clone()
    }

    /// Resolves a world's folder or dimension name from its [`WorldHandle`].
    pub fn world_name(&self, world: WorldHandle) -> Option<String> {
        let mut name = None;
        let _ = World(world).info(|info| {
            // SAFETY: host lends `info.folder` for the duration of this closure.
            let folder = unsafe { abi_support::ffi::read_str(info.folder) }.unwrap_or("");
            // SAFETY: host lends `info.dimension` for the duration of this closure.
            let dim = unsafe { abi_support::ffi::read_str(info.dimension) }.unwrap_or("");
            let chosen = if !folder.is_empty() { folder } else { dim };
            if !chosen.is_empty() {
                name = Some(chosen.to_owned());
            }
        });
        name
    }

    /// Atomically reloads `config.toml`, `config.yml`, and locale files from disk.
    pub fn reload_runtime(&self) -> Arc<RuntimeSnapshot> {
        self.i18n.reload();
        let fresh = Arc::new(RuntimeSnapshot::load_from_disk(&self.data_dir));
        *self.runtime.write() = Arc::clone(&fresh);
        fresh
    }
}

impl ConcurrentPlugin for RegionEdit {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let _ = load.config(DEFAULT_PLUGIN_CONFIG_TOML);
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/regionedit"));
        let i18n = Arc::new(I18n::load(&data_dir, "vi", &[("en", EN_YML), ("vi", VI_YML)]));
        let snapshot = Arc::new(RuntimeSnapshot::load_from_disk(&data_dir));
        let sessions = Arc::new(DashMap::new());

        service::set_global_state(Arc::new(RegionEditServiceState {
            sessions: Arc::clone(&sessions),
        }));
        service::provide()?;

        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        listeners::register_listeners(load)?;

        Ok(Self {
            data_dir,
            runtime: Arc::new(RwLock::new(snapshot)),
            sessions,
            i18n,
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        abi_support::perms::register_perm_meta("regionedit.wand", "Nhận và sử dụng công cụ chọn vùng (wand)", "Get and use the selection wand", "//wand", 2);
        abi_support::perms::register_perm_meta("regionedit.selection.*", "Tất cả lệnh chọn vùng (pos1/pos2/expand/shift)", "All region selection commands", "//pos1", 2);
        abi_support::perms::register_perm_meta("regionedit.region.*", "Tất cả lệnh chỉnh sửa vùng (set/replace/walls/drain)", "All region editing commands", "//set", 2);
        abi_support::perms::register_perm_meta("regionedit.clipboard.*", "Tất cả lệnh bảng tạm (copy/cut/paste/rotate)", "All clipboard commands", "//copy", 2);
        abi_support::perms::register_perm_meta("regionedit.history.*", "Hoàn tác và làm lại thao tác (undo/redo)", "Undo and redo history commands", "//undo", 2);
        abi_support::perms::register_perm_meta("regionedit.schematic.*", "Lưu và tải schematic", "Save and load schematics", "//schem", 2);
        abi_support::perms::register_perm_meta("regionedit.generation.*", "Tạo hình học (sphere/cyl/pyramid)", "Shape generation commands", "//sphere", 2);
        abi_support::perms::register_perm_meta("regionedit.navigation.*", "Di chuyển nhanh (thru/jump/unstuck)", "Navigation helper commands", "/thru", 2);
        abi_support::perms::register_perm_meta("regionedit.admin", "Quyền quản trị RegionEdit", "Administer RegionEdit", "/re", 2);
        abi_support::perms::register_perm_meta("regionedit.*", "Toàn bộ quyền RegionEdit", "All RegionEdit permissions", "/re", 2);
        let rt = self.runtime();
        if let Some(ref warn) = rt.load_warning {
            soulshale_plugin::warn!("{PLUGIN_ID}: {warn}");
        }
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (wand={}, history={}, disallowed={}, schematics={}, service={})",
            env!("CARGO_PKG_VERSION"),
            rt.config.wand_item,
            rt.config.history.size,
            rt.config.limits.disallowed_blocks.len(),
            rt.schematics_dir.display(),
            service::SERVICE_REGIONEDIT_V1,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        let _ = service::withdraw();
        service::clear_global_state();
        self.sessions.clear();
        soulshale_plugin::info!("{PLUGIN_ID}: cleanly shut down.");
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent RegionEdit);
