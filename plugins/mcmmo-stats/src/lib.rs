//! `mcmmo-stats` — 1:1 native Rust RPG stat allocation & hybrid passive progression plugin.
//!
//! Features:
//! - Direct YAML compatibility with optional sibling `../McMmoStats/` (`config.yml`, `gui.yml`,
//!   `hybrid.yml`, `messages.yml`, `stats.yml`, `lang/vi-vn.yml`, `lang/en-us.yml`).
//! - SQLite WAL schema storing `mcmmostats_players`, `mcmmostats_stats`, and
//!   `mcmmostats_milestones` rows.
//! - Optional C-ABI consumer for `rpgskills.v1` with graceful degradation when unavailable.
//! - Exports `mcmmostats.v1` C-ABI service and `%mcmmostats_*%` placeholders.
//! - Interactive 54-slot Stats Allocation & 27-slot Reset Confirmation Chest GUIs via
//!   `abi_support::menu::OpenMenuTracker`.

pub mod commands;
pub mod config;
pub mod engine;
pub mod gui;
pub mod placeholders;
pub mod service;
pub mod storage;
pub mod text;


/// Submits permission metadata to `permcore.meta.v1` when available.
pub(crate) fn register_permission_meta() {
    const META: &[(&str, &str, &str, &str, u32)] = &[
        ("mcmmostats.user", "Xem thống kê kỹ năng McMMO", "View McMMO skill stats", "/mcmmostats", 1),
        ("mcmmostats.reset", "Đặt lại chỉ số kỹ năng McMMO", "Reset McMMO skill stats", "/mcmmostats", 1),
        ("mcmmostats.bypass.resetcost", "Bỏ qua chi phí đặt lại chỉ số", "Bypass stat reset cost", "/mcmmostats", 2),
        ("mcmmostats.admin", "Quản trị và tải lại McMmoStats", "Administer and reload McMmoStats", "/mcmmostats", 2),
    ];
    for &(node, desc_vi, desc_en, command, default_val) in META {
        abi_support::perms::register_perm_meta(node, desc_vi, desc_en, command, default_val);
    }
}

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;

use abi_support::menu::OpenMenuTracker;
use parking_lot::Mutex;
use soulshale_plugin::prelude::*;
use soulshale_plugin::scheduler::TaskId;
use soulshale_plugin::{Concurrent, Load};

use crate::engine::StatsEngine;
use crate::gui::RuntimeState;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "mcmmo-stats";

/// Main concurrent Soulshale plugin handle for `mcmmo-stats`.
#[derive(Debug)]
pub struct McMmoStats {
    /// Shared runtime state (engine + open menu tracker).
    pub state: Arc<RuntimeState>,
    /// Periodic auto-save scheduler task.
    autosave_task: Mutex<Option<TaskId>>,
}

impl ConcurrentPlugin for McMmoStats {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let data_dir = soulshale_plugin::data_dir()
            .unwrap_or_else(|_| PathBuf::from("plugins/mcmmo-stats"));
        let engine = Arc::new(StatsEngine::new(data_dir).map_err(Error::msg)?);
        let state = Arc::new(RuntimeState {
            engine: Arc::clone(&engine),
            menus: OpenMenuTracker::new(),
        });

        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        gui::register_events(load)?;

        service::set_global_engine(Arc::clone(&engine));
        service::provide()?;

        Ok(Self {
            state,
            autosave_task: Mutex::new(None),
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        register_permission_meta();
        let bundle = self.state.engine.bundle();
        for w in &bundle.warnings {
            soulshale_plugin::warn!("{PLUGIN_ID}: {w}");
        }
        if let Err(err) = placeholders::register(Arc::clone(&self.state.engine)) {
            soulshale_plugin::debug!("{PLUGIN_ID}: placeholder registration skipped: {err}");
        }

        let interval_secs = bundle.main.auto_save_interval_seconds.max(30);
        let interval_ticks = interval_secs.saturating_mul(20);
        let engine_for_save = Arc::clone(&self.state.engine);
        if let Ok(task_id) =
            scheduler::every(Owner::Global, interval_ticks, interval_ticks, move |_ctx| {
                engine_for_save.flush_all();
                Ok(())
            })
        {
            *self.autosave_task.lock() = Some(task_id);
        }

        let store = self.state.engine.store();
        let players = store.count_players().unwrap_or(0);
        let stats_rows = store.count_stats().unwrap_or(0);
        let ms_rows = store.count_milestones().unwrap_or(0);

        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, db={}, players={players}, stats_rows={stats_rows}, milestones={ms_rows}, stats_defs={}, skills={}, service={})",
            env!("CARGO_PKG_VERSION"),
            bundle.config_dir.display(),
            bundle.db_path.display(),
            bundle.stats.len(),
            bundle.hybrid.passive_scaling.len(),
            service::SERVICE_MCMMOSTATS_V1,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        if let Some(task) = self.autosave_task.lock().take() {
            let _ = task.cancel();
        }
        self.state.engine.flush_all();
        let _ = placeholders::unregister();
        let _ = service::withdraw();
        service::clear_global_engine();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent McMmoStats);
