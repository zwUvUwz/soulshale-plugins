//! `claimcore` — unified native Rust land-claim plugin for Soulshale synthesizing
//! GriefDefender 3.2, GriefPrevention 16.18, GP3D v20, GPFlags 5.14, GPEasyGUI 1.6,
//! GPShop 2.2, GPTeleport, GPTitles, ClaimLog, TransferClaimBlocks, GPTransferAllClaims,
//! qGP-Contexts, and qGPTrust.

pub mod bluemap;
pub mod compat;
pub mod config;
pub mod economy;
pub mod error;
pub mod flags;
pub mod geometry;
pub mod gui;
pub mod migrate;
pub mod model;
pub mod placeholders;
pub mod protection;
pub mod service;
pub mod state;
pub mod storage;
pub mod tools;
pub mod visuals;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use chrono::Utc;
use soulshale_plugin::prelude::*;
use soulshale_plugin::services::{self, ServicePriority};

use crate::gui::GuiManager;
use crate::protection::ClaimProtectionProvider;
use crate::state::ClaimCoreState;

/// Canonical plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "claimcore";

pub const PERM_USE: &str = "claimcore.use";
pub const PERM_SHOP: &str = "claimcore.shop";
pub const PERM_BYPASS: &str = "claimcore.admin.bypass";
pub const PERM_ADMIN: &str = "claimcore.admin";

/// Concurrent Soulshale plugin state.
#[derive(Debug)]
pub struct ClaimCorePlugin {
    pub state: Arc<ClaimCoreState>,
    pub gui: Arc<GuiManager>,
}

impl ConcurrentPlugin for ClaimCorePlugin {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/claimcore"));
        let state = Arc::new(
            ClaimCoreState::init(data_dir)
                .map_err(|e| Error::msg(format!("{PLUGIN_ID} init failed: {e}")))?,
        );
        let gui = Arc::new(GuiManager::new());
        gui::install_global_gui(Arc::clone(&gui));

        load.permission(PERM_USE, PermissionDefault::True)?;
        load.permission(PERM_SHOP, PermissionDefault::True)?;
        load.permission(PERM_BYPASS, PermissionDefault::Op)?;
        load.permission(PERM_ADMIN, PermissionDefault::Op)?;

        services::register_area_protection(
            ServicePriority::Normal,
            ClaimProtectionProvider {
                state: Arc::clone(&state),
            },
        )?;
        placeholders::register(Arc::clone(&state))?;
        protection::listeners::register_all(load)?;
        tools::commands::register_commands(load, state.config.read().commands.register_short_aliases)?;

        Ok(Self { state, gui })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        register_perm_meta();

        let st_svc = Arc::clone(&self.state);
        service::install_index_getter(Arc::new(move || st_svc.index()));
        if let Err(err) = service::provide() {
            soulshale_plugin::warn!("{PLUGIN_ID}: failed providing {}: {err}", service::SERVICE_CLAIMCORE_V1);
        }

        // Initial BlueMap sync (keep dirty flag true if bluemap.v1 isn't enabled yet)
        let cfg = self.state.config.read().clone();
        let synced_opt = bluemap::sync_all_to_bluemap(&cfg, &self.state.index());
        let synced = synced_opt.unwrap_or(0);
        if synced_opt.is_some() {
            self.state.bluemap_dirty.store(false, Ordering::Release);
            self.state.last_bluemap_sync_ms.store(Utc::now().timestamp_millis(), Ordering::Relaxed);
        } else {
            self.state.bluemap_dirty.store(true, Ordering::Release);
        }

        // Start debounced BlueMap sync (full on config/reload, incremental delta per claim otherwise)
        let st_bm = Arc::clone(&self.state);
        let _ = scheduler::every(Owner::Global, 40, 40, move |_ctx| {
            let now = Utc::now().timestamp_millis();
            let cfg = st_bm.config.read().clone();
            if !cfg.bluemap.enabled {
                return Ok(());
            }
            if now.saturating_sub(st_bm.last_bluemap_sync_ms.load(Ordering::Relaxed))
                < cfg.bluemap.sync_debounce_ms as i64
            {
                return Ok(());
            }
            if st_bm.bluemap_dirty.load(Ordering::Acquire) {
                if bluemap::sync_all_to_bluemap(&cfg, &st_bm.index()).is_some() {
                    st_bm.bluemap_dirty.store(false, Ordering::Release);
                    st_bm.bluemap_dirty_claims.clear();
                    st_bm.bluemap_removed_claims.clear();
                    st_bm.last_bluemap_sync_ms.store(now, Ordering::Relaxed);
                }
                return Ok(());
            }
            let has_deltas = !st_bm.bluemap_removed_claims.is_empty()
                || !st_bm.bluemap_dirty_claims.is_empty();
            if !has_deltas {
                return Ok(());
            }
            let idx = st_bm.index();
            let removed_keys: Vec<i64> = st_bm
                .bluemap_removed_claims
                .iter()
                .map(|e| *e.key())
                .collect();
            let mut online = true;
            for cid in removed_keys {
                if let Some((_, (world, set_id))) = st_bm.bluemap_removed_claims.remove(&cid)
                    && bluemap::remove_claim_marker(&cfg, &world, &set_id, cid).is_none()
                {
                    st_bm.bluemap_removed_claims.insert(cid, (world, set_id));
                    online = false;
                    break;
                }
            }
            if online {
                let dirty_keys: Vec<i64> = st_bm
                    .bluemap_dirty_claims
                    .iter()
                    .map(|e| *e.key())
                    .collect();
                for cid in dirty_keys {
                    if let Some((_, prev_loc)) = st_bm.bluemap_dirty_claims.remove(&cid)
                        && bluemap::sync_claim_delta(&cfg, &idx, cid, prev_loc.clone()).is_none()
                    {
                        st_bm.bluemap_dirty_claims.insert(cid, prev_loc);
                        break;
                    }
                }
            }
            st_bm.last_bluemap_sync_ms.store(now, Ordering::Relaxed);
            Ok(())
        });

        let prune_ticks = cfg.storage.auto_prune_interval_secs.max(60).saturating_mul(20);
        let st_prune = Arc::clone(&self.state);
        let _ = scheduler::every(Owner::Global, prune_ticks, prune_ticks, move |_ctx| {
            let cfg = st_prune.config.read().clone();
            if let Ok((logs, shop, snaps)) = st_prune.storage.prune_storage(
                cfg.storage.log_retention_days,
                cfg.storage.log_max_entries,
                cfg.storage.snapshot_max_per_claim,
                cfg.economy.shop_history_max_entries,
                Utc::now().timestamp_millis(),
            ) && logs + shop + snaps > 0
            {
                soulshale_plugin::info!(
                    "{PLUGIN_ID}: pruned logs={logs}, shop_tx={shop}, snapshots={snaps}"
                );
            }
            Ok(())
        });

        let accrual_ticks = cfg.claims.accrual_interval_secs.max(60).saturating_mul(20);
        let st_acc = Arc::clone(&self.state);
        let _ = scheduler::every(Owner::Global, accrual_ticks, accrual_ticks, move |_ctx| {
            accrue_online_players(&st_acc);
            Ok(())
        });

        if cfg.expiration.enabled {
            let exp_ticks = cfg.expiration.check_interval_secs.max(300).saturating_mul(20);
            let st_exp = Arc::clone(&self.state);
            let _ = scheduler::every(Owner::Global, exp_ticks, exp_ticks, move |_ctx| {
                let expired = st_exp.expired_claim_ids(Utc::now().timestamp_millis());
                for cid in expired {
                    let _ = st_exp.delete_claim(cid, None, "system:expiry");
                }
                Ok(())
            });
        }

        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled ({} claims, {} bluemap shapes synced)",
            env!("CARGO_PKG_VERSION"),
            self.state.index().claims.len(),
            synced
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        let _ = service::withdraw();
        service::clear_index_getter();
        self.state.keep_loaded.clear();
        self.gui.clear_all();
        self.state.storage.checkpoint(true);
        soulshale_plugin::info!("{PLUGIN_ID} disabled cleanly");
        Ok(())
    }
}

fn accrue_online_players(st: &ClaimCoreState) {
    let cfg = st.config.read().claims.clone();
    if cfg.accrued_per_hour <= 0 {
        return;
    }
    let delta = ((cfg.accrued_per_hour as f64) * (cfg.accrual_interval_secs as f64) / 3600.0)
        .round()
        .max(1.0) as i64;
    let now = Utc::now().timestamp_millis();
    for p in Player::online().unwrap_or_default() {
        let Ok(loc) = p.position() else { continue };
        let key = p.uuid().to_u128();
        let moved = match st.last_move_pos.get(&key) {
            Some(prev) => {
                let dx = prev.0 - loc.pos.x;
                let dy = prev.1 - loc.pos.y;
                let dz = prev.2 - loc.pos.z;
                (dx * dx + dy * dy + dz * dz).sqrt() >= cfg.afk_min_move_blocks
            }
            None => true,
        };
        st.last_move_pos
            .insert(key, (loc.pos.x, loc.pos.y, loc.pos.z, now));
        if !moved {
            continue;
        }
        let name = p.name().unwrap_or_default();
        let mut acc = st.ensure_account(p.uuid(), &name);
        let mut max_cap = cfg.max_accrued_blocks;
        for tier in &cfg.permission_tiers {
            if p.has_permission(&tier.permission).unwrap_or(false) {
                max_cap = max_cap.max(tier.max_accrued_blocks);
            }
        }
        if acc.accrued_blocks < max_cap {
            acc.accrued_blocks = (acc.accrued_blocks + delta).min(max_cap);
            acc.last_seen_ms = now;
            let _ = st.update_account(p.uuid(), acc);
        }
    }
}

fn register_perm_meta() {
    use abi_support::perms::register_perm_meta as reg;
    reg(PERM_USE, "Sử dụng ClaimCore (/claim, xẻng vàng, GUI)", "Use ClaimCore player features", "/claim", 0);
    reg(PERM_SHOP, "Mua bán claim blocks trong Shop", "Access claim block shop", "/claimshop", 0);
    reg(PERM_BYPASS, "Bỏ qua bảo vệ claim (/aclaim ignore)", "Bypass claim protection", "/aclaim ignore", 2);
    reg(PERM_ADMIN, "Toàn quyền quản trị ClaimCore & Setup Studio", "Full ClaimCore admin access", "/aclaim setup", 2);
}

soulshale_plugin::export_plugin!(concurrent ClaimCorePlugin);
