//! `dropeditor` — 1:1 native Rust Soulshale plugin replacing `DropEdit2-1.1.85-SNAPSHOT.jar`.
//!
//! Directly reads sibling `../DropEdit2/` YAML/JSON files (`config.yml`, `en.yml`,
//! `data/drops.json`, `data/meta_data.json`, `data/blockTracker.json.gz`), evaluates custom mob
//! and block drop tables with chance/amount/Looting/Fortune scaling and anti-exploit placed-block
//! tracking, and provides an interactive Chest GUI editor.

pub mod commands;
pub mod config;
pub mod drops;
pub mod runtime;
pub mod text;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Load};

use crate::runtime::RuntimeState;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "dropeditor";

/// Main plugin entry struct.
#[derive(Debug)]
pub struct DropEditor {
    /// Shared concurrent runtime state.
    pub state: Arc<RuntimeState>,
}

impl ConcurrentPlugin for DropEditor {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let data_dir = soulshale_plugin::data_dir()
            .unwrap_or_else(|_| std::path::PathBuf::from("plugins/dropeditor"));
        let state = Arc::new(RuntimeState::new(data_dir));

        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        runtime::register_events(load)?;

        Ok(Self { state })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        commands::register_perm_meta();
        let bundle = self.state.bundle();
        soulshale_plugin::info!(
            "{PLUGIN_ID} enabled: config={}, tables={}, tracked_blocks={}, warnings={}",
            bundle.config_dir.display(),
            self.state.registry.len(),
            self.state.tracker.len(),
            bundle.warnings.len()
        );
        for w in &bundle.warnings {
            soulshale_plugin::warn!("{PLUGIN_ID}: {w}");
        }
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        self.state.save_all();
        self.state.sessions.clear();
        self.state.spawner_mobs.write().clear();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent DropEditor);
