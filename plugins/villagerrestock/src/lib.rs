//! `villagerrestock` — 1:1 native Rust Soulshale plugin replacing `instantrestock_2.6.jar`.
//!
//! Directly reads sibling `../InstantRestock/config.json` (matching every key 1:1) and
//! resets villager/wandering-trader recipe uses, optional `maxTrades` overrides, and
//! optional demand/price-penalty clearing on interaction and trade events.

pub mod commands;
pub mod config;
pub mod restock;
pub mod runtime;


/// Submits permission metadata to `permcore.meta.v1` when available.
pub(crate) fn register_permission_meta() {
    const META: &[(&str, &str, &str, &str, u32)] = &[
        ("instantrestock.admin", "Quản trị VillagerRestock", "Administer VillagerRestock", "/vr", 2),
        ("instantrestock.reload", "Tải lại cấu hình VillagerRestock", "Reload VillagerRestock configuration", "/vr reload", 2),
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

use crate::runtime::RuntimeState;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "villagerrestock";

/// Main plugin entry struct.
#[derive(Debug)]
pub struct VillagerRestock {
    /// Shared concurrent runtime state.
    pub state: Arc<RuntimeState>,
}

impl ConcurrentPlugin for VillagerRestock {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let data_dir = soulshale_plugin::data_dir()
            .unwrap_or_else(|_| std::path::PathBuf::from("plugins/villagerrestock"));
        let state = Arc::new(RuntimeState::new(data_dir));

        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        runtime::register_events(load)?;

        Ok(Self { state })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        register_permission_meta();
        let cfg = self.state.config();
        let path = self.state.config_path();
        soulshale_plugin::info!(
            "{PLUGIN_ID} enabled: config={}, maxTrades={}, disablePricePenalty={}, uninstallMode={}, allowTravellingMerchants={}, blacklist={}, warnings={}",
            path.display(),
            cfg.max_trades,
            cfg.disable_price_penalty,
            cfg.uninstall_mode,
            cfg.allow_travelling_merchants,
            cfg.villager_blacklist.len(),
            self.state.warnings().len(),
        );
        for warning in self.state.warnings() {
            soulshale_plugin::warn!("{PLUGIN_ID}: {warning}");
        }
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        self.state.clear_cooldowns();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent VillagerRestock);
