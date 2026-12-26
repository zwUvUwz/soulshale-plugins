//! `shopgui` — 1:1 native Rust Soulshale replacement for `EconomyShopGUI-Premium-6.2.2`.
//!
//! - Direct compatibility with sibling `../EconomyShopGUI-Premium/` (`config.yml`,
//!   `LanguageFiles/lang-*.yml`, all `sections/*.yml`, all `shops/*.yml`).
//! - Preserves all 11 exact SQLite WAL tables in `database.db`.
//! - Interactive Chest GUIs (`abi_support::menu::OpenMenuTracker`) for Main Menu, paginated
//!   Section Shop, Buy/Sell Quantity Screen, and `/sellgui`.
//! - Registers `%esgui_*%` placeholders and exports `shopgui.v1` C-ABI service.

pub mod commands;
pub mod config;
pub mod economy;
pub mod error;
pub mod gui;
pub mod placeholders;
pub mod service;
pub mod storage;
pub mod text;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;

use abi_support::menu::OpenMenuTracker;
use parking_lot::RwLock;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Load};

use crate::config::ShopBundle;
use crate::gui::RuntimeState;
use crate::storage::ShopStorage;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "shopgui";

/// Main concurrent Soulshale plugin struct for `shopgui`.
#[derive(Debug)]
pub struct ShopGui {
    /// Shared runtime state (config bundle, SQLite WAL storage, open GUI sessions).
    pub state: Arc<RuntimeState>,
}

impl ConcurrentPlugin for ShopGui {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/shopgui"));
        let config_dir = ShopBundle::resolve_config_dir(&data_dir);
        let bundle = Arc::new(
            ShopBundle::load_from_dir(&config_dir).map_err(|e| {
                Error::msg(format!(
                    "failed to load ESGUI configs from {}: {e}",
                    config_dir.display()
                ))
            })?,
        );
        let storage = Arc::new(ShopStorage::open(&bundle.db_path).map_err(|e| {
            Error::msg(format!(
                "failed to open SQLite DB {}: {e}",
                bundle.db_path.display()
            ))
        })?);

        let bundle_cell = Arc::new(RwLock::new(Arc::clone(&bundle)));
        let state = Arc::new(RuntimeState {
            data_dir,
            bundle: Arc::clone(&bundle_cell),
            storage,
            sessions: OpenMenuTracker::new(),
        });

        service::set_global_bundle(Arc::clone(&bundle));
        service::provide()?;
        placeholders::register(bundle_cell)?;
        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        gui::register_events(load)?;

        Ok(Self { state })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        abi_support::perms::register_perm_meta("economyshopgui.shop", "Mở giao diện cửa hàng chính", "Open the main shop GUI", "/shop", 1);
        abi_support::perms::register_perm_meta("economyshopgui.shop.*", "Truy cập mọi danh mục trong cửa hàng", "Access all shop categories", "/shop", 1);
        abi_support::perms::register_perm_meta("economyshopgui.sellall", "Bán toàn bộ vật phẩm trong túi đồ", "Sell all items in inventory", "/sellall", 1);
        abi_support::perms::register_perm_meta("economyshopgui.sellallhand", "Bán tất cả vật phẩm cùng loại trên tay", "Sell all matching items in hand", "/sellall", 1);
        abi_support::perms::register_perm_meta("economyshopgui.sellgui", "Mở giao diện bán đồ nhanh (Sell GUI)", "Open quick sell GUI", "/sellgui", 1);
        abi_support::perms::register_perm_meta("economyshopgui.reload", "Tải lại cấu hình cửa hàng ShopGUI", "Reload ShopGUI configuration", "/shop", 2);
        abi_support::perms::register_perm_meta("economyshopgui.admin", "Quyền quản trị ShopGUI", "Administer ShopGUI plugin", "/shop", 2);
        let b = self.state.bundle();
        for w in &b.warnings {
            soulshale_plugin::warn!("{PLUGIN_ID}: {w}");
        }
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, db={}, sections={}, items={}, service={}, namespace=%{}_*%)",
            env!("CARGO_PKG_VERSION"),
            b.config_dir.display(),
            b.db_path.display(),
            b.sections.len(),
            b.total_items,
            service::SERVICE_SHOPGUI_V1,
            placeholders::NAMESPACE,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        placeholders::unregister();
        let _ = service::withdraw();
        service::clear_global_bundle();
        self.state.sessions.clear();
        soulshale_plugin::info!("{PLUGIN_ID} disabled");
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent ShopGui);
