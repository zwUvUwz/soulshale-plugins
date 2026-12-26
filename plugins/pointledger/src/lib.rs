//! `pointledger` — 1:1 native Rust replacement for `PlayerPoints-3.3.5`.
//!
//! Standalone `i64` integer currency with exact 4-table SQLite WAL parity (`playerpoints.db`),
//! versioned `pointledger.v1` C-ABI service, both `playerpoints` & `pointsapi` placeholder
//! namespaces (`ServicePriority::Highest`), and all 17 `playerpoints.*` permissions.
//!
//! Never registers on `contract::ECONOMY` so it never competes with `vaultcore`.

pub mod commands;
pub mod config;
pub mod error;
pub mod locale;
pub mod migrate;
pub mod placeholders;
pub mod service;
pub mod storage;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use abi_support::ffi::uuid_to_bytes;
use parking_lot::RwLock;
use soulshale_plugin::prelude::*;
use uuid::Uuid as StdUuid;

use crate::config::{CommandsConfig, DEFAULT_PLUGIN_CONFIG_TOML, PluginConfig, PointsConfig};
use crate::locale::LocaleRegistry;
use crate::placeholders::PlaceholderState;
use crate::storage::{PointsStorage, StorageOptions};

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "pointledger";

/// Hot-reloadable runtime snapshot (configs + locale).
#[derive(Clone, Debug)]
pub struct RuntimeSnapshot {
    pub playerpoints_dir: PathBuf,
    pub db_path: PathBuf,
    pub config: PointsConfig,
    pub commands: CommandsConfig,
    pub locale: Arc<LocaleRegistry>,
    pub config_source: Option<PathBuf>,
    pub load_warning: Option<String>,
}

impl RuntimeSnapshot {
    /// Loads `config.yml`, `commands/points.yml`, and `locale/<name>.yml` cleanly from disk.
    pub fn load_from_disk(data_dir: &std::path::Path) -> Self {
        let plugin_cfg = PluginConfig::load_from_path(&data_dir.join("config.toml"));
        let pp_dir = plugin_cfg.resolve_playerpoints_dir(data_dir);
        let db_path = plugin_cfg.resolve_db_path(&pp_dir);
        let (config, config_source, load_warning) = PointsConfig::load_with_fallback(&pp_dir, data_dir);
        let commands = CommandsConfig::load_with_fallback(&pp_dir, data_dir);
        let locale = Arc::new(LocaleRegistry::load(&pp_dir, data_dir, &config.locale));
        Self {
            playerpoints_dir: pp_dir,
            db_path,
            config,
            commands,
            locale,
            config_source,
            load_warning,
        }
    }

    pub fn storage_options(&self) -> StorageOptions {
        StorageOptions {
            starting_balance: self.config.starting_balance,
            log_transactions: self.config.log_transactions,
            show_non_player_accounts: self.config.show_non_player_accounts_on_leaderboards,
            leaderboard_disabled: self.config.leaderboard_disable,
            leaderboard_refresh_interval: Duration::from_secs(
                self.config.leaderboard_placeholder_refresh_interval,
            ),
            minimum_pay_amount: self.config.minimum_pay_amount,
        }
    }
}

/// Main concurrent plugin state for `pointledger`.
#[derive(Debug)]
pub struct PointLedger {
    data_dir: PathBuf,
    runtime: RwLock<Arc<RuntimeSnapshot>>,
    storage: Arc<PointsStorage>,
    placeholder_state: Arc<PlaceholderState>,
}

impl PointLedger {
    /// Returns a cheap snapshot of active configs and locale strings.
    pub fn runtime(&self) -> Arc<RuntimeSnapshot> {
        Arc::clone(&*self.runtime.read())
    }

    /// Returns the shared SQLite WAL storage handle.
    pub fn storage(&self) -> &Arc<PointsStorage> {
        &self.storage
    }

    /// Atomically reloads `config.yml`, `commands/points.yml`, and locale files without restarting.
    pub fn reload_runtime(&self) -> Arc<RuntimeSnapshot> {
        let fresh = Arc::new(RuntimeSnapshot::load_from_disk(&self.data_dir));
        self.storage.update_options(fresh.storage_options());
        *self.placeholder_state.locale.write() = Arc::clone(&fresh.locale);
        *self.runtime.write() = Arc::clone(&fresh);
        fresh
    }
}

impl ConcurrentPlugin for PointLedger {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let _ = load.config(DEFAULT_PLUGIN_CONFIG_TOML);
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/pointledger"));
        let snapshot = Arc::new(RuntimeSnapshot::load_from_disk(&data_dir));
        let storage = Arc::new(
            PointsStorage::open(&snapshot.db_path, snapshot.storage_options())
                .map_err(|e| Error::msg(format!("failed to open {}: {e}", snapshot.db_path.display())))?,
        );
        let placeholder_state = Arc::new(PlaceholderState {
            storage: Arc::clone(&storage),
            locale: RwLock::new(Arc::clone(&snapshot.locale)),
        });

        service::set_global_storage(Arc::clone(&storage));
        service::provide()?;
        placeholders::register(Arc::clone(&placeholder_state))?;
        commands::register_permissions(load)?;

        if snapshot.commands.enabled {
            let mut roots: Vec<String> = snapshot
                .commands
                .root_labels()
                .into_iter()
                .filter(|l| !l.eq_ignore_ascii_case("playerpoints"))
                .collect();
            for required in ["pl", "pointledger"] {
                if !roots.iter().any(|r| r.eq_ignore_ascii_case(required)) {
                    roots.push(required.to_owned());
                }
            }
            for label in roots {
                load.command(commands::build_tree(&label, &snapshot.commands))?;
            }
        }

        // Keep `playerpoints_username_cache` synced and ensure starting balance row on join.
        load.on::<event::PlayerJoin>().handle(|plugin, _ctx, ev| {
            let uuid = StdUuid::from_bytes(uuid_to_bytes(ev.player()));
            let _ = plugin.storage().record_player_join(uuid, ev.name());
            Ok(())
        })?;

        Ok(Self {
            data_dir,
            runtime: RwLock::new(snapshot),
            storage,
            placeholder_state,
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        abi_support::perms::register_perm_meta("playerpoints.me", "Xem số điểm hiện có của bản thân", "Check your own point balance", "/points", 1);
        abi_support::perms::register_perm_meta("playerpoints.give", "Cộng điểm cho người chơi", "Give points to a player", "/points", 2);
        abi_support::perms::register_perm_meta("playerpoints.giveall", "Cộng điểm cho tất cả người chơi đang online", "Give points to all online players", "/points", 2);
        abi_support::perms::register_perm_meta("playerpoints.take", "Trừ điểm của người chơi", "Take points from a player", "/points", 2);
        abi_support::perms::register_perm_meta("playerpoints.set", "Đặt chính xác số điểm của người chơi", "Set a players exact point balance", "/points", 2);
        abi_support::perms::register_perm_meta("playerpoints.reset", "Đặt lại số điểm của người chơi về 0", "Reset a players point balance", "/points", 2);
        abi_support::perms::register_perm_meta("playerpoints.look", "Xem số điểm của người chơi khác", "View another players point balance", "/points", 2);
        abi_support::perms::register_perm_meta("playerpoints.pay", "Chuyển điểm cho người chơi khác", "Pay points to another player", "/points", 1);
        abi_support::perms::register_perm_meta("playerpoints.lead", "Xem bảng xếp hạng điểm", "View points leaderboard", "/points", 1);
        abi_support::perms::register_perm_meta("playerpoints.broadcast", "Phát thông báo số điểm của người chơi", "Broadcast a players point balance", "/points", 2);
        abi_support::perms::register_perm_meta("playerpoints.reload", "Tải lại cấu hình PointLedger", "Reload PointLedger configuration", "/points", 2);
        abi_support::perms::register_perm_meta("playerpoints.version", "Xem phiên bản PointLedger", "View PointLedger version", "/points", 1);
        abi_support::perms::register_perm_meta("playerpoints.export", "Xuất dữ liệu điểm ra tệp", "Export point data to file", "/points", 2);
        abi_support::perms::register_perm_meta("playerpoints.import", "Nhập dữ liệu điểm từ tệp", "Import point data from file", "/points", 2);
        abi_support::perms::register_perm_meta("playerpoints.convert", "Chuyển đổi dữ liệu điểm từ plugin/DB khác", "Convert point data from another plugin/DB", "/points", 2);
        abi_support::perms::register_perm_meta("playerpoints.account", "Quản lý tài khoản điểm trực tiếp", "Manage point accounts directly", "/points", 2);
        abi_support::perms::register_perm_meta("playerpoints.help", "Xem trợ giúp lệnh điểm", "View points command help", "/points", 1);
        let rt = self.runtime();
        if let Some(warn) = &rt.load_warning {
            soulshale_plugin::warn!("{PLUGIN_ID}: {warn}");
        }
        let accounts = self.storage.account_count().unwrap_or(0);
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (db={}, locale={}, accounts={}, service={}, namespaces=[playerpoints, pointsapi], perms={})",
            env!("CARGO_PKG_VERSION"),
            rt.db_path.display(),
            rt.locale.locale_name(),
            accounts,
            abi_support::service::SERVICE_POINTLEDGER_V1,
            commands::ALL_PERMISSIONS.len(),
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        placeholders::unregister();
        let _ = service::withdraw();
        service::clear_global_storage();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent PointLedger);
