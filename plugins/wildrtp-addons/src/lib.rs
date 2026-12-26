//! `wildrtp-addons` — 1:1 native Rust replacement for `BetterRTPAddons 1.8.10` (zero ProtocolLib).
//!
//! Features:
//! - Direct compatibility with sibling `../BetterRTPAddons/` (`config.yml`, `lang/*.yml`,
//!   `data/addon_logger.db`, `data/addon_portals.db`), falling back to `data_dir()`.
//! - Exact SQLite `BRTP_Data` table parity for both Logger and Portals databases.
//! - Consumes optional C-ABI service `"wildrtp.v1"` (`WildRtpServiceV1`), degrading gracefully
//!   when `wildrtp` is absent.
//! - Full addon suite: Logger, Portals (AABB + selection), Flashback (countdown + warnings),
//!   ExtraCommands, ExtraEffects, MagicStick (PDC-tagged, zero ProtocolLib), FirstJoin, Parties.
//! - Commands `/rtpa` (`/betterrtpaddons`, `/rtpaddons`) with full permissions.

pub mod addons;
pub mod commands;
pub mod config;
pub mod error;
pub mod flashback;
pub mod locale;
pub mod portals;
pub mod storage;
pub mod wildrtp_client;


/// Submits permission metadata to `permcore.meta.v1` when available.
pub(crate) fn register_permission_meta() {
    const META: &[(&str, &str, &str, &str, u32)] = &[
        ("betterrtp.addons.*", "Toàn quyền các tiện ích mở rộng WildRTP", "All WildRTP addon permissions", "/wrtpa", 2),
        ("betterrtp.addons.admin", "Quản trị tiện ích mở rộng WildRTP", "Administer WildRTP addons", "/wrtpa", 2),
        ("betterrtp.addons.portals", "Quản lý cổng dịch chuyển RTP", "Manage RTP portals", "/wrtpa", 2),
        ("betterrtp.addon.portals", "Quản lý cổng RTP (tương thích cũ)", "Manage RTP portals (legacy alias)", "/wrtpa", 2),
        ("betterrtp.addons.flashback", "Sử dụng tiện ích flashback (quay về chỗ cũ)", "Use flashback addon", "/wrtpa flashback", 1),
        ("betterrtp.addons.magicstick", "Sử dụng gậy phép RTP (magicstick)", "Use magicstick addon", "/wrtpa magicstick", 1),
    ];
    for &(node, desc_vi, desc_en, command, default_val) in META {
        abi_support::perms::register_perm_meta(node, desc_vi, desc_en, command, default_val);
    }
}

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::{Mutex, RwLock};
use soulshale_plugin::prelude::*;
use soulshale_plugin::scheduler::TaskId;

use crate::addons::{AddonEngine, RuntimeSnapshot};
use crate::config::DEFAULT_PLUGIN_CONFIG_TOML;
use crate::storage::{LoggerStorage, PortalsStorage};

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "wildrtp-addons";

/// Main concurrent Soulshale plugin struct for `wildrtp-addons`.
#[derive(Debug)]
pub struct WildRtpAddons {
    data_dir: PathBuf,
    runtime: Arc<RwLock<Arc<RuntimeSnapshot>>>,
    engine: Arc<AddonEngine>,
    watchdog_task: Mutex<Option<TaskId>>,
}

impl WildRtpAddons {
    /// Returns a cheap snapshot of active config and localization.
    pub fn runtime(&self) -> Arc<RuntimeSnapshot> {
        Arc::clone(&*self.runtime.read())
    }

    /// Returns the shared addon engine.
    pub fn engine(&self) -> &Arc<AddonEngine> {
        &self.engine
    }

    /// Atomically reloads `config.toml`, `config.yml`, and `lang/*.yml` from disk.
    pub fn reload_runtime(&self) -> Arc<RuntimeSnapshot> {
        let fresh = Arc::new(RuntimeSnapshot::load_from_disk(&self.data_dir));
        *self.runtime.write() = Arc::clone(&fresh);
        fresh
    }
}

impl ConcurrentPlugin for WildRtpAddons {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let _ = load.config(DEFAULT_PLUGIN_CONFIG_TOML);
        let data_dir = soulshale_plugin::data_dir()
            .unwrap_or_else(|_| PathBuf::from("plugins/wildrtp-addons"));
        let snapshot = Arc::new(RuntimeSnapshot::load_from_disk(&data_dir));

        let logger_db = Arc::new(
            LoggerStorage::open(&snapshot.logger_db_path).map_err(|e| {
                Error::msg(format!(
                    "failed to open {}: {e}",
                    snapshot.logger_db_path.display()
                ))
            })?,
        );
        let portals_db = Arc::new(
            PortalsStorage::open(&snapshot.portals_db_path).map_err(|e| {
                Error::msg(format!(
                    "failed to open {}: {e}",
                    snapshot.portals_db_path.display()
                ))
            })?,
        );

        let runtime = Arc::new(RwLock::new(snapshot));
        let engine = Arc::new(
            AddonEngine::new(Arc::clone(&runtime), logger_db, portals_db)
                .map_err(|e| Error::msg(format!("failed to initialize addon engine: {e}")))?,
        );

        wildrtp_client::set_listener_engine(Arc::clone(&engine));
        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        addons::register_handlers(load)?;

        Ok(Self {
            data_dir,
            runtime,
            engine,
            watchdog_task: Mutex::new(None),
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        register_permission_meta();
        let rt = self.runtime();
        if let Some(ref warn) = rt.load_warning {
            soulshale_plugin::warn!("{PLUGIN_ID}: {warn}");
        }

        let wildrtp_bound = self.engine.try_bind_wildrtp();
        if !wildrtp_bound {
            soulshale_plugin::info!(
                "{PLUGIN_ID}: optional service '{}' not yet available; running in degraded mode until loaded",
                wildrtp_client::SERVICE_WILDRTP_V1
            );
        }

        match addons::start_watchdog(self) {
            Ok(task_id) => {
                *self.watchdog_task.lock() = Some(task_id);
            }
            Err(e) => {
                soulshale_plugin::warn!("{PLUGIN_ID}: failed to start addon watchdog: {e}");
            }
        }

        let portals_count = self.engine.portals().len();
        let logs_count = self.engine.logger_db().count().unwrap_or(0);
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, lang={}, portals={}, logs={}, wildrtp.v1={})",
            env!("CARGO_PKG_VERSION"),
            rt.addons_dir.display(),
            rt.locale.language_file(),
            portals_count,
            logs_count,
            if wildrtp_bound { "linked" } else { "absent" }
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        if let Some(task_id) = self.watchdog_task.lock().take() {
            let _ = task_id.cancel();
        }
        self.engine.reset_listener_flag();
        wildrtp_client::clear_listener_engine();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent WildRtpAddons);
