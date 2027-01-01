//! Live Soulshale runtime for `villagerrestock`.
//!
//! Hooks `PLAYER_INTERACT_ENTITY`, `PLAYER_TRADE`, and `VILLAGER_REPLENISH_TRADE` to reset
//! villager/wandering-trader recipe uses, apply `maxTrades`, and clear demand price penalties.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use abi_support::PlayerKey;
use parking_lot::RwLock;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{
    Concurrent, Key, Load, Text, Uuid, World, WorldHandle, event, merchant_offers,
    set_merchant_offers,
};

use crate::config::{InstantRestockConfig, LoadedConfig, load_config};
use crate::restock::{
    OfferState, apply_offer_restock, evaluate_eligibility, extract_profession_from_snbt,
    is_villager, rewrite_offer_snbt,
};

/// Admin permission node for `/instantrestock`.
pub const PERM_ADMIN: &str = "villagerrestock.admin";
/// Reload permission node for `/instantrestock reload`.
pub const PERM_RELOAD: &str = "villagerrestock.reload";

/// Shared concurrent state for `villagerrestock`.
#[derive(Debug)]
pub struct RuntimeState {
    data_dir: PathBuf,
    loaded: RwLock<LoadedConfig>,
    cooldowns: RwLock<HashMap<PlayerKey, Instant>>,
    restock_count: AtomicU64,
    trades_handled: AtomicU64,
}

impl RuntimeState {
    /// Creates a new runtime state by loading `config.json` from sibling `../InstantRestock/`
    /// or `data_dir`.
    #[must_use]
    pub fn new(data_dir: PathBuf) -> Self {
        let loaded = load_config(&data_dir);
        Self {
            data_dir,
            loaded: RwLock::new(loaded),
            cooldowns: RwLock::new(HashMap::new()),
            restock_count: AtomicU64::new(0),
            trades_handled: AtomicU64::new(0),
        }
    }

    /// Returns a cloned snapshot of the active configuration.
    #[must_use]
    pub fn config(&self) -> InstantRestockConfig {
        self.loaded.read().config.clone()
    }

    /// Returns the resolved path to `config.json`.
    #[must_use]
    pub fn config_path(&self) -> PathBuf {
        self.loaded.read().path.clone()
    }

    /// Returns non-fatal warnings collected during the most recent config load.
    #[must_use]
    pub fn warnings(&self) -> Vec<String> {
        self.loaded.read().warnings.clone()
    }

    /// Reloads `config.json` from disk.
    pub fn reload(&self) -> std::result::Result<InstantRestockConfig, String> {
        let next = load_config(&self.data_dir);
        if let Some(first_warn) = next.warnings.first() {
            // If the file exists but failed to parse, report the error without clobbering active config.
            if next.path.is_file() {
                return Err(first_warn.clone());
            }
        }
        let cfg = next.config.clone();
        *self.loaded.write() = next;
        self.clear_cooldowns();
        Ok(cfg)
    }

    /// Total number of merchant restocks performed since startup.
    #[must_use]
    pub fn restock_count(&self) -> u64 {
        self.restock_count.load(Ordering::Relaxed)
    }

    /// Total number of player trades processed since startup.
    #[must_use]
    pub fn trades_handled(&self) -> u64 {
        self.trades_handled.load(Ordering::Relaxed)
    }

    /// Clears tracked per-entity cooldown timestamps.
    pub fn clear_cooldowns(&self) {
        self.cooldowns.write().clear();
    }

    /// Returns `true` if `merchant` is allowed to restock now, updating its cooldown timestamp.
    /// Periodically prunes expired entries so the map stays bounded over server uptime.
    pub fn check_and_stamp_cooldown(&self, merchant: Uuid, cooldown_ms: u64) -> bool {
        if cooldown_ms == 0 {
            return true;
        }
        let now = Instant::now();
        let min_gap = Duration::from_millis(cooldown_ms);
        let key = PlayerKey::from(merchant);
        let mut map = self.cooldowns.write();
        if map.len() > 1024 {
            map.retain(|_, last| now.duration_since(*last) < min_gap);
        }
        if let Some(&last) = map.get(&key)
            && now.duration_since(last) < min_gap
        {
            return false;
        }
        map.insert(key, now);
        true
    }

    fn record_restock(&self) {
        self.restock_count.fetch_add(1, Ordering::Relaxed);
    }

    fn record_trade(&self) {
        self.trades_handled.fetch_add(1, Ordering::Relaxed);
    }
}

/// Registers entity interaction, trade, and replenish listeners.
pub fn register_events(load: &mut Load<crate::VillagerRestock, Concurrent>) -> Result<()> {
    load.on::<event::PlayerInteractEntity>()
        .handle(|plugin, ctx, ev| {
            if ev.is_cancelled() {
                return Ok(());
            }
            let player = ev.player();
            let entity_uuid = ev.entity();
            if let Ok(loc) = ctx.entity(entity_uuid).location() {
                let pos = BlockPos {
                    x: loc.pos.x.floor() as i32,
                    y: loc.pos.y.floor() as i32,
                    z: loc.pos.z.floor() as i32,
                };
                if !soulshale_plugin::services::may(
                    Some(player),
                    soulshale_plugin::services::Action::Interact,
                    World(loc.world),
                    pos,
                )
                .unwrap_or(false)
                {
                    return Ok(());
                }
            }
            handle_interact(&plugin.state, ctx, entity_uuid);
            Ok(())
        })?;

    load.on::<event::PlayerTrade>().handle(|plugin, ctx, ev| {
        let merchant_uuid = ev.merchant();
        let cfg = plugin.state.config();
        let Some((entity_key, profession, world_key)) = inspect_merchant(ctx, merchant_uuid) else {
            return Ok(());
        };
        if evaluate_eligibility(
            &cfg,
            &entity_key,
            profession.as_deref(),
            world_key.as_deref(),
        )
        .is_err()
        {
            return Ok(());
        }

        if cfg.max_trades == 0 {
            ev.set_increase_uses(false);
        }
        plugin.state.record_trade();

        if plugin
            .state
            .check_and_stamp_cooldown(merchant_uuid, cfg.cooldown_ms)
        {
            let _ = restock_merchant_offers(&plugin.state, ctx, &cfg, merchant_uuid);
        }
        Ok(())
    })?;

    load.on::<event::VillagerReplenishTrade>()
        .handle(|plugin, ctx, ev| {
            let merchant_uuid = ev.merchant();
            let cfg = plugin.state.config();
            let entity_key = Key::from_raw(ev.kind()).name().unwrap_or_default();
            let (profession, world_key) = inspect_merchant(ctx, merchant_uuid)
                .map(|(_, prof, world)| (prof, world))
                .unwrap_or((None, None));
            if evaluate_eligibility(
                &cfg,
                &entity_key,
                profession.as_deref(),
                world_key.as_deref(),
            )
            .is_err()
            {
                return Ok(());
            }

            if let Some(updated_snbt) = rewrite_offer_snbt(&cfg, ev.trade()) {
                ev.set_trade(&Text::plain(&updated_snbt));
                plugin.state.record_restock();
            }
            Ok(())
        })?;

    Ok(())
}

fn handle_interact(state: &Arc<RuntimeState>, ctx: &Ctx<'_>, entity_uuid: Uuid) {
    let cfg = state.config();
    if cfg.uninstall_mode {
        return;
    }
    let Some((entity_key, profession, world_key)) = inspect_merchant(ctx, entity_uuid) else {
        return;
    };
    if evaluate_eligibility(
        &cfg,
        &entity_key,
        profession.as_deref(),
        world_key.as_deref(),
    )
    .is_err()
    {
        return;
    }
    if !state.check_and_stamp_cooldown(entity_uuid, cfg.cooldown_ms) {
        return;
    }
    let _ = restock_merchant_offers(state, ctx, &cfg, entity_uuid);
}

fn inspect_merchant(
    ctx: &Ctx<'_>,
    merchant_uuid: Uuid,
) -> Option<(String, Option<String>, Option<String>)> {
    let entity = ctx.entity(merchant_uuid);
    let entity_key = entity.kind().ok()?.name().ok()?;
    let profession = if is_villager(&entity_key) {
        entity
            .nbt()
            .ok()
            .and_then(|snbt| extract_profession_from_snbt(&snbt))
    } else {
        None
    };
    let world_key = entity
        .location()
        .ok()
        .and_then(|loc| world_folder_name(loc.world));
    Some((entity_key, profession, world_key))
}

fn world_folder_name(handle: WorldHandle) -> Option<String> {
    let mut name = None;
    let _ = World(handle).info(|info| {
        if info.folder.len == 0 || info.folder.ptr.is_null() {
            return;
        }
        // SAFETY: `info.folder` is host-provided UTF-8 valid for the duration of this `info` callback.
        let bytes = unsafe { std::slice::from_raw_parts(info.folder.ptr, info.folder.len) };
        if let Ok(s) = std::str::from_utf8(bytes) {
            name = Some(s.to_owned());
        }
    });
    name
}

fn restock_merchant_offers(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    cfg: &InstantRestockConfig,
    merchant_uuid: Uuid,
) -> bool {
    let Ok(mut offers) = merchant_offers(ctx, merchant_uuid) else {
        return false;
    };
    if offers.is_empty() {
        return false;
    }

    let mut changed = false;
    for offer in &mut offers {
        let mut snapshot = OfferState {
            uses: offer.uses,
            max_uses: offer.max_uses,
            demand: offer.demand,
            special_price: offer.special_price,
        };
        if apply_offer_restock(cfg, &mut snapshot) {
            offer.uses = snapshot.uses;
            offer.max_uses = snapshot.max_uses;
            offer.demand = snapshot.demand;
            offer.special_price = snapshot.special_price;
            changed = true;
        }
    }

    if changed && set_merchant_offers(ctx, merchant_uuid, &offers).is_ok() {
        state.record_restock();
        return true;
    }
    false
}
