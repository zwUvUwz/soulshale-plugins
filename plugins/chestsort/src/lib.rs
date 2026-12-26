//! `chestsort` — 1:1 native Rust Soulshale plugin replacing `ChestSort-14.2.0.jar`.
//!
//! Reads sibling `../ChestSort/` (`config.yml`, `gui.yml`, `categories/*.txt`), implements
//! ChestSort's full stack-merging and category/tiebreaker sorting algorithm, provides an
//! interactive Settings GUI built from `gui.yml` via `OpenMenuTracker`, persists per-player
//! settings in SQLite WAL (`chestsort.db`), and exposes `/sort` (`/chestsort`, `/cs`) and
//! `/invsort` (`/isort`).

pub mod categories;
pub mod commands;
pub mod config;
pub mod runtime;
pub mod sorter;
pub mod storage;
pub mod text;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Load};

use crate::runtime::RuntimeState;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "chestsort";

/// Main plugin entry struct.
#[derive(Debug)]
pub struct ChestSort {
    /// Shared concurrent runtime state.
    pub state: Arc<RuntimeState>,
}

impl ConcurrentPlugin for ChestSort {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let data_dir = soulshale_plugin::data_dir()
            .unwrap_or_else(|_| std::path::PathBuf::from("plugins/chestsort"));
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
            "{PLUGIN_ID} enabled: config={}, categories={}, patterns={}, warnings={}",
            bundle.config_dir.display(),
            bundle.categories.categories.len(),
            bundle.categories.total_patterns(),
            bundle.warnings.len(),
        );
        for w in &bundle.warnings {
            soulshale_plugin::warn!("{PLUGIN_ID}: {w}");
        }
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        self.state.sessions.clear();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent ChestSort);
