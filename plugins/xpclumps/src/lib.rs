//! `xpclumps` — 1:1 native Rust Soulshale plugin replacing `Clumps-6.0.jar`.
//!
//! Directly reads sibling `../Clumps/config.yml`, merges nearby XP orbs on a per-world interval,
//! supports instant collection with configurable pickup delay, applies optional XP boost
//! multipliers, guards against orb duplication, and provides `/clumps [reload|status|version]`.

pub mod commands;
pub mod config;
pub mod merge;
pub mod runtime;
pub mod text;


/// Submits permission metadata to `permcore.meta.v1` when available.
pub(crate) fn register_permission_meta() {
    const META: &[(&str, &str, &str, &str, u32)] = &[
        ("clumps.admin", "Quản trị XpClumps", "Administer XpClumps", "/xpc", 2),
        ("clumps.reload", "Tải lại cấu hình XpClumps", "Reload XpClumps configuration", "/xpc reload", 2),
    ];
    for &(node, desc_vi, desc_en, command, default_val) in META {
        abi_support::perms::register_perm_meta(node, desc_vi, desc_en, command, default_val);
    }
}

#[cfg(test)]
mod tests;

use std::sync::Arc;

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Load};

use crate::runtime::{RuntimeState, schedule_merge_tasks};

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "xpclumps";

/// Main plugin entry struct.
#[derive(Debug)]
pub struct XpClumps {
    /// Shared concurrent runtime state.
    pub state: Arc<RuntimeState>,
}

impl ConcurrentPlugin for XpClumps {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let data_dir = soulshale_plugin::data_dir()
            .unwrap_or_else(|_| std::path::PathBuf::from("plugins/xpclumps"));
        let state = Arc::new(RuntimeState::new(data_dir));

        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        runtime::register_events(load)?;

        Ok(Self { state })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        register_permission_meta();
        let bundle = self.state.bundle();
        schedule_merge_tasks(&self.state);
        soulshale_plugin::info!(
            "{PLUGIN_ID} enabled: config={}, radius={}, interval={}s, merging={}, instant={}, boost={}x, overrides={}, warnings={}",
            bundle.config_dir.display(),
            bundle.config.merge_radius,
            bundle.config.merge_interval_seconds,
            bundle.config.enable_merging,
            bundle.config.enable_instant_collect,
            bundle.config.xp_boost_multiplier,
            bundle.config.world_settings.len(),
            bundle.warnings.len()
        );
        for w in &bundle.warnings {
            soulshale_plugin::warn!("{PLUGIN_ID}: {w}");
        }
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        self.state.cancel_tasks();
        self.state.dup_guard.lock().clear();
        self.state.merged_orbs.lock().clear();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent XpClumps);
