//! `rpgskills-gui` — native Rust Soulshale plugin inspired by `McmmoGuiV2-patched`.
//!
//! - Direct YAML compatibility with sibling `../McmmoGuiV2/` (`settings.yml`, `data.yml`,
//!   `gui/*.yml`, `gui/abilities/*.yml`, `lang/*.yml`).
//! - Consumes optional `"rpgskills.v1"` C-ABI service exported by `rpgskills`, degrading
//!   gracefully when absent.
//! - Interactive chest GUIs (`abi_support::menu::OpenMenuTracker`): Skill Overview, per-skill
//!   Abilities, paginated Player Ranking leaderboard, Fishing Treasures, and Language Selector.

pub mod commands;
pub mod config;
pub mod error;
pub mod gui;
pub mod service;
pub mod text;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;

use abi_support::menu::OpenMenuTracker;
use parking_lot::RwLock;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Load};

use crate::config::{DataFile, LoadedBundle};
use crate::gui::RuntimeState;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "rpgskills-gui";

/// Main concurrent Soulshale plugin struct for `rpgskills-gui`.
#[derive(Debug)]
pub struct RpgSkillsGui {
    /// Shared runtime state (YAML templates, language preferences, open GUI sessions).
    pub state: Arc<RuntimeState>,
}

impl ConcurrentPlugin for RpgSkillsGui {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let data_dir = soulshale_plugin::data_dir()
            .unwrap_or_else(|_| PathBuf::from("plugins/rpgskills-gui"));
        let config_dir = LoadedBundle::resolve_config_dir(&data_dir);
        let bundle = Arc::new(
            LoadedBundle::load_from_dir(&data_dir, &config_dir).map_err(|e| {
                Error::msg(format!(
                    "failed to load McmmoGuiV2 configs from {}: {e}",
                    config_dir.display()
                ))
            })?,
        );
        let data = DataFile::load(&bundle.data_path).unwrap_or_default();

        let state = Arc::new(RuntimeState {
            data_dir,
            bundle: RwLock::new(Arc::clone(&bundle)),
            data: RwLock::new(data),
            sessions: OpenMenuTracker::new(),
        });

        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        gui::register_events(load)?;

        Ok(Self { state })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        abi_support::perms::register_perm_meta("rpgskills-gui.use", "Mở giao diện GUI kỹ năng RPG", "Open RPG skills GUI menu", "/skills", 1);
        abi_support::perms::register_perm_meta("rpgskills-gui.ranking", "Xem bảng xếp hạng kỹ năng qua GUI", "View skill rankings via GUI", "/skills", 1);
        abi_support::perms::register_perm_meta("rpgskills-gui.admin", "Quyền quản trị RpgSkills-GUI", "Administer RpgSkills-GUI plugin", "/skills", 2);
        abi_support::perms::register_perm_meta("rpgskills-gui.reload", "Tải lại cấu hình RpgSkills-GUI", "Reload RpgSkills-GUI configuration", "/skills", 2);
        let b = self.state.bundle();
        for w in &b.warnings {
            soulshale_plugin::warn!("{PLUGIN_ID}: {w}");
        }
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, abilities={}, langs={}, rpgskills.v1={})",
            env!("CARGO_PKG_VERSION"),
            b.config_dir.display(),
            b.abilities.len(),
            b.langs.len(),
            if service::is_available() {
                "online"
            } else {
                "offline"
            },
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        self.state.sessions.clear();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent RpgSkillsGui);
