//! Safe-location evaluation, confirmation windows, warmup teleportation with movement
//! cancellation, and post-teleport command execution.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use abi_support::menu::PlayerKey;
use parking_lot::Mutex;
use soulshale_plugin::{
    BlockPos, Ctx, Location, Owner, Player, Uuid, Vec3, World, scheduler,
};

use super::PluginState;
use super::economy::{self, ChargeOutcome};
use super::model::{AccessDecision, AccessKind, Warp, evaluate_access, format_uuid};

/// Pending confirmation state for unsafe/paid warps or paid creation.
#[derive(Clone, Debug)]
struct PendingConfirm {
    key: String,
    expires_at: Instant,
}

/// Active warmup teleport tracked per player.
#[derive(Clone, Debug)]
pub struct PendingTeleport {
    /// Target warp ID.
    pub warp_id: i64,
    /// Snapshot of `warp.updated_at` at warmup start to detect mid-warmup edits.
    pub warp_updated_at: i64,
    /// Starting block coordinates for movement cancellation.
    pub origin_block: (i32, i32, i32),
    /// Scheduled task ID so it can be cancelled if the player moves or disconnects.
    pub task_id: Option<scheduler::TaskId>,
}

/// Tracks pending confirmations and in-flight teleport warmups.
#[derive(Debug, Default)]
pub struct TeleportManager {
    confirmations: Mutex<HashMap<PlayerKey, PendingConfirm>>,
    pending_teleports: Mutex<HashMap<PlayerKey, PendingTeleport>>,
}

impl TeleportManager {
    /// Creates an empty tracker.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Checks whether `player` already has a valid confirmation for `key`; if not, records one
    /// valid for `window_ms` and returns `false`.
    pub fn consume_or_arm_confirm(&self, player: Uuid, key: &str, window_ms: u64) -> bool {
        let now = Instant::now();
        let pk = PlayerKey::from(player);
        let mut map = self.confirmations.lock();
        if let Some(existing) = map.get(&pk)
            && existing.key == key
            && existing.expires_at > now
        {
            map.remove(&pk);
            return true;
        }
        map.insert(
            pk,
            PendingConfirm {
                key: key.to_owned(),
                expires_at: now + Duration::from_millis(window_ms.max(1000)),
            },
        );
        false
    }

    /// Cancels any active teleport warmup for `player`. Returns `true` if one was active.
    pub fn cancel_teleport(&self, player: Uuid) -> bool {
        let pk = PlayerKey::from(player);
        if let Some(pending) = self.pending_teleports.lock().remove(&pk) {
            if let Some(task) = pending.task_id {
                let _ = task.cancel();
            }
            true
        } else {
            false
        }
    }

    /// Checks if a player moved to a different block during warmup; cancels teleport if so.
    pub fn check_movement(&self, player: Uuid, new_pos: Vec3) -> bool {
        let pk = PlayerKey::from(player);
        let bx = new_pos.x.floor() as i32;
        let by = new_pos.y.floor() as i32;
        let bz = new_pos.z.floor() as i32;

        let moved = {
            let map = self.pending_teleports.lock();
            map.get(&pk)
                .is_some_and(|p| p.origin_block != (bx, by, bz))
        };
        if moved {
            self.cancel_teleport(player)
        } else {
            false
        }
    }

    /// Clears all state for a disconnecting player.
    pub fn clear_player(&self, player: Uuid) {
        let pk = PlayerKey::from(player);
        self.confirmations.lock().remove(&pk);
        self.cancel_teleport(player);
    }

    /// Cancels all in-flight teleports on plugin disable.
    pub fn cancel_all(&self) {
        let entries: Vec<_> = self.pending_teleports.lock().drain().collect();
        for (_, p) in entries {
            if let Some(task) = p.task_id {
                let _ = task.cancel();
            }
        }
        self.confirmations.lock().clear();
    }
}

/// Evaluates block safety given the namespaced block ids at `(below, feet, head)` and whether
/// there is solid ground within 4 blocks underneath.
#[must_use]
pub fn is_block_triple_safe(
    below: &str,
    feet: &str,
    head: &str,
    has_ground_within_4: bool,
) -> bool {
    if is_hazardous_block(below) || is_hazardous_block(feet) || is_hazardous_block(head) {
        return false;
    }
    if is_suffocating_block(feet) || is_suffocating_block(head) {
        return false;
    }
    if is_air_like(below) && !has_ground_within_4 {
        return false;
    }
    true
}

/// Returns `true` if a block key is a known hazard (lava, fire, magma, cactus, wither rose, etc.).
#[must_use]
pub fn is_hazardous_block(block_id: &str) -> bool {
    let id = block_id
        .trim()
        .strip_prefix("minecraft:")
        .unwrap_or(block_id.trim())
        .to_ascii_lowercase();
    matches!(
        id.as_str(),
        "lava"
            | "fire"
            | "soul_fire"
            | "magma_block"
            | "cactus"
            | "sweet_berry_bush"
            | "wither_rose"
            | "powder_snow"
            | "pointed_dripstone"
            | "campfire"
            | "soul_campfire"
            | "void_air"
    )
}

/// Returns `true` if a block is passable (air, carpet, signs, flowers, water, etc.).
#[must_use]
pub fn is_air_like(block_id: &str) -> bool {
    let id = block_id
        .trim()
        .strip_prefix("minecraft:")
        .unwrap_or(block_id.trim())
        .to_ascii_lowercase();
    id.is_empty()
        || id == "air"
        || id == "cave_air"
        || id == "void_air"
        || id == "water"
        || id.ends_with("_carpet")
        || id.ends_with("_sign")
        || id.ends_with("_wall_sign")
        || id.ends_with("_banner")
        || id.ends_with("_button")
        || id.ends_with("_pressure_plate")
        || id.ends_with("_torch")
        || matches!(
            id.as_str(),
            "torch"
                | "soul_torch"
                | "redstone_torch"
                | "short_grass"
                | "tall_grass"
                | "fern"
                | "snow"
                | "rail"
                | "powered_rail"
                | "detector_rail"
                | "activator_rail"
                | "lever"
                | "redstone_wire"
                | "tripwire"
                | "string"
                | "cobweb"
                | "ladder"
                | "vine"
        )
}

/// Returns `true` if standing inside this block would suffocate the player.
#[must_use]
pub fn is_suffocating_block(block_id: &str) -> bool {
    !is_air_like(block_id)
}

/// Inspects the destination blocks on the destination world's owner to determine safety.
/// Returns `true` if safe (or if chunk is unloaded/unreadable, falls back to safe).
fn inspect_world_safety(ctx: &Ctx<'_>, world: World, x: f64, y: f64, z: f64) -> bool {
    let bx = x.floor() as i32;
    let by = y.floor() as i32;
    let bz = z.floor() as i32;
    let wm = ctx.world(world.0);

    let block_key = |dy: i32| -> Option<String> {
        let state = wm.block(BlockPos { x: bx, y: by + dy, z: bz }).ok()?;
        let key = state.kind().ok()?;
        key.name().ok()
    };

    let (Some(below), Some(feet), Some(head)) = (block_key(-1), block_key(0), block_key(1)) else {
        // Chunk not loaded yet; cannot prove unsafe.
        return true;
    };

    let mut has_ground = !is_air_like(&below) && !is_hazardous_block(&below);
    if !has_ground {
        for drop_dy in 2..=4 {
            if let Some(b) = block_key(-drop_dy) {
                if is_hazardous_block(&b) {
                    return false;
                }
                if !is_air_like(&b) {
                    has_ground = true;
                    break;
                }
            }
        }
    }

    is_block_triple_safe(&below, &feet, &head, has_ground)
}

/// Initiates teleportation of `player` to `warp` (access check, paid/unsafe confirmation,
/// delay warmup with movement cancellation, charging, visit tracking, and teleport commands).
pub fn initiate_teleport(state: &Arc<PluginState>, ctx: &Ctx<'_>, player: Uuid, warp: &Warp) {
    let bundle = state.bundle.read().clone();
    let p_handle = Player::new(player);
    let p_uuid_str = format_uuid(player);

    // 1. Access control check
    let bypass_access = p_handle
        .has_permission("adminsuite.playerwarps.bypass-access")
        .unwrap_or(false)
        || p_handle
            .has_permission("adminsuite.playerwarps.admin")
            .unwrap_or(false);
    let is_wl = state
        .storage
        .has_access(warp.id, &p_uuid_str, AccessKind::Whitelist)
        .unwrap_or(false);
    let is_bl = state
        .storage
        .has_access(warp.id, &p_uuid_str, AccessKind::Blacklist)
        .unwrap_or(false);

    match evaluate_access(warp, &p_uuid_str, bypass_access, is_wl, is_bl) {
        AccessDecision::Allowed => {}
        AccessDecision::Blacklisted => {
            let _ = p_handle.send(
                bundle.prefixed(&bundle.lang.get("errors.blacklisted", &[("warp", &warp.name)])),
            );
            return;
        }
        AccessDecision::NotWhitelisted => {
            let _ = p_handle.send(
                bundle.prefixed(&bundle.lang.get("errors.whitelisted", &[("warp", &warp.name)])),
            );
            return;
        }
        AccessDecision::Private => {
            let _ = p_handle.send(
                bundle.prefixed(&bundle.lang.get("errors.private", &[("warp", &warp.name)])),
            );
            return;
        }
    }

    // 2. Destination world check
    let Ok(dest_world) = World::find(&warp.world) else {
        let _ = p_handle.send(bundle.prefixed(&bundle.lang.get("errors.invalid-world", &[])));
        return;
    };

    // 3. Paid check & confirmation (owner teleports free)
    let is_owner = warp.owner_uuid.eq_ignore_ascii_case(&p_uuid_str);
    let must_pay = !is_owner && warp.teleport_price > 0.0;
    if must_pay {
        if !economy::has_balance(
            Some(ctx),
            &bundle.currencies,
            player,
            &warp.currency,
            warp.teleport_price,
        ) {
            let _ = p_handle
                .send(bundle.prefixed(&bundle.lang.get("errors.not-enough-balance", &[])));
            return;
        }
        let key = format!("paid:{}:{}", warp.id, warp.updated_at);
        if !state
            .teleports
            .consume_or_arm_confirm(player, &key, bundle.config.confirmation_ms)
        {
            let price_str = bundle.format_price(warp.teleport_price, &warp.currency);
            let _ = p_handle.send(bundle.prefixed(&bundle.lang.get(
                "confirm.paid",
                &[("warp", &warp.name), ("price", &price_str)],
            )));
            return;
        }
    }

    // 4. Safe-location check (on same world immediately; cross-world scheduled cleanly)
    let same_world = p_handle
        .info()
        .is_ok_and(|info| info.world.index == dest_world.0.index && info.world.generation == dest_world.0.generation);
    if bundle.config.check_unsafe_warps && same_world {
        let safe = inspect_world_safety(ctx, dest_world, warp.x, warp.y, warp.z);
        if !safe {
            let key = format!("unsafe:{}:{}", warp.id, warp.updated_at);
            if !state
                .teleports
                .consume_or_arm_confirm(player, &key, bundle.config.confirmation_ms)
            {
                let _ = p_handle.send(
                    bundle.prefixed(&bundle.lang.get("confirm.unsafe", &[("warp", &warp.name)])),
                );
                return;
            }
        }
    }

    // 5. Warmup delay check
    let delay_secs = if p_handle
        .has_permission("adminsuite.playerwarps.delay-bypass")
        .unwrap_or(false)
        || p_handle
            .has_permission("adminsuite.playerwarps.admin")
            .unwrap_or(false)
    {
        0
    } else {
        bundle.config.teleport_delay_seconds
    };

    // Cancel any prior warmup before starting a new one.
    state.teleports.cancel_teleport(player);

    if delay_secs == 0 {
        finish_teleport(state, Some(ctx), player, warp.id, warp.updated_at);
        return;
    }

    let origin_block = p_handle
        .position()
        .map(|p| {
            (
                p.pos.x.floor() as i32,
                p.pos.y.floor() as i32,
                p.pos.z.floor() as i32,
            )
        })
        .unwrap_or((0, 0, 0));

    let _ = p_handle.send(bundle.prefixed(&bundle.lang.get(
        "teleport.in",
        &[("seconds", &delay_secs.to_string())],
    )));

    let st = Arc::clone(state);
    let warp_id = warp.id;
    let warp_updated_at = warp.updated_at;
    let delay_ticks = delay_secs.saturating_mul(20);
    let task_id = scheduler::run_on(Owner::of_entity(player), delay_ticks, move |delayed_ctx| {
        // Verify this warmup wasn't cancelled.
        let active = st
            .teleports
            .pending_teleports
            .lock()
            .remove(&PlayerKey::from(player));
        if let Some(pending) = active
            && pending.warp_id == warp_id
        {
            finish_teleport(&st, Some(delayed_ctx), player, warp_id, warp_updated_at);
        }
        Ok(())
    })
    .ok();

    state.teleports.pending_teleports.lock().insert(
        PlayerKey::from(player),
        PendingTeleport {
            warp_id,
            warp_updated_at,
            origin_block,
            task_id,
        },
    );
}

fn finish_teleport(
    state: &Arc<PluginState>,
    ctx: Option<&Ctx<'_>>,
    player: Uuid,
    warp_id: i64,
    expected_updated_at: i64,
) {
    let bundle = state.bundle.read().clone();
    let p_handle = Player::new(player);
    let p_uuid_str = format_uuid(player);

    let Ok(Some(view)) = state.storage.get_warp_view_by_id(warp_id) else {
        let _ = p_handle.send(bundle.prefixed(&bundle.lang.get("errors.not-found", &[("warp", "")])));
        return;
    };
    let warp = &view.warp;
    if warp.updated_at != expected_updated_at {
        let _ = p_handle.send(bundle.prefixed(&bundle.lang.get("errors.warp-changed", &[])));
        return;
    }

    let Ok(dest_world) = World::find(&warp.world) else {
        let _ = p_handle.send(bundle.prefixed(&bundle.lang.get("errors.invalid-world", &[])));
        return;
    };

    let is_owner = warp.owner_uuid.eq_ignore_ascii_case(&p_uuid_str);
    let mut charged_amount = 0.0;
    if !is_owner && warp.teleport_price > 0.0 {
        match economy::withdraw(
            ctx,
            &bundle.currencies,
            player,
            &warp.currency,
            warp.teleport_price,
        ) {
            ChargeOutcome::Ok => {
                charged_amount = warp.teleport_price;
                let price_str = bundle.format_price(warp.teleport_price, &warp.currency);
                let _ = p_handle.send(
                    bundle.prefixed(&bundle.lang.get("money.take", &[("price", &price_str)])),
                );
            }
            ChargeOutcome::InsufficientFunds | ChargeOutcome::Unavailable => {
                let _ = p_handle
                    .send(bundle.prefixed(&bundle.lang.get("errors.not-enough-balance", &[])));
                return;
            }
        }
    }

    let target = Location {
        world: dest_world.0,
        pos: Vec3 {
            x: warp.x,
            y: warp.y,
            z: warp.z,
        },
        yaw: warp.yaw,
        pitch: warp.pitch,
    };

    if p_handle.move_to(&target).is_err() {
        // Refund if move failed.
        if charged_amount > 0.0 {
            let name = p_handle.name().unwrap_or_default();
            let _ = economy::deposit(&bundle.currencies, player, &name, &warp.currency, charged_amount);
        }
        let _ = p_handle.send(bundle.prefixed(&bundle.lang.get("errors.invalid-world", &[])));
        return;
    }

    let _ = state.storage.record_visit(warp.id, &p_uuid_str, charged_amount);
    let _ = p_handle.send(
        bundle.prefixed(&bundle.lang.get("teleport.success", &[("warp", &warp.name)])),
    );

    if !bundle.config.teleport_commands.is_empty() {
        let player_name = p_handle.name().unwrap_or_default();
        for cmd_tpl in &bundle.config.teleport_commands {
            let resolved = bundle
                .apply_warp_placeholders(cmd_tpl, &view, None)
                .replace("%player%", &player_name);
            let trimmed = resolved.trim().trim_start_matches('/');
            if !trimmed.is_empty() {
                let _ = soulshale_plugin::run_console(trimmed);
            }
        }
    }
}
