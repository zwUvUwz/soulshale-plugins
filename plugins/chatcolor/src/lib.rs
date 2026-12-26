//! `chatcolor` — 1:1 native Rust Soulshale plugin replacing `ChatColor2-1.16.1.jar`.
//!
//! - Reads and writes exact `ChatColor2` YAML files: `config.yml`, `custom-colors.yml`,
//!   `groups.yml`, `gui.yml`, `messages.yml`, and `players/<uuid>.yml` (preserving unknown fields).
//! - Interactive Chest GUI built from `gui.yml` via `abi_support::menu::OpenMenuTracker`.
//! - Chat formatting listener honoring player color, modifiers, group overrides, custom colors,
//!   hex codes, `&g[...]` gradients, `&u[...]` repeating patterns, pause toggle, symbol-prefix
//!   bypass, and literal placeholder preservation (`[item]`).
//! - Registers `%chatcolor_color%`, `%chatcolor_full_color%`, `%chatcolor_modifiers%`, and
//!   `%chatcolor_hex%`.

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
use std::path::PathBuf;
use std::sync::Arc;

use abi_support::menu::OpenMenuTracker;
use parking_lot::RwLock;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Load};

use crate::config::LoadedBundle;
use crate::gui::RuntimeState;
use crate::placeholders::PlaceholderState;
use crate::storage::PlayerStore;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "chatcolor";

/// Main concurrent Soulshale plugin struct for `chatcolor`.
#[derive(Debug)]
pub struct ChatColor {
    /// Shared runtime state (config bundle, player YAML store, open GUI sessions, paused set).
    pub state: Arc<RuntimeState>,
}

impl ConcurrentPlugin for ChatColor {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/chatcolor"));
        let config_dir = LoadedBundle::resolve_config_dir(&data_dir);
        let bundle = Arc::new(LoadedBundle::load_from_dir(&config_dir).map_err(|e| {
            Error::msg(format!(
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
        let state = Arc::new(RuntimeState {
            data_dir,
            bundle: RwLock::new(Arc::clone(&bundle)),
            store,
            sessions: OpenMenuTracker::new(),
            placeholder_state: Arc::clone(&placeholder_state),
            paused: RwLock::new(HashSet::new()),
        });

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
            "{PLUGIN_ID} v{} enabled (dir={}, custom={}, groups={}, guis={}, players={}, namespace=%{}_*%)",
            env!("CARGO_PKG_VERSION"),
            b.config_dir.display(),
            b.custom_colors.len(),
            b.groups.len(),
            b.gui.inventories.len(),
            self.state.store.player_count(),
            placeholders::NAMESPACE,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        placeholders::unregister();
        self.state.sessions.clear();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent ChatColor);
