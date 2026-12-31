//! Live RTP execution engine: warmup tracking, chunk-based safe spot search, background Queue
//! pre-warming, Vault economy charging, hunger cost, invincibility, sounds, titles, particles,
//! potions, protection checks, and `wildrtp.v1` listener fan-out.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use abi_support::ffi::{uuid_from_bytes, uuid_to_bytes};
use dashmap::DashMap;
use parking_lot::RwLock;
use rand::SeedableRng;
use rand::rngs::StdRng;
use soulshale_abi::entities::effect_flag;
use soulshale_abi::events::interact;
use soulshale_abi::players::sound_source;
use soulshale_abi::worlds::WorldInfo;
use soulshale_plugin::prelude::*;
use soulshale_plugin::scheduler::TaskId;
use soulshale_plugin::services::{self, Action as ProtAction, Economy};
use uuid::Uuid as StdUuid;

use crate::addons::{AddonEngine, RtpEventData, consume_magic_stick_in_hand};
use crate::addons::storage::StoredLocation;
use crate::config::{EffectsConfig, ParticleShape, ResolvedWorldParams, RtpWorldType};
use crate::locale::{LocaleRegistry, format_duration, substitute};
use crate::placeholders::format_price;
use crate::sampler::{
    BlacklistMatcher, EffectiveBounds, WorldBorderBounds, biome_matches, find_safe_y,
    normalize_particle_id, normalize_sound_id, sample_xz,
};
use crate::service::RtpServiceState;
use crate::storage::{CooldownStatus, RtpStorage, append_rtp_log, now_epoch_ms};
use crate::{RuntimeSnapshot, WildRtp};

const QUEUE_BASE_TARGET_PER_WORLD: i64 = 4;
const QUEUE_MAX_TARGET_PER_WORLD: i64 = 24;
const QUEUE_REFILL_PERIOD_TICKS: u64 = 20 * 15; // Every 15 seconds.

/// Active warmup task state for a player waiting for their RTP delay timer.
#[derive(Clone, Debug)]
pub struct PendingWarmup {
    /// Target resolved RTP parameters.
    pub target_world: String,
    /// Optional biome filter list.
    pub biomes: Vec<String>,
    /// Optional named location from `locations.yml`.
    pub location_name: Option<String>,
    /// Origin world handle when warmup began.
    pub origin_world: WorldHandle,
    /// Origin XYZ position when warmup began.
    pub origin_pos: Vec3,
    /// Bypass cooldown enforcement.
    pub bypass_cooldown: bool,
    /// Bypass economy & hunger cost.
    pub bypass_cost: bool,
    /// Optional admin/console initiator to notify on completion.
    pub initiator: Option<StdUuid>,
    /// Optional hand slot holding a Magic RTP Stick to consume ONLY after teleport succeeds.
    pub consume_stick_hand: Option<u32>,
    /// Whether party members should be scattered around the leader's landing spot.
    pub include_party: bool,
    /// Scheduled task handle so it can be cancelled if player moves/disconnects.
    pub task_id: Option<TaskId>,
}

/// Request descriptor passed to [`start_rtp`].
#[derive(Clone, Debug)]
pub struct RtpRequest {
    /// Player being randomly teleported.
    pub player: StdUuid,
    /// Target world name (empty or `None` uses player's current world).
    pub target_world: Option<String>,
    /// Optional biome filter list (normalized names).
    pub biomes: Vec<String>,
    /// Optional named location from `locations.yml`.
    pub location_name: Option<String>,
    /// Bypass cooldown check.
    pub bypass_cooldown: bool,
    /// Bypass warmup delay timer.
    pub bypass_delay: bool,
    /// Bypass economy charge and hunger check.
    pub bypass_cost: bool,
    /// Optional admin player who invoked `/rtp player <target>`.
    pub initiator: Option<StdUuid>,
    /// Optional hand slot holding a Magic RTP Stick to consume ONLY after teleport succeeds.
    pub consume_stick_hand: Option<u32>,
    /// Whether to bring party members along with the leader.
    pub include_party: bool,
}

/// Concurrent tracker for in-flight warmups, chunk searches, invincibility windows, and player metadata.
#[derive(Debug, Default)]
pub struct ActiveRtpManager {
    warmups: DashMap<StdUuid, PendingWarmup>,
    searching: DashMap<StdUuid, ()>,
    invincible_until_ms: DashMap<StdUuid, i64>,
    last_world: DashMap<StdUuid, String>,
    last_food: DashMap<StdUuid, i64>,
    first_seen_uuids: DashMap<StdUuid, ()>,
    queue_refill_busy: AtomicBool,
}

impl ActiveRtpManager {
    /// Creates an empty tracker.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the player's latest known world name.
    pub fn remember_world(&self, uuid: StdUuid, world: String) {
        self.last_world.insert(uuid, world);
    }

    /// Returns the player's last known world name.
    pub fn last_known_world(&self, uuid: StdUuid) -> Option<String> {
        self.last_world.get(&uuid).map(|w| w.clone())
    }

    /// Records the player's latest known food level (`0..=20`).
    pub fn remember_food(&self, uuid: StdUuid, food: i64) {
        self.last_food.insert(uuid, food);
    }

    /// Returns the player's last known food level.
    pub fn last_known_food(&self, uuid: StdUuid) -> Option<i64> {
        self.last_food.get(&uuid).map(|v| *v)
    }

    /// Returns `true` if the player already has a warmup or chunk search in flight.
    pub fn is_busy(&self, uuid: StdUuid) -> bool {
        self.warmups.contains_key(&uuid) || self.searching.contains_key(&uuid)
    }

    /// Returns `true` if the player is inside their post-RTP invincibility window.
    pub fn is_invincible(&self, uuid: StdUuid, now_ms: i64) -> bool {
        if let Some(entry) = self.invincible_until_ms.get(&uuid) {
            if now_ms < *entry {
                return true;
            }
            drop(entry);
            self.invincible_until_ms.remove(&uuid);
        }
        false
    }

    /// Grants temporary post-RTP invincibility.
    pub fn set_invincible(&self, uuid: StdUuid, seconds: u64, now_ms: i64) {
        if seconds == 0 {
            return;
        }
        let until = now_ms.saturating_add(i64::try_from(seconds).unwrap_or(5).saturating_mul(1000));
        self.invincible_until_ms.insert(uuid, until);
    }

    /// Cancels an active warmup if present, returning its state.
    pub fn cancel_warmup(&self, uuid: StdUuid) -> Option<PendingWarmup> {
        let (_, warmup) = self.warmups.remove(&uuid)?;
        if let Some(task_id) = warmup.task_id {
            let _ = task_id.cancel();
        }
        Some(warmup)
    }

    /// Clears all transient state for a disconnecting player.
    pub fn remove_player(&self, uuid: StdUuid) {
        self.cancel_warmup(uuid);
        self.searching.remove(&uuid);
        self.invincible_until_ms.remove(&uuid);
        self.last_world.remove(&uuid);
        self.last_food.remove(&uuid);
        self.first_seen_uuids.remove(&uuid);
    }

    /// Cancels all active warmups and clears all tracked player state (called on plugin disable).
    pub fn clear_all(&self) {
        let warmups: Vec<_> = self.warmups.iter().map(|e| *e.key()).collect();
        for uuid in warmups {
            self.cancel_warmup(uuid);
        }
        self.searching.clear();
        self.invincible_until_ms.clear();
        self.last_world.clear();
        self.last_food.clear();
        self.first_seen_uuids.clear();
    }

    /// Marks whether this UUID has been seen before (for `RtpOnFirstJoin`).
    pub fn mark_seen(&self, uuid: StdUuid) -> bool {
        self.first_seen_uuids.insert(uuid, ()).is_none()
    }
}

/// Checks if a movement delta is large enough to cancel warmup (ignores head rotation and micro-jitter).
pub fn moved_beyond_threshold(a: Vec3, b: Vec3) -> bool {
    let dx = a.x - b.x;
    let dy = a.y - b.y;
    let dz = a.z - b.z;
    (dx * dx + dy * dy + dz * dz) > 0.15
}

/// Resolves a `WorldHandle`'s folder/dimension name into a short BetterRTP world key (e.g. `world`).
pub fn world_name(world: World) -> String {
    let mut name = String::new();
    let _ = world.info(|info: &WorldInfo| {
        // SAFETY: `info` is borrowed from the host for the duration of this closure.
        let dim = unsafe { info.dimension.to_str().unwrap_or_default() };
        // SAFETY: `info` is borrowed from the host for the duration of this closure.
        let folder = unsafe { info.folder.to_str().unwrap_or_default() };
        name = match dim {
            "minecraft:overworld" => {
                if folder.is_empty() {
                    "world".to_owned()
                } else {
                    folder.to_owned()
                }
            }
            "minecraft:the_nether" => {
                if folder.is_empty() {
                    "world_nether".to_owned()
                } else if folder.ends_with("_nether") {
                    folder.to_owned()
                } else {
                    format!("{folder}_nether")
                }
            }
            "minecraft:the_end" => {
                if folder.is_empty() {
                    "world_the_end".to_owned()
                } else if folder.ends_with("_the_end") {
                    folder.to_owned()
                } else {
                    format!("{folder}_the_end")
                }
            }
            other => {
                if let Some(stripped) = other.strip_prefix("minecraft:") {
                    stripped.to_owned()
                } else {
                    other.to_owned()
                }
            }
        };
    });
    if name.is_empty() {
        "world".to_owned()
    } else {
        name
    }
}

/// Registers lifecycle event handlers (join, leave, move cancel, damage cancel/invincibility, respawn, signs).
pub fn register_handlers(load: &mut Load<WildRtp, soulshale_plugin::Concurrent>) -> Result<()> {
    load.on::<event::PlayerJoin>()
        .priority(Priority::MONITOR)
        .handle(|plugin, ctx, ev| {
            let raw_uuid = ev.player();
            let uuid = StdUuid::from_bytes(uuid_to_bytes(raw_uuid));
            let wname = world_name(World(ev.world()));
            plugin.active().remember_world(uuid, wname);
            if let Ok(food) = ctx.player(raw_uuid).food() {
                plugin.active().remember_food(uuid, food);
            }
            let first_seen = plugin.active().mark_seen(uuid);
            let rt = plugin.runtime();
            if first_seen
                && rt.bundle.main.settings.rtp_on_first_join.enabled
                && plugin.storage().get_player_rtp_count(uuid).unwrap_or(0) == 0
            {
                let target = rt.bundle.main.settings.rtp_on_first_join.world.clone();
                let req = RtpRequest {
                    player: uuid,
                    target_world: Some(target),
                    biomes: Vec::new(),
                    location_name: None,
                    bypass_cooldown: true,
                    bypass_delay: true,
                    bypass_cost: true,
                    initiator: None,
                    consume_stick_hand: None,
                    include_party: false,
                };
                start_rtp_detached(
                    plugin.runtime_handle(),
                    Arc::clone(plugin.storage()),
                    Arc::clone(plugin.active()),
                    Arc::clone(plugin.service_state()),
                    Arc::clone(plugin.addons()),
                    req,
                );
            }
            Ok(())
        })?;

    load.on::<event::PlayerLeave>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            let raw_uuid = ev.player();
            let uuid = StdUuid::from_bytes(uuid_to_bytes(raw_uuid));
            plugin.active().remove_player(uuid);
            plugin.gui().remove(raw_uuid);
            Ok(())
        })?;

    // `/rtp gui` safe click/drag/close handlers (exact menu_type + skip_own).
    load.on::<event::InventoryClick>()
        .priority(Priority::HIGH)
        .handle(|plugin, _ctx, ev| {
            plugin.gui().on_click(plugin, ev);
            Ok(())
        })?;
    load.on::<event::InventoryDrag>()
        .priority(Priority::HIGH)
        .handle(|plugin, _ctx, ev| {
            plugin.gui().on_drag(ev);
            Ok(())
        })?;
    load.on::<event::InventoryClose>()
        .skip_own()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            plugin.gui().on_close(ev);
            Ok(())
        })?;

    load.on::<event::PlayerChangeWorld>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            let uuid = StdUuid::from_bytes(uuid_to_bytes(ev.player()));
            let wname = world_name(World(ev.to().world));
            plugin.active().remember_world(uuid, wname);
            Ok(())
        })?;

    // Cancel warmup on movement when CancelOnMove is enabled.
    load.on::<event::PlayerMove>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let raw_uuid = ev.player();
            let uuid = StdUuid::from_bytes(uuid_to_bytes(raw_uuid));
            let rt = plugin.runtime();
            if !rt.bundle.main.settings.delay.cancel_on_move {
                return Ok(());
            }
            let should_cancel = plugin
                .active()
                .warmups
                .get(&uuid)
                .is_some_and(|w| moved_beyond_threshold(w.origin_pos, ev.to().pos));
            if should_cancel && plugin.active().cancel_warmup(uuid).is_some() {
                let player = Player::new(raw_uuid);
                send_cancelled_feedback(player, &rt.locale, &rt.bundle.effects);
            }
            Ok(())
        })?;

    // Cancel warmup on taking damage; block damage during post-RTP invincibility window.
    load.on::<event::EntityDamage>()
        .priority(Priority::LOW)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let raw_uuid = ev.entity();
            let uuid = StdUuid::from_bytes(uuid_to_bytes(raw_uuid));
            let now = now_epoch_ms();
            if plugin.active().is_invincible(uuid, now) {
                ev.cancel();
                return Ok(());
            }
            if plugin.active().cancel_warmup(uuid).is_some() {
                let rt = plugin.runtime();
                let player = Player::new(raw_uuid);
                send_cancelled_feedback(player, &rt.locale, &rt.bundle.effects);
            }
            Ok(())
        })?;

    // RTP on death/respawn if configured for that world.
    load.on::<event::PlayerRespawn>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            let uuid = StdUuid::from_bytes(uuid_to_bytes(ev.player()));
            let wname = world_name(World(ev.to().world));
            plugin.active().remember_world(uuid, wname.clone());
            let rt = plugin.runtime();
            let params = rt.bundle.resolve_world_params(&wname, &[], None);
            if params.rtp_on_death {
                let req = RtpRequest {
                    player: uuid,
                    target_world: Some(params.world),
                    biomes: Vec::new(),
                    location_name: None,
                    bypass_cooldown: true,
                    bypass_delay: true,
                    bypass_cost: true,
                    initiator: None,
                    consume_stick_hand: None,
                    include_party: false,
                };
                start_rtp_detached(
                    plugin.runtime_handle(),
                    Arc::clone(plugin.storage()),
                    Arc::clone(plugin.active()),
                    Arc::clone(plugin.service_state()),
                    Arc::clone(plugin.addons()),
                    req,
                );
            }
            Ok(())
        })?;

    // Track food level updates for hunger cost and %betterrtp_canrtphunger%.
    load.on::<event::PlayerFoodLevelChange>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            let uuid = StdUuid::from_bytes(uuid_to_bytes(ev.player()));
            plugin.active().remember_food(uuid, i64::from(ev.food_level()));
            Ok(())
        })?;

    // Optional RTP sign click support when signs.yml has Settings.Enabled: true.
    load.on::<event::PlayerInteract>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, ctx, ev| {
            if ev.action() != interact::USE_ON_BLOCK {
                return Ok(());
            }
            let rt = plugin.runtime();
            if !rt.bundle.signs.enabled {
                return Ok(());
            }
            let pos = ev.pos();
            let Ok(snbt) = ctx.world(ev.world()).block_entity(pos) else {
                return Ok(());
            };
            if !snbt.contains(&rt.bundle.signs.title) {
                return Ok(());
            }
            ev.cancel();
            let uuid = StdUuid::from_bytes(uuid_to_bytes(ev.player()));
            let player = Player::new(ev.player());
            let bypass_cd = player.has_permission("wildrtp.bypass.cooldown").unwrap_or(false);
            let bypass_delay = player.has_permission("wildrtp.bypass.delay").unwrap_or(false);
            let bypass_cost = player.has_permission("wildrtp.bypass.economy").unwrap_or(false)
                || player.has_permission("wildrtp.eco.bypass").unwrap_or(false);
            let req = RtpRequest {
                player: uuid,
                target_world: None,
                biomes: Vec::new(),
                location_name: None,
                bypass_cooldown: bypass_cd,
                bypass_delay,
                bypass_cost,
                initiator: None,
                consume_stick_hand: None,
                include_party: true,
            };
            start_rtp_detached(
                plugin.runtime_handle(),
                Arc::clone(plugin.storage()),
                Arc::clone(plugin.active()),
                Arc::clone(plugin.service_state()),
                Arc::clone(plugin.addons()),
                req,
            );
            Ok(())
        })?;

    Ok(())
}

/// Starts the periodic background pre-warm queue refiller.
pub fn start_queue_refiller(plugin: &WildRtp) -> Result<TaskId> {
    let runtime = plugin.runtime_handle();
    let storage = Arc::clone(plugin.storage());
    let active = Arc::clone(plugin.active());

    scheduler::every(Owner::Background, 20 * 5, QUEUE_REFILL_PERIOD_TICKS, move |_ctx| {
        let rt = runtime.read().clone();
        if !rt.bundle.main.settings.queue_enabled {
            return Ok(());
        }
        if active
            .queue_refill_busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Ok(());
        }
        refill_queue_once(&rt, &storage);
        active.queue_refill_busy.store(false, Ordering::Release);
        Ok(())
    })
}

fn refill_queue_once(rt: &RuntimeSnapshot, storage: &Arc<RtpStorage>) {
    let Ok(worlds) = World::all() else {
        return;
    };
    let online_players = Player::online().unwrap_or_default();
    let mut rng = StdRng::from_os_rng();
    for world in worlds {
        let wname = world_name(world);
        if !rt.bundle.is_world_enabled(&wname) {
            continue;
        }
        // Dynamic queue target scales with online population in each world (4..=24).
        let pop = online_players
            .iter()
            .filter(|p| p.position().ok().is_some_and(|pos| pos.world == world.0))
            .count() as i64;
        let target = (QUEUE_BASE_TARGET_PER_WORLD + pop.saturating_mul(2))
            .min(QUEUE_MAX_TARGET_PER_WORLD);
        let current = storage.queue_count(Some(&wname)).unwrap_or(target);
        if current >= target {
            continue;
        }
        let params = rt.bundle.resolve_world_params(&wname, &[], None);
        let bounds = EffectiveBounds::from_params(&params, None, -64, 320);
        let (x, z) = sample_xz(bounds, &mut rng);
        let chunk_x = x.div_euclid(16);
        let chunk_z = z.div_euclid(16);
        let blacklist = BlacklistMatcher::new(&rt.bundle.main.blacklisted_blocks);
        let storage_cl = Arc::clone(storage);
        let _ = world.request_chunk(chunk_x, chunk_z, false, move |ctx| {
            let wm = ctx.world(world.0);
            let mut min_y = bounds.min_y;
            let mut max_y = bounds.max_y;
            let _ = world.info(|info| {
                min_y = min_y.max(info.min_y);
                max_y = max_y.min(info.min_y + i32::try_from(info.height).unwrap_or(384));
            });
            let safe_y = find_safe_y(bounds.world_type, min_y, max_y, &blacklist, |y| {
                wm.block(BlockPos { x, y, z })
                    .ok()
                    .and_then(|bs| bs.kind().ok())
                    .and_then(|k| k.name().ok())
            });
            if let Some(y) = safe_y {
                let biome = wm
                    .biome(BlockPos { x, y, z })
                    .ok()
                    .and_then(|k| k.name().ok())
                    .unwrap_or_default();
                let _ = storage_cl.enqueue_location_with_biome(&wname, x, z, &biome, now_epoch_ms());
                let _ = storage_cl.save_chunk_data(
                    &wname,
                    i64::from(chunk_x),
                    i64::from(chunk_z),
                    &biome,
                    y,
                );
            }
            Ok(())
        });
    }
}

/// Validates and starts an RTP workflow for a player from any thread (command, sign, GUI, MagicStick, or C-ABI).
pub fn start_rtp_detached(
    runtime: Arc<RwLock<Arc<RuntimeSnapshot>>>,
    storage: Arc<RtpStorage>,
    active: Arc<ActiveRtpManager>,
    service_state: Arc<RtpServiceState>,
    addons: Arc<AddonEngine>,
    req: RtpRequest,
) -> bool {
    let raw_uuid = uuid_from_bytes(*req.player.as_bytes());
    let player = Player::new(raw_uuid);
    let rt = runtime.read().clone();

    if active.is_busy(req.player) {
        let _ = player.send(rt.locale.prefixed_text("Messages.Already", &[]));
        if let Some(init) = req.initiator {
            let init_p = Player::new(uuid_from_bytes(*init.as_bytes()));
            let _ = init_p.send(rt.locale.prefixed_text("Messages.Already", &[]));
        }
        return false;
    }

    let Ok(pos) = player.position() else {
        return false;
    };
    let origin_world_handle = pos.world;
    let origin_world_name = world_name(World(origin_world_handle));
    active.remember_world(req.player, origin_world_name.clone());

    let requested_world = req
        .target_world
        .clone()
        .unwrap_or_else(|| origin_world_name.clone());

    if let Some(ref loc_name) = req.location_name
        && rt.bundle.find_location(loc_name).is_none()
    {
        let _ = player.send(rt.locale.prefixed_text(
            "Messages.Invalid",
            &[("command", "rtp")],
        ));
        return false;
    }

    let params = rt
        .bundle
        .resolve_world_params(&requested_world, &[], req.location_name.as_deref());

    // Enforce DisabledWorlds unless bypassed via override.
    if req.location_name.is_none() && !rt.bundle.is_world_enabled(&requested_world) {
        let _ = player.send(rt.locale.prefixed_text(
            "Messages.DisabledWorld",
            &[("world", &requested_world)],
        ));
        return false;
    }

    // Verify target world exists/is loaded (fall back to origin world name if an Override alias
    // such as `world -> Overworld` points to a missing folder while `origin_world_name` exists).
    let target_world = match find_world_by_name(&params.world) {
        Ok(w) => w,
        Err(_) if !params.world.eq_ignore_ascii_case(&requested_world) => {
            match find_world_by_name(&requested_world) {
                Ok(w) => w,
                Err(_) => {
                    let _ = player.send(rt.locale.prefixed_text(
                        "Messages.NotExist",
                        &[("world", &params.world)],
                    ));
                    return false;
                }
            }
        }
        Err(_) => {
            let _ = player.send(rt.locale.prefixed_text(
                "Messages.NotExist",
                &[("world", &params.world)],
            ));
            return false;
        }
    };

    // Enforce cooldown & lock-after.
    if !req.bypass_cooldown {
        let cd_cfg = &rt.bundle.main.settings.cooldown;
        match storage.check_cooldown(
            req.player,
            &params.world,
            cd_cfg.enabled,
            params.cooldown_secs,
            cd_cfg.per_world,
            cd_cfg.lock_after,
            now_epoch_ms(),
        ) {
            Ok(CooldownStatus::Locked) => {
                let _ = player.send(rt.locale.prefixed_text("Messages.Locked", &[]));
                return false;
            }
            Ok(CooldownStatus::CoolingDown(secs)) => {
                let time_str = format_duration(secs, &rt.bundle.placeholders.time_format);
                let _ = player.send(rt.locale.prefixed_text(
                    "Messages.Cooldown",
                    &[("time", &time_str)],
                ));
                return false;
            }
            _ => {}
        }
    }

    // Enforce economy balance check (with graceful fallback when no Economy provider exists).
    if !req.bypass_cost && params.price > 0.0 && Economy::available() {
        let bal = Economy::balance(raw_uuid, "").unwrap_or(0.0);
        if bal < params.price {
            let price_str = format_price(params.price);
            let _ = player.send(rt.locale.prefixed_text(
                "Messages.Failed.Price",
                &[("price", &price_str)],
            ));
            return false;
        }
    }

    // Enforce hunger check if enabled.
    if !req.bypass_cost
        && rt.bundle.economy.hunger_enabled
        && rt.bundle.economy.hunger_honches > 0
        && let Some(food) = active.last_known_food(req.player)
        && food < rt.bundle.economy.hunger_honches
    {
        let _ = player.send(rt.locale.prefixed_text("Messages.Failed.Hunger", &[]));
        return false;
    }

    let delay_secs = if req.bypass_delay || !rt.bundle.main.settings.delay.enabled {
        0
    } else {
        rt.bundle.main.settings.delay.time_secs
    };

    if delay_secs > 0 {
        let time_str = delay_secs.to_string();
        if rt.bundle.effects.title_delay.send_message {
            let _ = player.send(rt.locale.prefixed_text(
                "Messages.Delay",
                &[("time", &time_str)],
            ));
        }
        send_effect_title(
            player,
            &rt.bundle.effects,
            &rt.bundle.effects.title_delay,
            &[("time", &time_str)],
        );
        play_effect_sound(player, &rt.bundle.effects, &rt.bundle.effects.sound_delay);

        let rt_h = Arc::clone(&runtime);
        let st_h = Arc::clone(&storage);
        let act_h = Arc::clone(&active);
        let svc_h = Arc::clone(&service_state);
        let add_h = Arc::clone(&addons);
        let req_cl = req.clone();
        let params_cl = params.clone();

        let task_res = scheduler::run_on(Owner::of_entity(raw_uuid), delay_secs * 20, move |_ctx| {
            if act_h.warmups.remove(&req_cl.player).is_none() {
                return Ok(());
            }
            let rt_now = rt_h.read().clone();
            begin_safe_search(
                rt_now,
                st_h,
                act_h,
                svc_h,
                add_h,
                target_world,
                origin_world_name,
                pos.pos,
                params_cl,
                req_cl,
            );
            Ok(())
        });

        let Ok(task_id) = task_res else {
            return false;
        };

        active.warmups.insert(
            req.player,
            PendingWarmup {
                target_world: params.world,
                biomes: req.biomes,
                location_name: req.location_name,
                origin_world: origin_world_handle,
                origin_pos: pos.pos,
                bypass_cooldown: req.bypass_cooldown,
                bypass_cost: req.bypass_cost,
                initiator: req.initiator,
                consume_stick_hand: req.consume_stick_hand,
                include_party: req.include_party,
                task_id: Some(task_id),
            },
        );
        true
    } else {
        if rt.bundle.effects.title_no_delay.send_message {
            let _ = player.send(rt.locale.prefixed_text("Messages.Success.Teleport", &[]));
        }
        send_effect_title(
            player,
            &rt.bundle.effects,
            &rt.bundle.effects.title_no_delay,
            &[],
        );
        begin_safe_search(
            rt,
            storage,
            active,
            service_state,
            addons,
            target_world,
            origin_world_name,
            pos.pos,
            params,
            req,
        );
        true
    }
}

/// Resolves a loaded Soulshale world by BetterRTP/folder/dimension name.
///
/// Supports direct `World::find`, case-insensitive `world_name` match, and fallback
/// from common override names (`Overworld` -> `minecraft:overworld`,
/// `Overworld_nether` -> `minecraft:the_nether`, `Overworld_the_end` -> `minecraft:the_end`)
/// when a server's `BetterRTP/config.yml` `Overrides` points at a renamed world folder.
pub fn find_world_by_name(name: &str) -> Result<World> {
    if let Ok(w) = World::find(name) {
        return Ok(w);
    }
    let target_lower = name.to_ascii_lowercase();
    let loaded = World::all()?;
    for &w in &loaded {
        if world_name(w).eq_ignore_ascii_case(&target_lower) {
            return Ok(w);
        }
    }
    // Check world folder/dimension aliases (e.g. `Overworld` override when actual folder is `world`).
    let want_dim = match target_lower.as_str() {
        "overworld" | "world" => Some("minecraft:overworld"),
        "overworld_nether" | "world_nether" | "nether" => Some("minecraft:the_nether"),
        "overworld_the_end" | "world_the_end" | "the_end" | "end" => Some("minecraft:the_end"),
        _ => None,
    };
    if let Some(target_dim) = want_dim {
        for &w in &loaded {
            let mut matched = false;
            let _ = w.info(|info: &WorldInfo| {
                // SAFETY: `info` is borrowed from the host for the duration of this closure.
                let dim = unsafe { info.dimension.to_str().unwrap_or_default() };
                if dim == target_dim {
                    matched = true;
                }
            });
            if matched {
                return Ok(w);
            }
        }
    }
    Err(Error::msg(format!("world not found: {name}")))
}

#[allow(clippy::too_many_arguments)]
fn begin_safe_search(
    rt: Arc<RuntimeSnapshot>,
    storage: Arc<RtpStorage>,
    active: Arc<ActiveRtpManager>,
    service_state: Arc<RtpServiceState>,
    addons: Arc<AddonEngine>,
    target_world: World,
    origin_world_name: String,
    origin_pos: Vec3,
    params: ResolvedWorldParams,
    req: RtpRequest,
) {
    active.searching.insert(req.player, ());

    let raw_uuid = uuid_from_bytes(*req.player.as_bytes());
    let player = Player::new(raw_uuid);
    if rt.bundle.effects.title_loading.send_message {
        let _ = player.send(rt.locale.prefixed_text("Messages.Success.Loading", &[]));
    }
    send_effect_title(
        player,
        &rt.bundle.effects,
        &rt.bundle.effects.title_loading,
        &[],
    );

    let max_attempts = rt.bundle.main.settings.max_attempts.max(1);
    let mut world_min_y = -64;
    let mut world_max_y = 320;
    let _ = target_world.info(|info: &WorldInfo| {
        world_min_y = info.min_y;
        world_max_y = info.min_y + i32::try_from(info.height).unwrap_or(384);
    });

    let effective_biomes = if !req.biomes.is_empty() {
        req.biomes.clone()
    } else {
        params.biomes.clone()
    };

    // Fast path: check pre-warmed Queue (biome-aware!) when no named location override is requested.
    let queued = if req.location_name.is_none() && rt.bundle.main.settings.queue_enabled {
        storage
            .pop_queued_location_for_biomes(&params.world, &effective_biomes)
            .ok()
            .flatten()
    } else {
        None
    };

    let ctx_data = Arc::new(SearchContext {
        rt,
        storage,
        active,
        service_state,
        addons,
        target_world,
        origin_world_name,
        origin_pos,
        params,
        effective_biomes,
        world_min_y,
        world_max_y,
        max_attempts,
        req,
    });

    if let Some(q) = queued {
        try_candidate(ctx_data, 1, Some((q.x, q.z)));
    } else {
        try_candidate(ctx_data, 1, None);
    }
}

struct SearchContext {
    rt: Arc<RuntimeSnapshot>,
    storage: Arc<RtpStorage>,
    active: Arc<ActiveRtpManager>,
    service_state: Arc<RtpServiceState>,
    addons: Arc<AddonEngine>,
    target_world: World,
    origin_world_name: String,
    origin_pos: Vec3,
    params: ResolvedWorldParams,
    effective_biomes: Vec<String>,
    world_min_y: i32,
    world_max_y: i32,
    max_attempts: u32,
    req: RtpRequest,
}

fn try_candidate(ctx_data: Arc<SearchContext>, attempt: u32, preset_xz: Option<(i32, i32)>) {
    let raw_uuid = uuid_from_bytes(*ctx_data.req.player.as_bytes());
    let player = Player::new(raw_uuid);

    if attempt > ctx_data.max_attempts {
        ctx_data.active.searching.remove(&ctx_data.req.player);
        let attempts_s = ctx_data.max_attempts.to_string();
        if ctx_data.rt.bundle.effects.title_failed.send_message {
            let _ = player.send(ctx_data.rt.locale.prefixed_text(
                "Messages.Failed.NotSafe",
                &[("attempts", &attempts_s)],
            ));
        }
        send_effect_title(
            player,
            &ctx_data.rt.bundle.effects,
            &ctx_data.rt.bundle.effects.title_failed,
            &[],
        );
        if let Some(init) = ctx_data.req.initiator {
            let pname = player.name().unwrap_or_else(|_| ctx_data.req.player.to_string());
            let init_p = Player::new(uuid_from_bytes(*init.as_bytes()));
            let _ = init_p.send(ctx_data.rt.locale.prefixed_text(
                "Messages.Other.NotSafe",
                &[("attempts", &attempts_s), ("player", &pname)],
            ));
        }
        return;
    }

    let (x, z) = if let Some(xz) = preset_xz {
        xz
    } else {
        let mut rng = StdRng::from_os_rng();
        let bounds = EffectiveBounds::from_params(
            &ctx_data.params,
            None,
            ctx_data.world_min_y,
            ctx_data.world_max_y,
        );
        sample_xz(bounds, &mut rng)
    };

    let chunk_x = x.div_euclid(16);
    let chunk_z = z.div_euclid(16);

    let ctx_next = Arc::clone(&ctx_data);
    let req_res = ctx_data
        .target_world
        .request_chunk(chunk_x, chunk_z, true, move |ctx| {
            let wm = ctx.world(ctx_next.target_world.0);
            let border = wm.border().ok().map(|b| WorldBorderBounds {
                center_x: b.center_x,
                center_z: b.center_z,
                diameter: b.diameter,
            });
            let bounds = EffectiveBounds::from_params(
                &ctx_next.params,
                border,
                ctx_next.world_min_y,
                ctx_next.world_max_y,
            );
            // If a random sample landed outside the live world border, retry immediately.
            if preset_xz.is_none()
                && ((x - bounds.center_x).abs() > bounds.max_radius
                    || (z - bounds.center_z).abs() > bounds.max_radius)
            {
                try_candidate(ctx_next, attempt + 1, None);
                return Ok(());
            }

            let blacklist = BlacklistMatcher::new(&ctx_next.rt.bundle.main.blacklisted_blocks);
            let scan_type = if ctx_next.params.world_type == RtpWorldType::Nether {
                RtpWorldType::Nether
            } else {
                RtpWorldType::Normal
            };

            let safe_y = find_safe_y(scan_type, bounds.min_y, bounds.max_y, &blacklist, |y| {
                wm.block(BlockPos { x, y, z })
                    .ok()
                    .and_then(|bs| bs.kind().ok())
                    .and_then(|k| k.name().ok())
            });

            let Some(y) = safe_y else {
                try_candidate(ctx_next, attempt + 1, None);
                return Ok(());
            };

            // Biome filter check.
            let actual_biome = wm
                .biome(BlockPos { x, y, z })
                .ok()
                .and_then(|k| k.name().ok())
                .unwrap_or_default();
            if !biome_matches(&actual_biome, &ctx_next.effective_biomes) {
                try_candidate(ctx_next, attempt + 1, None);
                return Ok(());
            }

            // Respect external protection plugins if any toggle is enabled (fail-closed!).
            if ctx_next.rt.bundle.main.settings.respect.any_enabled() {
                let allowed = services::may(
                    Some(uuid_from_bytes(*ctx_next.req.player.as_bytes())),
                    ProtAction::Enter,
                    ctx_next.target_world,
                    BlockPos { x, y, z },
                )
                .unwrap_or(false);
                if !allowed {
                    try_candidate(ctx_next, attempt + 1, None);
                    return Ok(());
                }
            }

            // Cache safe chunk metadata in BetterRTP's ChunkData table.
            let _ = ctx_next.storage.save_chunk_data(
                &ctx_next.params.world,
                i64::from(chunk_x),
                i64::from(chunk_z),
                &actual_biome,
                y,
            );

            complete_teleport(ctx_next, x, y, z);
            Ok(())
        });

    if req_res.is_err() {
        try_candidate(ctx_data, attempt + 1, None);
    }
}

fn complete_teleport(ctx_data: Arc<SearchContext>, x: i32, y: i32, z: i32) {
    ctx_data.active.searching.remove(&ctx_data.req.player);

    let raw_uuid = uuid_from_bytes(*ctx_data.req.player.as_bytes());
    let player = Player::new(raw_uuid);
    let rt = &ctx_data.rt;
    let params = &ctx_data.params;

    // Economy withdrawal right before teleporting.
    let mut charged = 0.0;
    if !ctx_data.req.bypass_cost && params.price > 0.0 && Economy::available() {
        match Economy::withdraw(raw_uuid, "", params.price) {
            Ok(outcome) if outcome.is_done() => {
                charged = params.price;
            }
            _ => {
                let price_str = format_price(params.price);
                let _ = player.send(rt.locale.prefixed_text(
                    "Messages.Failed.Price",
                    &[("price", &price_str)],
                ));
                return;
            }
        }
    }

    let to_x = f64::from(x) + 0.5;
    let to_y = f64::from(y);
    let to_z = f64::from(z) + 0.5;

    let dest = Location {
        world: ctx_data.target_world.0,
        pos: Vec3 {
            x: to_x,
            y: to_y,
            z: to_z,
        },
        yaw: 0.0,
        pitch: 0.0,
    };

    if let Err(e) = player.move_to(&dest) {
        if charged > 0.0 {
            let _ = Economy::deposit(raw_uuid, "", charged);
        }
        soulshale_plugin::warn!("wildrtp: failed to move player {}: {e}", ctx_data.req.player);
        return;
    }

    // Consume Magic RTP Stick ONLY after teleport succeeds (no lost sticks on cancel/failure!).
    if let Some(hand) = ctx_data.req.consume_stick_hand {
        consume_magic_stick_in_hand(raw_uuid, hand);
    }

    // Consume hunger and apply post-RTP potion effects on the player's owner.
    let effects_cfg = rt.bundle.effects.clone();
    let hunger_enabled = !ctx_data.req.bypass_cost && rt.bundle.economy.hunger_enabled;
    let hunger_honches = rt.bundle.economy.hunger_honches;
    let _ = scheduler::run_on(Owner::of_entity(raw_uuid), 1, move |ctx| {
        let pm = ctx.player(raw_uuid);
        let _ = pm.set_fall_distance(0.0);
        if hunger_enabled && hunger_honches > 0
            && let Ok(cur) = pm.food()
        {
            let _ = pm.set_food((cur - hunger_honches).max(0));
        }
        apply_post_rtp_potions(&pm, &effects_cfg);
        Ok(())
    });

    // Activate post-RTP invincibility window.
    if rt.bundle.effects.invincible_enabled {
        ctx_data.active.set_invincible(
            ctx_data.req.player,
            rt.bundle.effects.invincible_seconds,
            now_epoch_ms(),
        );
    }

    // Update player's tracked world and persist RTP count & cooldown timestamp in SQLite.
    ctx_data
        .active
        .remember_world(ctx_data.req.player, params.world.clone());
    let now_ms = now_epoch_ms();
    if let Err(e) = ctx_data
        .storage
        .record_player_rtp(ctx_data.req.player, &params.world, now_ms)
    {
        soulshale_plugin::warn!("wildrtp: failed to persist RTP stats: {e}");
    }

    // Send messages, titles, sounds, and particles.
    let x_s = x.to_string();
    let y_s = y.to_string();
    let z_s = z.to_string();
    let player_name = player.name().unwrap_or_else(|_| ctx_data.req.player.to_string());

    if rt.bundle.effects.title_teleport.send_message {
        if charged > 0.0 {
            let price_s = format_price(charged);
            let _ = player.send(rt.locale.prefixed_text(
                "Messages.Success.Paid",
                &[("x", &x_s), ("y", &y_s), ("z", &z_s), ("price", &price_s)],
            ));
        } else {
            let _ = player.send(rt.locale.prefixed_text(
                "Messages.Success.Bypass",
                &[("x", &x_s), ("y", &y_s), ("z", &z_s)],
            ));
        }
    }
    send_effect_title(
        player,
        &rt.bundle.effects,
        &rt.bundle.effects.title_teleport,
        &[("player", &player_name), ("x", &x_s), ("y", &y_s), ("z", &z_s)],
    );
    play_effect_sound(player, &rt.bundle.effects, &rt.bundle.effects.sound_success);
    spawn_effect_particles(player, &rt.bundle.effects, dest.pos);

    if let Some(init) = ctx_data.req.initiator {
        let init_p = Player::new(uuid_from_bytes(*init.as_bytes()));
        let _ = init_p.send(rt.locale.prefixed_text(
            "Messages.Other.Success",
            &[("player", &player_name), ("x", &x_s), ("y", &y_s), ("z", &z_s)],
        ));
    }

    // BetterRTP file & console logger.
    if rt.bundle.main.settings.logger.enabled || rt.bundle.main.settings.logger.log_to_console {
        let msg = format!(
            "{player_name} executed RTP from {} ({:.0}, {:.0}, {:.0}) to {} ({x}, {y}, {z})",
            ctx_data.origin_world_name,
            ctx_data.origin_pos.x,
            ctx_data.origin_pos.y,
            ctx_data.origin_pos.z,
            params.world
        );
        if rt.bundle.main.settings.logger.enabled {
            append_rtp_log(&rt.betterrtp_dir, &rt.bundle.main.settings.logger.format, &msg);
        }
        if rt.bundle.main.settings.logger.log_to_console {
            soulshale_plugin::info!("wildrtp: {msg}");
        }
    }

    // 1. Direct in-process integrated addons dispatch (Logger, Flashback, ExtraCommands, ExtraEffects, Parties).
    let addon_event = RtpEventData {
        uuid: ctx_data.req.player,
        name: player_name.clone(),
        from: StoredLocation::new(
            ctx_data.origin_world_name.clone(),
            ctx_data.origin_pos.x,
            ctx_data.origin_pos.y,
            ctx_data.origin_pos.z,
            0.0,
            0.0,
        ),
        to: StoredLocation::new(params.world.clone(), to_x, to_y, to_z, 0.0, 0.0),
        include_party: ctx_data.req.include_party,
    };
    ctx_data.addons.handle_rtp_event(&addon_event, true);

    // 2. Fan out completed RTP event to any external wildrtp.v1 subscribers.
    ctx_data.service_state.notify_listeners(
        ctx_data.req.player,
        &player_name,
        &ctx_data.origin_world_name,
        ctx_data.origin_pos.x,
        ctx_data.origin_pos.y,
        ctx_data.origin_pos.z,
        &params.world,
        to_x,
        to_y,
        to_z,
    );
}

/// Plays configured post-RTP effects at the player's current spot without moving (`/rtp test`).
pub fn test_effects(player: Player, effects: &EffectsConfig) {
    let Ok(pos) = player.position() else {
        return;
    };
    let x_s = pos.pos.x.floor().to_string();
    let y_s = pos.pos.y.floor().to_string();
    let z_s = pos.pos.z.floor().to_string();
    let pname = player.name().unwrap_or_default();
    send_effect_title(
        player,
        effects,
        &effects.title_teleport,
        &[("player", &pname), ("x", &x_s), ("y", &y_s), ("z", &z_s)],
    );
    play_effect_sound(player, effects, &effects.sound_success);
    spawn_effect_particles(player, effects, pos.pos);
    let effects_cl = effects.clone();
    let raw_uuid = player.uuid();
    let _ = scheduler::run_on(Owner::of_entity(raw_uuid), 0, move |ctx| {
        apply_post_rtp_potions(&ctx.player(raw_uuid), &effects_cl);
        Ok(())
    });
}

/// Sends cancelled warmup feedback (chat + title).
pub fn send_cancelled_feedback(player: Player, locale: &LocaleRegistry, effects: &EffectsConfig) {
    if effects.title_cancelled.send_message {
        let _ = player.send(locale.prefixed_text("Messages.Moved", &[]));
    }
    send_effect_title(player, effects, &effects.title_cancelled, &[]);
}

fn send_effect_title(
    player: Player,
    effects: &EffectsConfig,
    preset: &crate::config::TitlePreset,
    vars: &[(&str, &str)],
) {
    if !effects.titles_enabled {
        return;
    }
    if preset.title.is_empty() && preset.subtitle.is_empty() {
        return;
    }
    let t = Text::legacy(&substitute(&preset.title, vars));
    let sub = Text::legacy(&substitute(&preset.subtitle, vars));
    let _ = player.title(&t, &sub, 5, 40, 10);
}

fn play_effect_sound(player: Player, effects: &EffectsConfig, sound_raw: &str) {
    if !effects.sounds_enabled || sound_raw.trim().is_empty() {
        return;
    }
    let Ok(pos) = player.position() else {
        return;
    };
    let sound_id = normalize_sound_id(sound_raw);
    let _ = player.sound(&sound_id, sound_source::PLAYER, pos.pos, 1.0, 1.0);
}

fn spawn_effect_particles(player: Player, effects: &EffectsConfig, pos: Vec3) {
    if !effects.particles_enabled || effects.particle_types.is_empty() {
        return;
    }
    let (delta, speed, count) = match effects.particle_shape {
        ParticleShape::Explode => (Vec3 { x: 0.8, y: 0.9, z: 0.8 }, 0.15, 24),
        ParticleShape::Scan => (Vec3 { x: 0.6, y: 1.5, z: 0.6 }, 0.05, 18),
        ParticleShape::Teleport => (Vec3 { x: 0.5, y: 1.2, z: 0.5 }, 0.1, 20),
    };
    let center = Vec3 {
        x: pos.x,
        y: pos.y + 1.0,
        z: pos.z,
    };
    for raw in &effects.particle_types {
        let particle_id = normalize_particle_id(raw);
        let _ = player.particles(&particle_id, center, delta, speed, count);
    }
}

fn apply_post_rtp_potions(pm: &soulshale_plugin::PlayerMut<'_>, effects: &EffectsConfig) {
    if !effects.potions_enabled {
        return;
    }
    for pot in &effects.potions {
        if let Ok(key) = Key::of(&pot.key) {
            let _ = pm.add_effect(
                key,
                pot.duration_ticks,
                pot.amplifier,
                effect_flag::HIDE_PARTICLES,
            );
        }
    }
}
