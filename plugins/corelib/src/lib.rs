//! `corelib` — 1:1 native Rust replacement for `CMILib`.

pub mod commands;
pub mod config;
pub mod items;
pub mod locale;
pub mod service;
pub mod worlds;

use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::RwLock;
use soulshale_plugin::prelude::*;

use crate::config::DEFAULT_PLUGIN_CONFIG_TOML;
use crate::service::CorelibState;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "corelib";

/// Main plugin state for `corelib` (safe across concurrent owners).
#[derive(Debug)]
pub struct CoreLib {
    data_dir: PathBuf,
    state: RwLock<Arc<CorelibState>>,
}

impl CoreLib {
    /// Returns a cheap `Arc` snapshot of the active config/registry state.
    pub fn state(&self) -> Arc<CorelibState> {
        Arc::clone(&*self.state.read())
    }

    /// Reloads all YAML/TOML configs and registries atomically and updates `corelib.v1`.
    pub fn reload_state(&self) -> Arc<CorelibState> {
        let fresh = Arc::new(CorelibState::load_from_disk(&self.data_dir));
        *self.state.write() = Arc::clone(&fresh);
        service::set_global_state(Arc::clone(&fresh));
        fresh
    }
}

impl ConcurrentPlugin for CoreLib {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        // Ensure default `plugins/corelib/config.toml` exists on disk.
        let _ = load.config(DEFAULT_PLUGIN_CONFIG_TOML);
        let data_dir = soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/corelib"));
        let initial = Arc::new(CorelibState::load_from_disk(&data_dir));
        service::set_global_state(Arc::clone(&initial));

        abi_support::service::provide(&service::CORELIB_SERVICE_V1)?;
        commands::register_permissions(load)?;
        load.command(commands::build_tree("cl"))?;
        load.command(commands::build_tree("corelib"))?;
        if initial.plugin_config.register_cmil_alias {
            load.command(commands::build_tree("cmil"))?;
        }

        Ok(Self {
            data_dir,
            state: RwLock::new(initial),
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        commands::register_perm_meta();
        let st = self.state();
        if let Some(warn) = &st.load_warning {
            soulshale_plugin::warn!("{PLUGIN_ID}: {warn}");
        }
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (lang={}, locale_keys={}, worlds={}, items={}, checkItem_block={}, cmil_alias={}, service={})",
            env!("CARGO_PKG_VERSION"),
            st.locale.language(),
            st.locale.key_count(),
            st.worlds.len(),
            st.items.len(),
            st.cmilib_config.block_check_item(),
            st.plugin_config.register_cmil_alias,
            corelib_api::SERVICE_NAME,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        let _ = abi_support::service::withdraw::<corelib_api::CorelibServiceV1>();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent CoreLib);

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn plugin_id_matches_manifest() {
        assert_eq!(PLUGIN_ID, "corelib");
        assert_eq!(corelib_api::SERVICE_NAME, "corelib.v1");
    }

    #[test]
    fn loads_real_cmilib_directory_when_present() {
        let real_dir = Path::new(r"test_fixtures/plugins/CMILib");
        if !real_dir.is_dir() {
            return;
        }
        let st = CorelibState::load_from_disk(real_dir);
        assert!(st.load_warning.is_none(), "unexpected warning: {:?}", st.load_warning);
        assert!(st.cmilib_config.block_check_item());
        assert!(st.locale.key_count() > 100, "expected real Locale_EN keys");
        assert!(st.worlds.len() >= 5, "expected real worldNames.yml entries");
        assert!(st.items.len() > 500, "expected real items_EN.yml entries");
        assert_eq!(st.items.display_name("ACACIA_BOAT"), "Acacia Boat");
        let overworld = uuid::Uuid::parse_str("2fb9ba79-2160-4afd-93e9-aa9b8c7ed211").expect("uuid");
        assert_eq!(st.worlds.display_name(overworld), "Overworld");
    }
}
