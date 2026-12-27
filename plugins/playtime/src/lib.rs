//! `playtime` — 1:1 native Rust Soulshale replacement for `PlayTime v3.4.1`.
//!
//! - Exact YAML compatibility with `../PlayTime/`: `config.yml`, `messages.yml`, `data.yml`,
//!   `daily-playtime.yml`, `streaks-data.yml`, `achieved-rewards.yml`, `exclusions.yml`, and
//!   `rewards/{constant,daily,session,streaks,unique}.yml`.
//! - Interactive Chest GUIs (`abi_support::menu::OpenMenuTracker`) for `/pt top` (`topday`,
//!   `topmonth`) and `/pt rewards` (claimable/achieved rewards across all 5 categories).
//! - Registers `%playtime_*%` placeholders at `ServicePriority::Highest`.
//! - Handles `/playtime` command collision with `adminsuite` gracefully while always registering
//!   `/pt`, `/playertime`, `/onlinetime`, `/timeplayed`, and `/ot`.

pub mod commands;
pub mod config;
pub mod error;
pub mod gui;
pub mod placeholders;
pub mod rewards;
pub mod storage;
pub mod text;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use abi_support::ffi::uuid_to_bytes;
use abi_support::menu::OpenMenuTracker;
use parking_lot::{Mutex, RwLock};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Load, scheduler};
use uuid::Uuid as StdUuid;

use crate::config::LoadedBundle;
use crate::gui::RuntimeState;
use crate::placeholders::PlaceholderState;
use crate::storage::PlayTimeStorage;
use crate::text::{now_secs, today_iso};

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "playtime";

/// Main concurrent Soulshale plugin struct for `playtime`.
#[derive(Debug)]
pub struct PlayTime {
    /// Shared runtime state (config bundle, YAML storage, open GUI sessions).
    pub state: Arc<RuntimeState>,
    tick_task: Mutex<Option<scheduler::TaskId>>,
}

impl ConcurrentPlugin for PlayTime {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/playtime"));
        let config_dir = LoadedBundle::resolve_config_dir(&data_dir);
        let bundle = Arc::new(LoadedBundle::load_from_dir(&config_dir).map_err(|e| {
            Error::msg(format!(
                "failed to load PlayTime configs from {}: {e}",
                config_dir.display()
            ))
        })?);
        let storage = Arc::new(PlayTimeStorage::open(&config_dir).map_err(|e| {
            Error::msg(format!(
                "failed to open PlayTime YAML storage in {}: {e}",
                config_dir.display()
            ))
        })?);

        let placeholder_state = Arc::new(PlaceholderState {
            bundle: RwLock::new(Arc::clone(&bundle)),
            storage: Arc::clone(&storage),
        });
        let state = Arc::new(RuntimeState {
            data_dir,
            bundle: RwLock::new(Arc::clone(&bundle)),
            storage,
            sessions: OpenMenuTracker::new(),
            placeholder_state: Arc::clone(&placeholder_state),
        });

        placeholders::register(placeholder_state)?;
        commands::register_permissions(load, &bundle)?;
        commands::register_commands(load)?;
        gui::register_events(load)?;

        Ok(Self {
            state,
            tick_task: Mutex::new(None),
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        abi_support::perms::register_perm_meta("playtime.use", "Xem thời gian chơi của bản thân", "View your own playtime", "/pt", 1);
        abi_support::perms::register_perm_meta("playtime.viewother", "Xem thời gian chơi của người chơi khác", "View another players playtime", "/pt", 2);
        abi_support::perms::register_perm_meta("playtime.top", "Xem bảng xếp hạng thời gian chơi", "View playtime leaderboard", "/pt", 1);
        abi_support::perms::register_perm_meta("playtime.toprange", "Xem bảng xếp hạng thời gian chơi theo khoảng ngày", "View playtime leaderboard for a date range", "/pt", 2);
        abi_support::perms::register_perm_meta("playtime.rewards", "Mở và nhận thưởng mốc thời gian chơi", "Open and claim playtime milestone rewards", "/pt", 1);
        abi_support::perms::register_perm_meta("playtime.streaks", "Xem và nhận thưởng chuỗi ngày đăng nhập", "View and claim login streak rewards", "/pt", 1);
        abi_support::perms::register_perm_meta("playtime.resetplaytime", "Đặt lại thời gian chơi của người chơi", "Reset a player's playtime", "/pt resetplaytime", 2);
        abi_support::perms::register_perm_meta("playtime.clearrewards", "Xóa dữ liệu phần thưởng của người chơi", "Clear a player's reward data", "/pt clearrewards", 2);
        abi_support::perms::register_perm_meta("playtime.admin", "Quyền quản trị PlayTime", "Administer PlayTime plugin", "/pt", 2);
        abi_support::perms::register_perm_meta("playtime.reload", "Tải lại cấu hình PlayTime", "Reload PlayTime configuration", "/pt", 2);
        let b = self.state.bundle();
        for w in &b.warnings {
            soulshale_plugin::warn!("{PLUGIN_ID}: {w}");
        }

        // 1-second playtime tracker + streak evaluation + auto-claim + periodic save.
        let state_for_task = Arc::clone(&self.state);
        let tick_counter = Arc::new(AtomicU64::new(0));
        let task_id = scheduler::every(Owner::Global, 20, 20, move |_ctx| {
            let ticks = tick_counter.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            let bundle = state_for_task.bundle();
            let today = today_iso();
            let now = now_secs();
            let online_uuids = state_for_task.storage.tick_online(
                1,
                &today,
                now,
                bundle.config.settings.afk.enabled,
                bundle.config.settings.afk.threshold_seconds,
                &bundle.config.settings.afk.afk_worlds,
            );
            if ticks.is_multiple_of(5) {
                for u in &online_uuids {
                    if let Some(snap) = state_for_task.storage.snapshot(*u) {
                        rewards::update_streaks_for_player(
                            &bundle,
                            &state_for_task.storage,
                            &snap,
                            &today,
                        );
                    }
                    let abi_u = soulshale_plugin::Uuid::from_u128(u.as_u128());
                    rewards::process_auto_claims(&bundle, &state_for_task.storage, *u, abi_u);
                }
            }
            if ticks.is_multiple_of(60) {
                let _ = state_for_task.storage.save_if_dirty();
            }
            Ok(())
        })?;
        *self.tick_task.lock() = Some(task_id);

        // Seed already-online players in case of hot reload.
        if let Ok(online) = soulshale_plugin::Player::online() {
            let now = now_secs();
            for p in online {
                let std_u = StdUuid::from_bytes(uuid_to_bytes(p.uuid()));
                let name = p.name().unwrap_or_default();
                self.state.storage.on_join(std_u, &name, "world", now);
            }
        }

        let total_rewards: usize = b.rewards.values().map(|c| c.rewards.len()).sum();
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, players={}, daily_dates={}, rewards={}, namespace=%{}_*%)",
            env!("CARGO_PKG_VERSION"),
            b.config_dir.display(),
            self.state.storage.player_count(),
            self.state.storage.daily_date_count(),
            total_rewards,
            placeholders::NAMESPACE,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        if let Some(task_id) = self.tick_task.lock().take() {
            let _ = task_id.cancel();
        }
        placeholders::unregister();
        self.state.sessions.clear();
        let _ = self.state.storage.save_if_dirty();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent PlayTime);
