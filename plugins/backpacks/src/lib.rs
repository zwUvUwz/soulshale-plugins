//! `backpacks` — 1:1 native Rust Soulshale replacement for `BackpackPlus-3.2.0-all.jar`.
//!
//! - Direct sibling config/localization compatibility with `../BackpackPlus/` (`config.yml`,
//!   `localization/*.yml`, `backpack.db`, `pack/resourcepack.zip` SHA-1 metadata).
//! - Exact SQLite WAL schema preserving existing `players`, `backpacks`, and `deaths_items` rows.
//! - Anti-dupe `is_open` database lock with startup/disable/quit recovery.
//! - Multi-tier chest GUIs with pagination, blacklist/FILTERED enforcement, and death snapshots.
//! - Exports the `backpacks.v1` C-ABI service via `abi_support::service::provide`.

pub mod commands;
pub mod config;
pub mod engine;
pub mod error;
pub mod items;
pub mod service;
pub mod storage;
pub mod text;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use abi_support::i18n::I18n;
use abi_support::menu::OpenMenuTracker;
use parking_lot::{Mutex, RwLock};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Load};

use crate::config::LoadedBundle;
use crate::engine::RuntimeState;
use crate::service::ServiceBackend;
use crate::storage::BackpackStorage;

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "backpacks";

/// Main concurrent Soulshale plugin struct for `backpacks`.
#[derive(Debug)]
pub struct Backpacks {
    /// Shared runtime state (config bundle, SQLite WAL storage, open sessions).
    pub state: Arc<RuntimeState>,
}

impl ConcurrentPlugin for Backpacks {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/backpacks"));
        let config_dir = LoadedBundle::resolve_config_dir(&data_dir);
        let bundle = Arc::new(LoadedBundle::load_from_dir(&config_dir).map_err(|e| {
            Error::msg(format!(
                "failed to load configs from {}: {e}",
                config_dir.display()
            ))
        })?);
        let storage = Arc::new(BackpackStorage::open(&bundle.db_path).map_err(|e| {
            Error::msg(format!(
                "failed to open SQLite DB {}: {e}",
                bundle.db_path.display()
            ))
        })?);

        // Crash recovery: clear any stale is_open locks from a previous unclean shutdown.
        let recovered = storage.clear_all_locks().unwrap_or(0);
        if recovered > 0 {
            soulshale_plugin::warn!(
                "{PLUGIN_ID}: cleared {recovered} stale is_open backpack lock(s) on startup"
            );
        }

        let lang_lower = bundle.language.to_ascii_lowercase();
        let locale = match lang_lower.as_str() {
            "eng" | "en" => "en",
            "vie" | "vi" => "vi",
            other => other,
        };
        let i18n = Arc::new(I18n::load(
            &data_dir,
            locale,
            &[("en", EN_YML), ("vi", VI_YML)],
        ));
        let service_backend = Arc::new(ServiceBackend {
            storage: Arc::clone(&storage),
        });
        let state = Arc::new(RuntimeState {
            data_dir,
            i18n,
            bundle: RwLock::new(Arc::clone(&bundle)),
            storage,
            menus: OpenMenuTracker::new(),
            active_sessions: Mutex::new(HashMap::new()),
            cooldowns: Mutex::new(HashMap::new()),
        });

        service::set_global_backend(service_backend);
        service::provide()?;
        commands::register_permissions(load, &bundle)?;
        commands::register_commands(load)?;
        engine::register_events(load)?;

        Ok(Self { state })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        commands::register_perm_meta();
        let b = self.state.bundle();
        for w in &b.warnings {
            soulshale_plugin::warn!("{PLUGIN_ID}: {w}");
        }
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, db={}, tiers={}, backpacks={}, players={}, pack_sha1={}, service={})",
            env!("CARGO_PKG_VERSION"),
            b.config_dir.display(),
            b.db_path.display(),
            b.tiers.len(),
            self.state.storage.backpack_count(),
            self.state.storage.player_count(),
            b.local_resource_pack_sha1.as_deref().unwrap_or("none"),
            service::SERVICE_BACKPACKS_V1,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        engine::flush_all_sessions(&self.state);
        let _ = service::withdraw();
        service::clear_global_backend();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent Backpacks);
