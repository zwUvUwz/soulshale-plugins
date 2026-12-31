//! Native `betterrtp` placeholder namespace implementing all 16 placeholders from `placeholders.yml`.
//!
//! Registered via `soulshale_plugin::services::register_placeholders("betterrtp", ...)` so
//! `placeholderhub` and any native/Paper plugin can resolve `%betterrtp_*%`.

use std::sync::Arc;

use abi_support::ffi::uuid_to_bytes;
use parking_lot::RwLock;
use soulshale_plugin::abi::Uuid as AbiUuid;
use soulshale_plugin::services::{self, Economy, ServicePriority};
use soulshale_plugin::{Player, Result};
use uuid::Uuid;

use crate::RuntimeSnapshot;
use crate::engine::ActiveRtpManager;
use crate::locale::format_duration;
use crate::storage::{CooldownStatus, RtpStorage, now_epoch_ms};

/// Environment callbacks for resolving placeholders (allows deterministic unit testing).
pub trait PlaceholderEnv: Send + Sync {
    /// Returns the player's current world name, if known.
    fn current_world(&self, uuid: Uuid) -> Option<String>;
    /// Checks whether the player has `node`.
    fn has_permission(&self, uuid: Uuid, node: &str) -> bool;
    /// Returns the player's economy balance if an economy provider is active.
    fn economy_balance(&self, uuid: Uuid) -> Option<f64>;
    /// Returns the player's last-known food level (`0..=20`), if known.
    fn food_level(&self, uuid: Uuid) -> Option<i64>;
}

/// Live Soulshale implementation of [`PlaceholderEnv`].
#[derive(Debug)]
struct LivePlaceholderEnv {
    active: Arc<ActiveRtpManager>,
}

impl PlaceholderEnv for LivePlaceholderEnv {
    fn current_world(&self, uuid: Uuid) -> Option<String> {
        self.active.last_known_world(uuid)
    }

    fn has_permission(&self, uuid: Uuid, node: &str) -> bool {
        let raw = abi_support::ffi::uuid_from_bytes(*uuid.as_bytes());
        Player::new(raw).has_permission(node).unwrap_or(false)
    }

    fn economy_balance(&self, uuid: Uuid) -> Option<f64> {
        if !Economy::available() {
            return None;
        }
        let raw = abi_support::ffi::uuid_from_bytes(*uuid.as_bytes());
        Economy::balance(raw, "").ok()
    }

    fn food_level(&self, uuid: Uuid) -> Option<i64> {
        self.active.last_known_food(uuid)
    }
}

/// Canonical and legacy placeholder namespaces registered by `wildrtp`.
pub const NAMESPACES: [&str; 2] = ["wildrtp", "betterrtp"];

/// Registers `%wildrtp_*%` (canonical) and `%betterrtp_*%` (legacy alias) placeholders.
pub fn register(
    runtime: Arc<RwLock<Arc<RuntimeSnapshot>>>,
    storage: Arc<RtpStorage>,
    active: Arc<ActiveRtpManager>,
) -> Result<()> {
    let env = Arc::new(LivePlaceholderEnv { active });
    for ns in NAMESPACES {
        let rt_h = Arc::clone(&runtime);
        let st_h = Arc::clone(&storage);
        let env_h = Arc::clone(&env);
        services::register_placeholders(ns, ServicePriority::Normal, move |player, params| {
            let uuid = player.map(|raw: AbiUuid| Uuid::from_bytes(uuid_to_bytes(raw)));
            let rt = rt_h.read().clone();
            resolve_placeholder(&rt, &st_h, env_h.as_ref(), uuid, params, now_epoch_ms())
        })?;
    }
    Ok(())
}

/// Unregisters all placeholder namespaces owned by `wildrtp`.
pub fn unregister() {
    for ns in NAMESPACES {
        let _ = services::unregister_placeholders(ns);
    }
}

/// Resolves a single `betterrtp` placeholder parameter (the text after `betterrtp_`).
pub fn resolve_placeholder(
    rt: &RuntimeSnapshot,
    storage: &RtpStorage,
    env: &dyn PlaceholderEnv,
    player: Option<Uuid>,
    params: &str,
    now_ms: i64,
) -> Option<String> {
    let key = params.trim().to_ascii_lowercase();
    let fmt = &rt.bundle.placeholders.time_format;
    let can = &rt.bundle.placeholders.can_rtp;
    let cd_cfg = &rt.bundle.main.settings.cooldown;

    if key == "count" {
        let count = player
            .and_then(|u| storage.get_player_rtp_count(u).ok())
            .unwrap_or(0);
        return Some(count.to_string());
    }

    let resolve_world = |explicit: Option<&str>| -> String {
        if let Some(w) = explicit
            && !w.is_empty()
        {
            return w.to_owned();
        }
        player
            .and_then(|u| env.current_world(u))
            .unwrap_or_else(|| "world".to_owned())
    };

    if key == "cooldown" || key.starts_with("cooldown_") {
        let world = resolve_world(key.strip_prefix("cooldown_"));
        let wparams = rt.bundle.resolve_world_params(&world, &[], None);
        let Some(u) = player else {
            return Some(fmt.zero_all.clone());
        };
        if env.has_permission(u, "wildrtp.bypass.cooldown") {
            return Some(fmt.zero_all.clone());
        }
        let status = storage
            .check_cooldown(
                u,
                &wparams.world,
                cd_cfg.enabled,
                wparams.cooldown_secs,
                cd_cfg.per_world,
                cd_cfg.lock_after,
                now_ms,
            )
            .unwrap_or(CooldownStatus::Ready);
        return Some(match status {
            CooldownStatus::Ready => fmt.zero_all.clone(),
            CooldownStatus::CoolingDown(secs) => format_duration(secs, fmt),
            CooldownStatus::Locked => fmt.infinite.clone(),
        });
    }

    if key == "cooldowntime" || key.starts_with("cooldowntime_") {
        let world = resolve_world(key.strip_prefix("cooldowntime_"));
        let wparams = rt.bundle.resolve_world_params(&world, &[], None);
        let secs = if cd_cfg.enabled {
            wparams.cooldown_secs
        } else {
            0
        };
        return Some(format_duration(secs, fmt));
    }

    if key == "price" || key.starts_with("price_") {
        let world = resolve_world(key.strip_prefix("price_"));
        let wparams = rt.bundle.resolve_world_params(&world, &[], None);
        return Some(format_price(wparams.price));
    }

    if key == "canrtp" || key.starts_with("canrtp_") {
        let world = resolve_world(key.strip_prefix("canrtp_"));
        return Some(eval_can_rtp(rt, storage, env, player, &world, now_ms, true, true, true, true));
    }

    if key == "canrtpcooldown" || key.starts_with("canrtpcooldown_") {
        let world = resolve_world(key.strip_prefix("canrtpcooldown_"));
        return Some(eval_can_rtp(rt, storage, env, player, &world, now_ms, false, true, false, false));
    }

    if key == "canrtpprice" || key.starts_with("canrtpprice_") {
        let world = resolve_world(key.strip_prefix("canrtpprice_"));
        return Some(eval_can_rtp(rt, storage, env, player, &world, now_ms, false, false, true, false));
    }

    if key == "canrtphunger" || key.starts_with("canrtphunger_") {
        let world = resolve_world(key.strip_prefix("canrtphunger_"));
        return Some(eval_can_rtp(rt, storage, env, player, &world, now_ms, false, false, false, true));
    }

    let _ = can;
    None
}

#[allow(clippy::too_many_arguments)]
fn eval_can_rtp(
    rt: &RuntimeSnapshot,
    storage: &RtpStorage,
    env: &dyn PlaceholderEnv,
    player: Option<Uuid>,
    world: &str,
    now_ms: i64,
    check_perm: bool,
    check_cooldown: bool,
    check_price: bool,
    check_hunger: bool,
) -> String {
    let can = &rt.bundle.placeholders.can_rtp;
    let Some(u) = player else {
        return can.no_permission.clone();
    };
    let wparams = rt.bundle.resolve_world_params(world, &[], None);

    if check_perm {
        let world_perm = format!("wildrtp.world.{}", wparams.world);
        let allowed = env.has_permission(u, "wildrtp.use")
            && (env.has_permission(u, "wildrtp.world.*") || env.has_permission(u, &world_perm))
            && rt.bundle.is_world_enabled(world);
        if !allowed {
            return can.no_permission.clone();
        }
    }

    if check_cooldown && !env.has_permission(u, "wildrtp.bypass.cooldown") {
        let cd_cfg = &rt.bundle.main.settings.cooldown;
        let status = storage
            .check_cooldown(
                u,
                &wparams.world,
                cd_cfg.enabled,
                wparams.cooldown_secs,
                cd_cfg.per_world,
                cd_cfg.lock_after,
                now_ms,
            )
            .unwrap_or(CooldownStatus::Ready);
        if !matches!(status, CooldownStatus::Ready) {
            return can.cooldown.clone();
        }
    }

    if check_price
        && wparams.price > 0.0
        && !env.has_permission(u, "wildrtp.bypass.economy")
        && !env.has_permission(u, "wildrtp.eco.bypass")
        && let Some(balance) = env.economy_balance(u)
        && balance < wparams.price
    {
        return can.price.clone();
    }

    if check_hunger
        && rt.bundle.economy.hunger_enabled
        && rt.bundle.economy.hunger_honches > 0
        && !env.has_permission(u, "wildrtp.bypass.hunger")
        && let Some(food) = env.food_level(u)
        && food < rt.bundle.economy.hunger_honches
    {
        return can.hunger.clone();
    }

    can.success.clone()
}

/// Formats a currency price cleanly without trailing `.0` when integral.
pub fn format_price(price: f64) -> String {
    if (price.fract()).abs() < 1e-6 {
        format!("{:.0}", price)
    } else {
        format!("{:.2}", price)
    }
}
