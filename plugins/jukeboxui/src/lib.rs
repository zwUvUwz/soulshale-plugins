//! `jukeboxui` — 1:1 native Rust Soulshale replacement for `jukebox-1.20.15.jar`.
//!
//! - Direct YAML compatibility with sibling `../JukeBox/` (`config.yml`, `datas.yml`, `en.yml`)
//!   and recursive scanning of `songs/**/*.nbs`.
//! - Consumes optional C-ABI service `"noteblocklib.v1"` with graceful degradation when absent.
//! - Interactive 9x6 Music Player Chest GUI powered by `abi_support::menu::OpenMenuTracker`.

pub mod commands;
pub mod config;
pub mod gui;
pub mod noteblock;
pub mod runtime;
pub mod service;
pub mod songs;
pub mod text;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Load};

use crate::runtime::RuntimeState;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "jukeboxui";

/// Main concurrent Soulshale plugin struct for `jukeboxui`.
#[derive(Debug)]
pub struct JukeBoxUi {
    /// Shared runtime state (configs, song library, preferences, open GUI sessions).
    pub state: Arc<RuntimeState>,
}

impl ConcurrentPlugin for JukeBoxUi {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/jukeboxui"));
        let state = Arc::new(RuntimeState::new(data_dir));

        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        gui::register_events(load)?;
        service::set_global_state(Arc::clone(&state));
        abi_support::service::provide(&service::JUKEBOXUI_SERVICE_V1)?;

        Ok(Self { state })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        commands::register_perm_meta();
        let b = self.state.bundle();
        for w in &b.warnings {
            soulshale_plugin::warn!("{PLUGIN_ID}: {w}");
        }
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, lang={}, songs={}, msgs={}, prefs={}, noteblocklib={})",
            env!("CARGO_PKG_VERSION"),
            b.config_dir.display(),
            b.config.lang,
            self.state.songs().len(),
            b.messages.len(),
            self.state.prefs.read().len(),
            if noteblock::is_available() {
                "connected"
            } else {
                "absent"
            },
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        service::clear_global_state();
        let _ = abi_support::service::withdraw::<service::JukeBoxUiServiceV1>();
        self.state.sessions.clear();
        let _ = self.state.save_datas();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent JukeBoxUi);
