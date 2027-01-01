//! Integrated ChatColor2 engine inside `adminsuite` (inspired by standalone `chatcolor`).
//!
//! Reads and writes exact `../ChatColor2/` YAML configs and `players/<uuid>.yml`, exposes
//! `/cc`, `/chatcolor`, `/chatcolors`, Chest GUIs from `gui.yml`, and `%chatcolor_*%` placeholders,
//! and hooks directly into `adminsuite`'s unified `PlayerChat`, `PlayerJoin`, `PlayerLeave`,
//! and inventory handlers (so mute/filter/ignore run BEFORE chat coloring in a single pass).

pub mod color;
pub mod commands;
pub mod config;
pub mod error;
pub mod gui;
pub mod placeholders;
pub mod storage;

#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use abi_support::menu::OpenMenuTracker;
use parking_lot::RwLock;
use soulshale_plugin::Result;

use config::LoadedBundle;
pub use gui::RuntimeState as ChatColorState;
use placeholders::PlaceholderState;
use storage::PlayerStore;

/// Initializes integrated ChatColor2 runtime state (preferring sibling `../ChatColor2/`).
pub fn init_state(data_dir: &Path) -> Result<Arc<ChatColorState>> {
    let config_dir = LoadedBundle::resolve_config_dir(data_dir);
    let bundle = Arc::new(LoadedBundle::load_from_dir(&config_dir).map_err(|e| {
        soulshale_plugin::Error::msg(format!(
            "failed to load ChatColor2 configs from {}: {e}",
            config_dir.display()
        ))
    })?);
    let store = Arc::new(PlayerStore::open(
        bundle.players_dir(),
        bundle.config.settings.default_color.clone(),
        bundle.config.default.code,
    ));
    let placeholder_state = Arc::new(PlaceholderState {
        bundle: RwLock::new(Arc::clone(&bundle)),
        store: Arc::clone(&store),
    });
    Ok(Arc::new(ChatColorState {
        data_dir: data_dir.to_path_buf(),
        bundle: RwLock::new(bundle),
        store,
        sessions: OpenMenuTracker::new(),
        placeholder_state,
        paused: RwLock::new(HashSet::new()),
    }))
}