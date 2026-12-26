//! `chattags` — 1:1 native Rust Soulshale replacement for `AlonsoTagsPro-v2.3-BETA-PRO`.
//!
//! ZERO `ProtocolLib` & ZERO `NBTAPI`:
//! - Directly loads sibling `../AlonsoTags/` (`config.yml`, `tags.yml`, `new_tags.yml`,
//!   `colors.yml`, `books/defaultbook.txt`) and preserves `database-alonsotags.db` SQLite WAL
//!   schema 1:1 without dropping or corrupting existing player records.
//! - Native Soulshale 1.3 chest GUIs (`abi_support::menu::OpenMenuTracker`) with `CUSTOM_HEAD`
//!   base64 textures (`Profile::textures`) and Vanilla 1.21 `minecraft:banner_patterns`.
//! - Registers `%alonsotags_*%` placeholders at `ServicePriority::Highest`.
//! - Exports the versioned `chattags.v1` C-ABI service via `abi_support::service::provide`.

pub mod commands;
pub mod config;
pub mod economy;
pub mod error;
pub mod gui;
pub mod items;
pub mod placeholders;
pub mod service;
pub mod storage;
pub mod text;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;

use abi_support::i18n::I18n;
use abi_support::menu::OpenMenuTracker;
use parking_lot::RwLock;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Load};

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

use crate::config::LoadedBundle;
use crate::gui::RuntimeState;
use crate::placeholders::PlaceholderState;
use crate::service::ServiceBackend;
use crate::storage::TagStorage;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "chattags";

/// Main concurrent Soulshale plugin struct for `chattags`.
#[derive(Debug)]
pub struct ChatTags {
    /// Shared runtime state (config bundle, SQLite WAL storage, open GUI sessions).
    pub state: Arc<RuntimeState>,
}

impl ConcurrentPlugin for ChatTags {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/chattags"));
        let config_dir = LoadedBundle::resolve_config_dir(&data_dir);
        let bundle = Arc::new(
            LoadedBundle::load_from_dir(&config_dir)
                .map_err(|e| Error::msg(format!("failed to load configs from {}: {e}", config_dir.display())))?,
        );
        let storage = Arc::new(
            TagStorage::open(&bundle.db_path, &bundle.config.database.table).map_err(|e| {
                Error::msg(format!(
                    "failed to open SQLite DB {}: {e}",
                    bundle.db_path.display()
                ))
            })?,
        );

        let placeholder_state = Arc::new(PlaceholderState {
            bundle: RwLock::new(Arc::clone(&bundle)),
            storage: Arc::clone(&storage),
        });
        let service_backend = Arc::new(ServiceBackend {
            bundle: RwLock::new(Arc::clone(&bundle)),
            storage: Arc::clone(&storage),
        });

        let i18n = Arc::new(I18n::load(&data_dir, "vi", &[("en", EN_YML), ("vi", VI_YML)]));

        let state = Arc::new(RuntimeState {
            data_dir,
            bundle: RwLock::new(Arc::clone(&bundle)),
            i18n,
            storage,
            sessions: OpenMenuTracker::new(),
            placeholder_state: Arc::clone(&placeholder_state),
        });

        service::set_global_backend(service_backend);
        service::provide()?;
        placeholders::register(placeholder_state)?;
        commands::register_permissions(load, &bundle)?;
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
            "{PLUGIN_ID} v{} enabled (dir={}, db={}, tags={}, new_tags={}, colors={}, players={}, service={}, namespace=%{}_*%)",
            env!("CARGO_PKG_VERSION"),
            b.config_dir.display(),
            b.db_path.display(),
            b.tags.len(),
            b.new_tags.len(),
            b.colors.len(),
            self.state.storage.player_count(),
            service::SERVICE_CHATTAGS_V1,
            placeholders::NAMESPACE,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        placeholders::unregister();
        let _ = service::withdraw();
        service::clear_global_backend();
        self.state.sessions.clear();
        let _ = self.state.storage.flush_all();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent ChatTags);
