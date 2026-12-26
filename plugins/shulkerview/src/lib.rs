//! `shulkerview` — 1:1 native Rust Soulshale plugin replacing `AxShulkers-1.25.0.jar`.
//!
//! Directly reads sibling `../AxShulkers/` YAML files (`config.yml`, `messages.yml`), recognizes
//! all 17 shulker box variants, opens a 27-slot chest GUI with strict anti-dupe guards (unique
//! lock UUID per shulker, slot/swap/drag/drop protection, anti-nesting), and syncs contents back
//! to the item's Vanilla 1.21 `minecraft:container` component plus optional SQLite WAL audit cache.

pub mod commands;
pub mod config;
pub mod runtime;
pub mod shulker;
pub mod storage;
pub mod text;


/// Submits permission metadata to `permcore.meta.v1` when available.
pub(crate) fn register_permission_meta() {
    const META: &[(&str, &str, &str, &str, u32)] = &[
        ("axshulkers.use", "Mở và xem nội dung hộp shulker từ túi đồ", "Open and view shulker boxes from inventory", "/sv", 1),
        ("axshulkers.modify", "Chỉnh sửa vật phẩm bên trong hộp shulker", "Modify items inside shulker boxes", "/sv", 1),
        ("axshulkers.bypass.worlds", "Bỏ qua giới hạn thế giới khi mở hộp shulker", "Bypass world restrictions for shulker boxes", "/sv", 2),
        ("axshulkers.admin", "Quản trị toàn bộ ShulkerView", "Administer ShulkerView", "/sv", 2),
        ("axshulkers.reload", "Tải lại cấu hình ShulkerView", "Reload ShulkerView configuration", "/sv reload", 2),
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
pub const PLUGIN_ID: &str = "shulkerview";

/// Main plugin entry struct.
#[derive(Debug)]
pub struct ShulkerView {
    /// Shared concurrent runtime state.
    pub state: Arc<RuntimeState>,
}

impl ConcurrentPlugin for ShulkerView {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let data_dir = soulshale_plugin::data_dir()
            .unwrap_or_else(|_| std::path::PathBuf::from("plugins/shulkerview"));
        let state = Arc::new(RuntimeState::new(data_dir));

        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        runtime::register_events(load)?;

        Ok(Self { state })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        register_permission_meta();
        let bundle = self.state.bundle();
        soulshale_plugin::info!(
            "{PLUGIN_ID} enabled: config={}, warnings={}, obfuscation={}, cooldown_ms={}",
            bundle.config_dir.display(),
            bundle.warnings.len(),
            bundle.config.enable_obfuscation,
            bundle.config.open_cooldown_milliseconds
        );
        for w in &bundle.warnings {
            soulshale_plugin::warn!("{PLUGIN_ID}: {w}");
        }
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        self.state.sessions.clear();
        self.state.guard.clear();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent ShulkerView);
