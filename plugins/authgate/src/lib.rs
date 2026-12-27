//! `authgate` — 1:1 native Rust replacement for `SparkLogin 2.0.0`.
//!
//! Features:
//! - Exact 2-table SQLite WAL parity (`spark_accounts`, `spark_ip_index`) reading sibling
//!   `../SparkLogin/database.db` (fallback `data_dir()/database.db`) with zero data loss.
//! - Seamless dual password verification for legacy BCrypt (`$2a$/$2b$/$2y$`) and Argon2id
//!   (`$argon2id$`), hashing new passwords with Argon2id by default (configurable to BCrypt).
//! - Reads `../SparkLogin/config.yml` and `../SparkLogin/lang/*.yml` (fallback `data_dir()`).
//! - Complete pre-auth freeze guard, reminders, timeout kick, session auto-relogin, IP limits.
//! - Exports the `authgate.v1` C-ABI service via `abi_support::service::provide`.

pub mod bedrock;
pub mod commands;
pub mod config;
pub mod crypto;
pub mod dialog;
pub mod error;
pub mod guard;
pub mod locale;
pub mod service;
pub mod session;
pub mod storage;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::{Mutex, RwLock};
use soulshale_plugin::prelude::*;
use soulshale_plugin::scheduler::TaskId;

use crate::config::{DEFAULT_PLUGIN_CONFIG_TOML, PluginConfig, SparkLoginConfig};
use crate::dialog::DialogListenerHandle;
use crate::locale::LocaleRegistry;
use crate::service::AuthServiceState;
use crate::session::SessionManager;
use crate::storage::AuthStorage;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "authgate";

/// Hot-reloadable runtime snapshot (configuration + localization + paths).
#[derive(Clone, Debug)]
pub struct RuntimeSnapshot {
    /// Resolved SparkLogin directory (sibling `../SparkLogin` if present, else `data_dir`).
    pub sparklogin_dir: PathBuf,
    /// Active SQLite database path.
    pub db_path: PathBuf,
    /// Parsed and sanitized SparkLogin/AuthGate configuration.
    pub config: SparkLoginConfig,
    /// Active localization messages.
    pub locale: Arc<LocaleRegistry>,
    /// Source file loaded for `config.yml`, if any.
    pub config_source: Option<PathBuf>,
    /// Optional non-fatal warning from config load.
    pub load_warning: Option<String>,
}

impl RuntimeSnapshot {
    /// Loads `config.toml`, `config.yml`, and `lang/*.yml` cleanly from disk.
    pub fn load_from_disk(data_dir: &Path) -> Self {
        let plugin_cfg = PluginConfig::load_from_path(&data_dir.join("config.toml"));
        let sparklogin_dir = plugin_cfg.resolve_sparklogin_dir(data_dir);
        let (mut config, config_source, load_warning) =
            SparkLoginConfig::load_with_fallback(&sparklogin_dir, data_dir);
        config.apply_overrides(&plugin_cfg);
        let db_path = plugin_cfg.resolve_db_path(&sparklogin_dir, data_dir, &config.database.file);
        let locale = Arc::new(LocaleRegistry::load(&sparklogin_dir, data_dir, &config.language));
        Self {
            sparklogin_dir,
            db_path,
            config,
            locale,
            config_source,
            load_warning,
        }
    }
}

/// Main concurrent plugin state for `authgate`.
#[derive(Debug)]
pub struct AuthGate {
    data_dir: PathBuf,
    runtime: Arc<RwLock<Arc<RuntimeSnapshot>>>,
    storage: Arc<AuthStorage>,
    sessions: Arc<SessionManager>,
    watchdog_task: Mutex<Option<TaskId>>,
    pending_watchdog_task: Mutex<Option<TaskId>>,
    dialog_listener: DialogListenerHandle,
}

impl AuthGate {
    /// Returns a cheap snapshot of active configs and localization.
    pub fn runtime(&self) -> Arc<RuntimeSnapshot> {
        Arc::clone(&*self.runtime.read())
    }

    /// Returns the shared runtime lock handle for background watchdog tasks.
    pub(crate) fn runtime_handle(&self) -> Arc<RwLock<Arc<RuntimeSnapshot>>> {
        Arc::clone(&self.runtime)
    }

    /// Returns the shared SQLite WAL storage handle.
    pub fn storage(&self) -> &Arc<AuthStorage> {
        &self.storage
    }

    /// Returns the concurrent online session tracker.
    pub fn sessions(&self) -> &Arc<SessionManager> {
        &self.sessions
    }

    /// Atomically reloads `config.toml`, `config.yml`, and `lang/*.yml` without restarting.
    pub fn reload_runtime(&self) -> Arc<RuntimeSnapshot> {
        let fresh = Arc::new(RuntimeSnapshot::load_from_disk(&self.data_dir));
        self.storage.update_cache_config(fresh.config.cache.clone());
        *self.runtime.write() = Arc::clone(&fresh);
        fresh
    }
}

impl ConcurrentPlugin for AuthGate {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let _ = load.config(DEFAULT_PLUGIN_CONFIG_TOML);
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/authgate"));
        let snapshot = Arc::new(RuntimeSnapshot::load_from_disk(&data_dir));
        let storage = Arc::new(
            AuthStorage::open(&snapshot.db_path, snapshot.config.cache.clone()).map_err(|e| {
                Error::msg(format!("failed to open {}: {e}", snapshot.db_path.display()))
            })?,
        );
        let sessions = Arc::new(SessionManager::new());

        service::set_global_state(Arc::new(AuthServiceState {
            sessions: Arc::clone(&sessions),
            storage: Arc::clone(&storage),
        }));
        service::provide()?;

        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        guard::register_handlers(load)?;

        Ok(Self {
            data_dir,
            runtime: Arc::new(RwLock::new(snapshot)),
            storage,
            sessions,
            watchdog_task: Mutex::new(None),
            pending_watchdog_task: Mutex::new(None),
            dialog_listener: DialogListenerHandle::default(),
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        commands::register_perm_meta();
        let rt = self.runtime();
        if let Some(ref warn) = rt.load_warning {
            soulshale_plugin::warn!("{PLUGIN_ID}: {warn}");
        }
        match dialog::register_packet_listener(self) {
            Ok(listener_id) => {
                self.dialog_listener.set(listener_id);
            }
            Err(e) => {
                soulshale_plugin::error!(
                    "{PLUGIN_ID}: failed to register configuration custom_click_action listener: {e}"
                );
            }
        }
        match dialog::start_pending_watchdog(Arc::clone(&self.sessions), self.runtime_handle()) {
            Ok(task_id) => {
                *self.pending_watchdog_task.lock() = Some(task_id);
            }
            Err(e) => {
                soulshale_plugin::warn!("{PLUGIN_ID}: failed to start pending dialog watchdog: {e}");
            }
        }
        match guard::start_watchdog(self) {
            Ok(task_id) => {
                *self.watchdog_task.lock() = Some(task_id);
            }
            Err(e) => {
                soulshale_plugin::warn!("{PLUGIN_ID}: failed to start timeout watchdog: {e}");
            }
        }
        let accounts = self.storage.account_count().unwrap_or(0);
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (db={}, lang={}, hash={}, accounts={}, service={}, timeout={}s, mode=pre-join-dialog+legacy-fallback)",
            env!("CARGO_PKG_VERSION"),
            rt.db_path.display(),
            rt.locale.language(),
            rt.config.hash_algorithm().db_label(),
            accounts,
            service::SERVICE_AUTHGATE_V1,
            rt.config.security.login_timeout_seconds,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        self.dialog_listener.unsubscribe();
        dialog::disconnect_all_pending(self);
        if let Some(task_id) = self.pending_watchdog_task.lock().take() {
            let _ = task_id.cancel();
        }
        if let Some(task_id) = self.watchdog_task.lock().take() {
            let _ = task_id.cancel();
        }
        let _ = service::withdraw();
        service::clear_global_state();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent AuthGate);
