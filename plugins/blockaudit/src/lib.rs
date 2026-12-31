//! `blockaudit` — 1:1 native Rust replacement for `CoreProtect 23.3`.
//!
//! Features:
//! - Exact 18-table SQLite WAL schema parity reading and writing sibling
//!   `../CoreProtect/database.db` (fallback `data_dir()/database.db`) with zero data loss.
//! - High-throughput bounded-channel async batch consumer flushing transactions off the game tick.
//! - Complete CoreProtect query grammar (`u:`, `t:`, `r:`, `a:`, `i:`, `e:`, `#preview`, `#verbose`,
//!   `#silent`, `#count`), inspector mode, tick-budgeted rollback/restore/undo/preview, and purge.
//! - Exports the `blockaudit.v1` C-ABI service via `abi_support::service::provide`.

pub mod commands;
pub mod config;
pub mod consumer;
pub mod error;
pub mod listeners;
pub mod query;
pub mod rollback;
pub mod schema;
pub mod service;
pub mod storage;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use abi_support::i18n::I18n;
use dashmap::{DashMap, DashSet};
use parking_lot::RwLock;
use soulshale_plugin::prelude::*;

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

use crate::commands::PaginatedOutput;
use crate::config::{
    CoreProtectConfig, DEFAULT_PLUGIN_CONFIG_TOML, LanguagePack, PluginConfig,
};
use crate::consumer::AuditConsumer;
use crate::rollback::{RollbackManager, SenderKey};
use crate::service::AuditServiceState;
use crate::storage::AuditStorage;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "blockaudit";

/// Hot-reloadable runtime snapshot (configuration, language pack, and resolved paths).
#[derive(Clone, Debug)]
pub struct RuntimeSnapshot {
    /// Native `config.toml` tuning overrides.
    pub plugin_cfg: PluginConfig,
    /// Resolved CoreProtect directory (`../CoreProtect` if present, else `data_dir`).
    pub coreprotect_dir: PathBuf,
    /// Active SQLite database file path.
    pub db_path: PathBuf,
    /// Parsed `config.yml` settings.
    pub config: CoreProtectConfig,
    /// Loaded `language.yml` phrases.
    pub lang: Arc<LanguagePack>,
    /// Source file loaded for `config.yml`, if any.
    pub config_source: Option<PathBuf>,
    /// Optional non-fatal warning during config load.
    pub load_warning: Option<String>,
}

impl RuntimeSnapshot {
    /// Loads `config.toml`, `config.yml`, and `language.yml` from disk.
    pub fn load_from_disk(data_dir: &Path) -> Self {
        let plugin_cfg = PluginConfig::load_from_path(&data_dir.join("config.toml"));
        let coreprotect_dir = plugin_cfg.resolve_coreprotect_dir(data_dir);
        let (config, config_source, load_warning) =
            CoreProtectConfig::load_with_fallback(&coreprotect_dir, data_dir);
        let db_path = plugin_cfg.resolve_db_path(&coreprotect_dir, data_dir);
        let lang = Arc::new(LanguagePack::load(&coreprotect_dir, data_dir));
        Self {
            plugin_cfg,
            coreprotect_dir,
            db_path,
            config,
            lang,
            config_source,
            load_warning,
        }
    }
}

/// Main concurrent Soulshale plugin state for `blockaudit`.
#[derive(Debug)]
pub struct BlockAudit {
    data_dir: PathBuf,
    runtime: Arc<RwLock<Arc<RuntimeSnapshot>>>,
    i18n: Arc<I18n>,
    storage: Arc<AuditStorage>,
    consumer: Arc<AuditConsumer>,
    rollback: Arc<RollbackManager>,
    pub(crate) inspectors: Arc<DashSet<uuid::Uuid>>,
    has_inspectors: AtomicBool,
    world_name_cache: DashMap<(u32, u32), String>,
    pub(crate) inspect_debounce: DashMap<uuid::Uuid, Instant>,
    pub(crate) open_containers: DashMap<uuid::Uuid, (String, BlockPos)>,
    pagination: Arc<DashMap<SenderKey, PaginatedOutput>>,
}

impl BlockAudit {
    /// Returns the shared multi-language catalog.
    pub fn i18n(&self) -> &Arc<I18n> {
        &self.i18n
    }

    /// Returns a cheap snapshot of active configs and language phrases.
    pub fn runtime(&self) -> Arc<RuntimeSnapshot> {
        Arc::clone(&*self.runtime.read())
    }

    /// Returns the shared SQLite WAL storage engine.
    pub fn storage(&self) -> &Arc<AuditStorage> {
        &self.storage
    }

    /// Returns the shared async batch consumer.
    pub fn consumer(&self) -> &Arc<AuditConsumer> {
        &self.consumer
    }

    /// Returns the shared rollback/restore/preview manager.
    pub fn rollback(&self) -> &Arc<RollbackManager> {
        &self.rollback
    }

    /// Returns the shared pagination store for `/co page <n>`.
    pub fn pagination(&self) -> &Arc<DashMap<SenderKey, PaginatedOutput>> {
        &self.pagination
    }

    /// Checks whether `player` currently has block inspector mode enabled.
    #[inline]
    pub fn is_inspecting(&self, player: uuid::Uuid) -> bool {
        if !self.has_inspectors.load(Ordering::Relaxed) {
            return false;
        }
        self.inspectors.contains(&player)
    }

    /// Toggles block inspector mode for `player`; returns the new enabled state.
    pub fn toggle_inspector(&self, player: uuid::Uuid) -> bool {
        let enabled = if self.inspectors.remove(&player).is_some() {
            false
        } else {
            self.inspectors.insert(player);
            true
        };
        self.has_inspectors
            .store(!self.inspectors.is_empty(), Ordering::Relaxed);
        enabled
    }

    /// Resolves a world's folder or dimension name from its [`WorldHandle`] (cached per handle).
    pub fn world_name(&self, world: WorldHandle) -> Option<String> {
        let key = (world.index, world.generation);
        if let Some(cached) = self.world_name_cache.get(&key) {
            return Some(cached.clone());
        }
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
        if let Some(ref resolved) = name {
            self.world_name_cache.insert(key, resolved.clone());
        }
        name
    }

    /// Atomically reloads `config.toml`, `config.yml`, and `language.yml` from disk.
    pub fn reload_runtime(&self) -> Arc<RuntimeSnapshot> {
        let fresh = Arc::new(RuntimeSnapshot::load_from_disk(&self.data_dir));
        *self.runtime.write() = Arc::clone(&fresh);
        self.i18n.set_locale(&fresh.config.language);
        self.i18n.reload();
        fresh
    }
}

impl ConcurrentPlugin for BlockAudit {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let _ = load.config(DEFAULT_PLUGIN_CONFIG_TOML);
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/blockaudit"));
        let snapshot = Arc::new(RuntimeSnapshot::load_from_disk(&data_dir));
        let locale = if snapshot.config.language.trim().is_empty() {
            "vi"
        } else {
            snapshot.config.language.as_str()
        };
        let i18n = Arc::new(I18n::load(&data_dir, locale, &[("en", EN_YML), ("vi", VI_YML)]));

        let storage = Arc::new(AuditStorage::open(&snapshot.db_path).map_err(|e| {
            Error::msg(format!(
                "failed to open {}: {e}",
                snapshot.db_path.display()
            ))
        })?);

        let consumer = Arc::new(
            AuditConsumer::start(
                Arc::clone(&storage),
                snapshot.plugin_cfg.channel_capacity,
                snapshot.plugin_cfg.batch_size,
                Duration::from_millis(snapshot.plugin_cfg.flush_interval_ms),
            )
            .map_err(|e| Error::msg(format!("failed to start consumer: {e}")))?,
        );

        let inspectors = Arc::new(DashSet::new());
        let rollback = Arc::new(RollbackManager::new());
        let pagination = Arc::new(DashMap::new());

        service::set_global_state(Arc::new(AuditServiceState {
            storage: Arc::clone(&storage),
            consumer: Arc::clone(&consumer),
            inspectors: Arc::clone(&inspectors),
        }));
        service::provide()?;

        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        listeners::register_listeners(load)?;

        Ok(Self {
            data_dir,
            runtime: Arc::new(RwLock::new(snapshot)),
            i18n,
            storage,
            consumer,
            rollback,
            inspectors,
            has_inspectors: AtomicBool::new(false),
            world_name_cache: DashMap::new(),
            inspect_debounce: DashMap::new(),
            open_containers: DashMap::new(),
            pagination,
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        commands::register_perm_meta();
        let rt = self.runtime();
        if let Some(ref warn) = rt.load_warning {
            soulshale_plugin::warn!("{PLUGIN_ID}: {warn}");
        }
        let stats = self.storage.stats().unwrap_or_default();
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (db={}, blocks={}, users={}, worlds={}, flush={}ms, service={})",
            env!("CARGO_PKG_VERSION"),
            rt.db_path.display(),
            stats.block_rows,
            stats.user_rows,
            stats.world_rows,
            rt.plugin_cfg.flush_interval_ms,
            service::SERVICE_BLOCKAUDIT_V1,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        self.rollback.cancel_all();
        let flushed = self.consumer.shutdown();
        let _ = service::withdraw();
        service::clear_global_state();
        self.inspectors.clear();
        self.has_inspectors.store(false, Ordering::Relaxed);
        self.inspect_debounce.clear();
        self.open_containers.clear();
        self.pagination.clear();
        soulshale_plugin::info!("{PLUGIN_ID}: cleanly flushed {flushed} remaining audit records.");
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent BlockAudit);
