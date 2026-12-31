//! `wildrtp` — 1:1 native Rust Soulshale replacement for `BetterRTP-3.6.13.jar` (ZERO ProtocolLib).
//!
//! Features:
//! - Direct BetterRTP YAML config compatibility (`config.yml`, `economy.yml`, `effects.yml`,
//!   `locations.yml`, `placeholders.yml`, `signs.yml`, `lang/*.yml`) reading sibling `../BetterRTP/`
//!   with automatic fallback to `data_dir()`.
//! - Exact BetterRTP SQLite WAL database parity (`data/database.db`): `Players`, `ChunkData`,
//!   `Queue`, and dynamic per-world cooldown tables (`<world>`).
//! - Shape-aware (`square`/`circle`) safe-location sampler with Overworld surface & Nether ceiling
//!   roof scans, blacklist matching, biome filtering, WorldBorder clamping, and protection checks.
//! - Pre-warmed safe-location queue, warmup delay with cancel-on-move/damage, cooldown & lock-after
//!   enforcement, optional Vault economy integration, sounds, titles, particles, potions, and
//!   post-RTP invincibility.
//! - Shared `#[repr(C)]` C-ABI service `wildrtp.v1` for `wildrtp-addons` and native plugins.

pub mod addons;
pub mod commands;
pub mod config;
pub mod engine;
pub mod error;
pub mod gui;
pub mod locale;
pub mod placeholders;
pub mod sampler;
pub mod service;
pub mod storage;


/// Submits permission metadata to `permcore.meta.v1` when available.
pub(crate) fn register_permission_meta() {
    const META: &[(&str, &str, &str, &str, u32)] = &[
        ("wildrtp.help", "Xem trợ giúp lệnh dịch chuyển ngẫu nhiên", "View random teleport help", "/wrtp help", 1),
        ("wildrtp.use", "Sử dụng lệnh dịch chuyển ngẫu nhiên (RTP)", "Use random teleport (RTP)", "/wrtp", 1),
        ("wildrtp.world.*", "Cho phép RTP tới mọi thế giới", "Allow RTP in all worlds", "/wrtp world", 1),
        ("wildrtp.bypass.cooldown", "Bỏ qua thời gian chờ RTP", "Bypass RTP cooldown", "/wrtp", 2),
        ("wildrtp.bypass.delay", "Bỏ qua độ trễ đếm ngược RTP", "Bypass RTP warmup delay", "/wrtp", 2),
        ("wildrtp.bypass.economy", "Bỏ qua phí kinh tế RTP", "Bypass RTP economy cost", "/wrtp", 2),
        ("wildrtp.eco.bypass", "Bỏ qua phí RTP (tương thích cũ)", "Bypass RTP economy cost (legacy alias)", "/wrtp", 2),
        ("wildrtp.bypass.hunger", "Bỏ qua tiêu hao đói khi RTP", "Bypass RTP hunger cost", "/wrtp", 2),
        ("wildrtp.bypass.location", "Bỏ qua giới hạn vị trí RTP", "Bypass RTP location restrictions", "/wrtp", 2),
        ("wildrtp.reload", "Tải lại cấu hình WildRTP", "Reload WildRTP configuration", "/wrtp reload", 2),
        ("wildrtp.player", "RTP người chơi khác", "RTP another player", "/wrtp player", 2),
        ("wildrtp.info", "Xem thông tin RTP các thế giới", "View RTP world info", "/wrtp info", 2),
        ("wildrtp.admin", "Quản trị toàn bộ WildRTP", "Administer WildRTP", "/wrtp", 2),
        ("wildrtp.edit", "Chỉnh sửa cấu hình thế giới RTP", "Edit RTP world settings", "/wrtp edit", 2),
        ("wildrtp.test", "Chạy kiểm thử RTP", "Run RTP test", "/wrtp test", 2),
        ("wildrtp.settings", "Mở cài đặt WildRTP", "Open WildRTP settings", "/wrtp settings", 2),
        ("wildrtp.biome", "RTP tới quần xã sinh vật cụ thể", "RTP to a specific biome", "/wrtp biome", 1),
        ("wildrtp.world", "RTP trong thế giới chỉ định", "RTP in a specified world", "/wrtp world", 1),
        ("wildrtp.location", "RTP tới vùng vị trí đã đặt", "RTP to a configured location", "/wrtp location", 1),
        ("wildrtp.version", "Xem phiên bản WildRTP", "View WildRTP version", "/wrtp version", 1),
        ("wildrtp.addons.*", "Toàn quyền các tiện ích mở rộng WildRTP", "All WildRTP addon permissions", "/wrtpa", 2),
        ("wildrtp.addons.admin", "Quản trị tiện ích mở rộng WildRTP", "Administer WildRTP addons", "/wrtpa", 2),
        ("wildrtp.addons.portals", "Quản lý cổng dịch chuyển RTP", "Manage RTP portals", "/wrtpa", 2),
        ("wildrtp.addon.portals", "Quản lý cổng RTP (tương thích cũ)", "Manage RTP portals (legacy alias)", "/wrtpa", 2),
        ("wildrtp.addons.flashback", "Sử dụng tiện ích flashback (quay về chỗ cũ)", "Use flashback addon", "/wrtp back", 1),
        ("wildrtp.addons.magicstick", "Sử dụng gậy phép RTP (magicstick)", "Use magicstick addon", "/wrtpa magicstick", 1),
    ];
    for &(node, desc_vi, desc_en, command, default_val) in META {
        abi_support::perms::register_perm_meta(node, desc_vi, desc_en, command, default_val);
    }
}

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::{Mutex, RwLock};
use soulshale_plugin::prelude::*;
use soulshale_plugin::scheduler::TaskId;

use crate::addons::{AddonEngine, AddonsRuntimeSnapshot};
use crate::config::{BetterRtpBundle, DEFAULT_PLUGIN_CONFIG_TOML, PluginConfig};
use crate::engine::{ActiveRtpManager, RtpRequest, start_rtp_detached};
use crate::gui::RtpGuiManager;
use crate::locale::LocaleRegistry;
use crate::service::RtpServiceState;
use crate::storage::RtpStorage;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "wildrtp";

/// Hot-reloadable runtime snapshot (configuration bundle + localization + resolved paths).
#[derive(Clone, Debug)]
pub struct RuntimeSnapshot {
    /// Active BetterRTP directory (sibling `../BetterRTP` if present, else `data_dir`).
    pub betterrtp_dir: PathBuf,
    /// Active SQLite database path (`<betterrtp_dir>/data/database.db`).
    pub db_path: PathBuf,
    /// Loaded BetterRTP YAML configuration bundle.
    pub bundle: BetterRtpBundle,
    /// Active localization messages.
    pub locale: Arc<LocaleRegistry>,
    /// Optional non-fatal warning from loading YAML files.
    pub load_warning: Option<String>,
}

impl RuntimeSnapshot {
    /// Loads `config.toml`, all BetterRTP YAML configs, and `lang/*.yml` from disk.
    pub fn load_from_disk(data_dir: &Path) -> Self {
        let plugin_cfg = PluginConfig::load_from_path(&data_dir.join("config.toml"));
        let betterrtp_dir = plugin_cfg.resolve_betterrtp_dir(data_dir);
        let db_path = plugin_cfg.resolve_db_path(&betterrtp_dir);
        let (bundle, load_warning) = BetterRtpBundle::load_with_fallback(&betterrtp_dir, data_dir);
        let locale = Arc::new(LocaleRegistry::load(
            &betterrtp_dir,
            data_dir,
            &bundle.main.language_file,
        ));
        Self {
            betterrtp_dir,
            db_path,
            bundle,
            locale,
            load_warning,
        }
    }
}

/// Main concurrent Soulshale plugin struct for `wildrtp` (with integrated addons).
#[derive(Debug)]
pub struct WildRtp {
    data_dir: PathBuf,
    runtime: Arc<RwLock<Arc<RuntimeSnapshot>>>,
    storage: Arc<RtpStorage>,
    active: Arc<ActiveRtpManager>,
    service_state: Arc<RtpServiceState>,
    addons: Arc<AddonEngine>,
    gui: Arc<RtpGuiManager>,
    queue_task: Mutex<Option<TaskId>>,
    addon_task: Mutex<Option<TaskId>>,
}

impl WildRtp {
    /// Returns a cheap snapshot of active configs and localization.
    pub fn runtime(&self) -> Arc<RuntimeSnapshot> {
        Arc::clone(&*self.runtime.read())
    }

    /// Returns the shared runtime lock handle.
    pub(crate) fn runtime_handle(&self) -> Arc<RwLock<Arc<RuntimeSnapshot>>> {
        Arc::clone(&self.runtime)
    }

    /// Returns the shared SQLite WAL storage handle.
    pub fn storage(&self) -> &Arc<RtpStorage> {
        &self.storage
    }

    /// Returns the concurrent active warmup/search/invincibility manager.
    pub fn active(&self) -> &Arc<ActiveRtpManager> {
        &self.active
    }

    /// Returns the shared C-ABI service state handle.
    pub fn service_state(&self) -> &Arc<RtpServiceState> {
        &self.service_state
    }

    /// Returns the integrated addon engine (Portals, Flashback, Logger, MagicStick, Party).
    pub fn addons(&self) -> &Arc<AddonEngine> {
        &self.addons
    }

    /// Returns the `/rtp gui` manager.
    pub fn gui(&self) -> &Arc<RtpGuiManager> {
        &self.gui
    }

    /// Atomically reloads all YAML configs and localization (including addons) from disk.
    pub fn reload_runtime(&self) -> Arc<RuntimeSnapshot> {
        let fresh = Arc::new(RuntimeSnapshot::load_from_disk(&self.data_dir));
        *self.runtime.write() = Arc::clone(&fresh);
        let _ = self.addons.reload(&self.data_dir);
        fresh
    }

    /// Atomically reloads only addon YAML configs and portals from disk.
    pub fn reload_addons(&self) -> Arc<AddonsRuntimeSnapshot> {
        self.addons.reload(&self.data_dir)
    }

    /// Atomically swaps the in-memory bundle after `/rtp edit`.
    pub fn replace_bundle(&self, bundle: BetterRtpBundle) {
        let mut guard = self.runtime.write();
        let mut updated = (**guard).clone();
        updated.bundle = bundle;
        *guard = Arc::new(updated);
    }
}

impl ConcurrentPlugin for WildRtp {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let _ = load.config(DEFAULT_PLUGIN_CONFIG_TOML);
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/wildrtp"));
        let snapshot = Arc::new(RuntimeSnapshot::load_from_disk(&data_dir));
        let storage = Arc::new(RtpStorage::open(&snapshot.db_path).map_err(|e| {
            Error::msg(format!("failed to open {}: {e}", snapshot.db_path.display()))
        })?);
        let active = Arc::new(ActiveRtpManager::new());
        let runtime = Arc::new(RwLock::new(snapshot));

        let service_state = Arc::new(RtpServiceState::new(
            Arc::clone(&runtime),
            Arc::clone(&storage),
            None,
        ));

        let (_addons_rt, addons) = AddonEngine::open_from_disk(&data_dir)?;
        let gui = Arc::new(RtpGuiManager::new());

        // Wire the C-ABI `trigger_rtp` callback into the live RTP engine.
        {
            let rt_h = Arc::clone(&runtime);
            let st_h = Arc::clone(&storage);
            let act_h = Arc::clone(&active);
            let svc_h = Arc::clone(&service_state);
            let add_h = Arc::clone(&addons);
            *service_state.trigger_hook.write() = Some(Arc::new(
                move |uuid, target_world, bypass_cooldown, bypass_cost| {
                    let req = RtpRequest {
                        player: uuid,
                        target_world,
                        biomes: Vec::new(),
                        location_name: None,
                        bypass_cooldown,
                        bypass_delay: true,
                        bypass_cost,
                        initiator: None,
                        consume_stick_hand: None,
                        include_party: false,
                    };
                    start_rtp_detached(
                        Arc::clone(&rt_h),
                        Arc::clone(&st_h),
                        Arc::clone(&act_h),
                        Arc::clone(&svc_h),
                        Arc::clone(&add_h),
                        req,
                    )
                },
            ));
        }

        service::set_global_state(Arc::clone(&service_state));
        service::provide()?;

        commands::register_permissions(load)?;
        addons::commands::register_permissions(load)?;
        commands::register_commands(load)?;
        addons::commands::register_commands(load)?;
        engine::register_handlers(load)?;
        addons::register_handlers(load)?;

        Ok(Self {
            data_dir,
            runtime,
            storage,
            active,
            service_state,
            addons,
            gui,
            queue_task: Mutex::new(None),
            addon_task: Mutex::new(None),
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        register_permission_meta();
        let rt = self.runtime();
        if let Some(ref warn) = rt.load_warning {
            soulshale_plugin::warn!("{PLUGIN_ID}: {warn}");
        }
        if let Err(e) = placeholders::register(
            self.runtime_handle(),
            Arc::clone(&self.storage),
            Arc::clone(&self.active),
        ) {
            soulshale_plugin::warn!("{PLUGIN_ID}: failed to register betterrtp placeholders: {e}");
        }
        match engine::start_queue_refiller(self) {
            Ok(task_id) => {
                *self.queue_task.lock() = Some(task_id);
            }
            Err(e) => {
                soulshale_plugin::warn!("{PLUGIN_ID}: failed to start queue refiller: {e}");
            }
        }
        match addons::start_addon_ticker(self) {
            Ok(task_id) => {
                *self.addon_task.lock() = Some(task_id);
            }
            Err(e) => {
                soulshale_plugin::warn!("{PLUGIN_ID}: failed to start addon ticker: {e}");
            }
        }
        let queued = self.storage.queue_count(None).unwrap_or(0);
        let portals_count = self.addons.portals().len();
        let logs_count = self.addons.logger_db().count().unwrap_or(0);
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, db={}, lang={}, queue={}, cooldown={}s, portals={}, addon_logs={}, service={})",
            env!("CARGO_PKG_VERSION"),
            rt.betterrtp_dir.display(),
            rt.db_path.display(),
            rt.locale.language_file(),
            queued,
            rt.bundle.main.settings.cooldown.time_secs,
            portals_count,
            logs_count,
            service::SERVICE_WILDRTP_V1,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        if let Some(task_id) = self.queue_task.lock().take() {
            let _ = task_id.cancel();
        }
        if let Some(task_id) = self.addon_task.lock().take() {
            let _ = task_id.cancel();
        }
        self.gui.clear_all();
        self.addons.clear_all();
        self.active.clear_all();
        placeholders::unregister();
        let _ = service::withdraw();
        service::clear_global_state();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent WildRtp);
