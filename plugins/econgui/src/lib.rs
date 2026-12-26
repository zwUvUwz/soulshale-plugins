//! `econgui` — 1:1 native Rust Soulshale replacement for `EconomyGUI-v2.1.0.jar`.
//!
//! - Direct compatibility with sibling `../EconomyGUI/` (`config.yml`, `lang/messages_*.yml`,
//!   and `database.db` SQLite WAL table `economy_transactions`).
//! - Interactive Soulshale 1.3 chest GUIs (`OpenMenuTracker`): Main Dashboard, paginated
//!   Top Balances leaderboard, paginated Transaction History, and admin Manage Player Balance
//!   menu with preset buttons and chat prompts.
//! - Exports `econgui.v1` C-ABI service (`log_transaction`, `transaction_count`).

pub mod commands;
pub mod config;
pub mod economy;
pub mod error;
pub mod gui;
pub mod service;
pub mod storage;
pub mod text;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use abi_support::menu::OpenMenuTracker;
use parking_lot::RwLock;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Load};

use crate::config::LoadedBundle;
use crate::gui::RuntimeState;
use crate::service::ServiceBackend;
use crate::storage::TransactionStorage;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "econgui";

/// Main concurrent Soulshale plugin struct for `econgui`.
#[derive(Debug)]
pub struct EconGui {
    /// Shared runtime state (config bundle, SQLite WAL storage, open GUI sessions).
    pub state: Arc<RuntimeState>,
}

impl ConcurrentPlugin for EconGui {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/econgui"));
        let config_dir = LoadedBundle::resolve_config_dir(&data_dir);
        let bundle = Arc::new(LoadedBundle::load_from_dir(&data_dir, &config_dir).map_err(
            |e| {
                Error::msg(format!(
                    "failed to load EconomyGUI configs from {}: {e}",
                    config_dir.display()
                ))
            },
        )?);
        let storage = Arc::new(TransactionStorage::open(&bundle.db_path).map_err(|e| {
            Error::msg(format!(
                "failed to open SQLite DB {}: {e}",
                bundle.db_path.display()
            ))
        })?);

        if bundle.config.features.transaction_retention_days > 0 {
            match storage.prune_older_than_days(bundle.config.features.transaction_retention_days) {
                Ok(n) if n > 0 => {
                    soulshale_plugin::info!("{PLUGIN_ID}: pruned {n} expired transactions");
                }
                _ => {}
            }
        }

        let service_backend = Arc::new(ServiceBackend {
            storage: Arc::clone(&storage),
        });
        let state = Arc::new(RuntimeState {
            data_dir,
            bundle: RwLock::new(Arc::clone(&bundle)),
            storage,
            sessions: OpenMenuTracker::new(),
            pending_prompts: RwLock::new(HashMap::new()),
        });

        service::set_global_backend(service_backend);
        service::provide()?;
        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        gui::register_events(load)?;

        Ok(Self { state })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        commands::register_perm_meta();
        let b = self.state.bundle();
        for w in &b.warnings {
            soulshale_plugin::warn!("{PLUGIN_ID}: {w}");
        }
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, db={}, lang={}, msgs={}, tx={}, service={})",
            env!("CARGO_PKG_VERSION"),
            b.config_dir.display(),
            b.db_path.display(),
            b.config.language,
            b.messages.len(),
            self.state.storage.transaction_count(),
            service::SERVICE_ECONGUI_V1,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        let _ = service::withdraw();
        service::clear_global_backend();
        self.state.sessions.clear();
        self.state.pending_prompts.write().clear();
        let _ = self.state.storage.flush();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent EconGui);
