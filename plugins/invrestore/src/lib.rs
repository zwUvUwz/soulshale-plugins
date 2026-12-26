//! `invrestore` — 1:1 native Rust replacement for `AxInventoryRestore 3.20.0`.
//!
//! Features:
//! - Direct YAML config compatibility with sibling `../AxInventoryRestore/` (`config.yml`,
//!   `messages.yml`, `discord.yml`).
//! - SQLite WAL snapshot storage (`invrestore.db`) with automatic retention pruning, per-player
//!   save limits, and portable JSON/YAML export/import for H2 migration.
//! - Automatic snapshots on `DEATH`, `JOIN`, `QUIT`, `WORLD_CHANGE`, plus manual `/axir save`.
//! - Three interactive chest GUIs (`OpenMenuTracker`): Categories, Backup List, and Preview/Restore.
//! - Exports `invrestore.v1` C-ABI service via `abi_support::service::provide`.

pub mod commands;
pub mod config;
pub mod error;
pub mod gui;
pub mod listeners;
pub mod model;
pub mod service;
pub mod snapshot;
pub mod storage;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::RwLock;
use soulshale_plugin::prelude::*;

use crate::config::ConfigBundle;
use crate::gui::InvRestoreGui;
use crate::service::InvRestoreServiceState;
use crate::storage::{BackupStorage, now_epoch_secs};

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "invrestore";

/// Main concurrent Soulshale plugin state for `invrestore`.
#[derive(Debug)]
pub struct InvRestore {
    data_dir: PathBuf,
    runtime: Arc<RwLock<Arc<ConfigBundle>>>,
    storage: Arc<BackupStorage>,
    gui: Arc<InvRestoreGui>,
}

impl InvRestore {
    /// Returns a cheap snapshot of active YAML configs and resolved paths.
    pub fn runtime(&self) -> Arc<ConfigBundle> {
        Arc::clone(&*self.runtime.read())
    }

    /// Returns the shared SQLite WAL snapshot storage engine.
    pub fn storage(&self) -> &Arc<BackupStorage> {
        &self.storage
    }

    /// Returns the shared chest GUI session tracker.
    pub fn gui(&self) -> &Arc<InvRestoreGui> {
        &self.gui
    }

    /// Atomically reloads `config.yml`, `messages.yml`, and `discord.yml` from disk.
    pub fn reload_runtime(&self) -> Arc<ConfigBundle> {
        let fresh = Arc::new(ConfigBundle::load_from_disk(&self.data_dir));
        *self.runtime.write() = Arc::clone(&fresh);
        fresh
    }
}

impl ConcurrentPlugin for InvRestore {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/invrestore"));
        let bundle = Arc::new(ConfigBundle::load_from_disk(&data_dir));

        let storage = Arc::new(BackupStorage::open(&bundle.db_path).map_err(|e| {
            Error::msg(format!(
                "failed to open {}: {e}",
                bundle.db_path.display()
            ))
        })?);

        let gui = Arc::new(InvRestoreGui::new());

        service::set_global_state(Arc::new(InvRestoreServiceState {
            storage: Arc::clone(&storage),
        }));
        service::provide()?;

        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        listeners::register_listeners(load)?;

        Ok(Self {
            data_dir,
            runtime: Arc::new(RwLock::new(bundle)),
            storage,
            gui,
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        commands::register_perm_meta();
        let rt = self.runtime();
        for w in &rt.warnings {
            soulshale_plugin::warn!("{PLUGIN_ID}: {w}");
        }
        // Run startup retention pruning matching AxInventoryRestore behavior.
        let pruned = self
            .storage
            .prune_older_than_days(rt.config.cleanup_after_days, now_epoch_secs())
            .unwrap_or(0);
        if pruned > 0 && rt.config.compact_database {
            let _ = self.storage.compact();
        }
        let total = self.storage.total_count().unwrap_or(0);
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (db={}, backups={total}, pruned={pruned}, retention={}d, service={})",
            env!("CARGO_PKG_VERSION"),
            rt.db_path.display(),
            rt.config.cleanup_after_days,
            service::SERVICE_INVRESTORE_V1,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        self.gui.sessions.clear();
        let _ = service::withdraw();
        service::clear_global_state();
        soulshale_plugin::info!("{PLUGIN_ID} disabled cleanly.");
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent InvRestore);
