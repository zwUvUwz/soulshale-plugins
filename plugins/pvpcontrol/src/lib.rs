//! `pvpcontrol` — 1:1 native Rust Soulshale replacement for `PvPManager-4.1.71.jar`.
//!
//! Features:
//! - Direct compatibility with sibling `../PvPManager/` (`config.yml`, `messages.properties`,
//!   `plugin-hooks.yml`, `database.db` SQLite WAL with exact `pmr_users`, `pmr_version`, `pmr_worlds` schema).
//! - Combat tagging with actionbar countdown, command blocking, fly/elytra/gamemode cancellation,
//!   block-place/break blocking, and anti-combat-log punishment + `combatlogs.log` logging.
//! - Per-player `/pvp` toggle with cooldown & per-world `pmr_worlds` (`pvp`/`forcepvp`) rules.
//! - Persistent newbie protection (`newbie`, `newbie_timeleft`) & `/newbie disable`.
//! - Kills/deaths/killstreak tracking, KDR calculation, anti-kill-abuse detection, and optional
//!   Vault economy reward/penalty via `soulshale_plugin::services::Economy`.
//! - Full `/pvp`, `/pvpinfo`, `/pvpstatus`, `/newbie`, `/pvptag`, `/pvpoverride`, `/pvplist`, `/pm` suite.
//! - `%pvpmanager_*%` placeholders & `pvpcontrol.v1` C-ABI service.

pub mod commands;
pub mod config;
pub mod engine;
pub mod placeholders;
pub mod service;
pub mod storage;

use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::Mutex;
use soulshale_plugin::bossbar::{BarColor, BarStyle, BossBar};
use soulshale_plugin::Npc;
use soulshale_plugin::prelude::*;
use soulshale_plugin::scheduler::TaskId;
use soulshale_plugin::services::Economy;
use dashmap::DashMap;

use crate::commands::{
    PERM_ADMIN, PERM_EXEMPT_ALL, PERM_EXEMPT_BLOCKCMD, PERM_EXEMPT_TAG, PERM_NOCOMBATLOG, send_msg,
};
use crate::config::colorize_legacy;
use crate::engine::{AttackDenyReason, KillAbuseVerdict, PvpEngine, now_ms};

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "pvpcontrol";

/// Active combat-log NPC clone spawned when a tagged player disconnects.
#[derive(Clone, Debug)]
struct CombatLogNpc {
    player_uuid: Uuid,
    player_name: String,
    despawn_at_ms: i64,
    world: WorldHandle,
    saved_items: Vec<(String, String)>, // (slot, snbt)
    killed: bool,
}

/// Main concurrent plugin handle for `pvpcontrol`.
#[derive(Debug)]
pub struct PvPControl {
    /// Core thread-safe PvP engine.
    pub engine: Arc<PvpEngine>,
    /// Periodic 1-second (20-tick) scheduler driving combat tag actionbar, bossbars, and NPC despawn.
    tick_task: Mutex<Option<TaskId>>,
    /// Per-player active combat countdown BossBars.
    bossbars: Arc<DashMap<u128, Mutex<BossBar>>>,
    /// Active combat-log NPC clones keyed by NPC entity UUID.
    combat_npcs: Arc<DashMap<u128, CombatLogNpc>>,
    /// Players whose combat-log NPC clone was killed while they were offline.
    pending_cl_deaths: Arc<DashMap<u128, String>>,
    /// Cached equipment/inventory snapshots for online players (updated on tag / periodic tick)
    /// so we can equip and drop them when a combat-log NPC spawns/dies after `PlayerLeave`.
    last_inventories: Arc<DashMap<u128, Vec<(String, String)>>>,
}

impl ConcurrentPlugin for PvPControl {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/pvpcontrol"));
        let engine = Arc::new(PvpEngine::new(data_dir)?);

        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        register_events(load)?;

        service::set_global_engine(Arc::clone(&engine));
        service::provide()?;

        Ok(Self {
            engine,
            tick_task: Mutex::new(None),
            bossbars: Arc::new(DashMap::new()),
            combat_npcs: Arc::new(DashMap::new()),
            pending_cl_deaths: Arc::new(DashMap::new()),
            last_inventories: Arc::new(DashMap::new()),
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        abi_support::perms::register_perm_meta("pvpmanager.user", "Quyền người dùng PvPControl cơ bản", "Basic PvPControl user permission", "/pvpc", 1);
        abi_support::perms::register_perm_meta("pvpmanager.pvpstatus.change", "Tự bật/tắt trạng thái PvP của bản thân", "Toggle your own PvP status", "/pvp", 1);
        abi_support::perms::register_perm_meta("pvpmanager.nocombatlog", "Không bị phạt khi thoát game lúc đang giao tranh", "Bypass combat logout penalty", "/pvpc", 2);
        abi_support::perms::register_perm_meta("pvpmanager.exempt.*", "Miễn trừ toàn bộ giới hạn PvPControl", "Exempt from all PvPControl restrictions", "/pvpc", 2);
        abi_support::perms::register_perm_meta("pvpmanager.exempt.cooldown", "Miễn thời gian chờ đổi trạng thái PvP", "Exempt from PvP toggle cooldown", "/pvpc", 2);
        abi_support::perms::register_perm_meta("pvpmanager.exempt.tag", "Không bị gắn thẻ giao tranh (combat tag)", "Exempt from combat tagging", "/pvpc", 2);
        abi_support::perms::register_perm_meta("pvpmanager.exempt.blockcmd", "Không bị chặn lệnh khi đang giao tranh", "Exempt from blocked commands in combat", "/pvpc", 2);
        abi_support::perms::register_perm_meta("pvpmanager.admin", "Quyền quản trị PvPControl", "Administer PvPControl", "/pvpc", 2);
        abi_support::perms::register_perm_meta("pvpmanager.reload", "Tải lại cấu hình PvPControl", "Reload PvPControl configuration", "/pvpc", 2);
        for warn in self.engine.warnings() {
            soulshale_plugin::warn!("{PLUGIN_ID}: {warn}");
        }
        if let Err(err) = placeholders::register(Arc::clone(&self.engine)) {
            soulshale_plugin::debug!("{PLUGIN_ID}: placeholder registration skipped: {err}");
        }

        let engine_for_tick = Arc::clone(&self.engine);
        let bossbars_for_tick = Arc::clone(&self.bossbars);
        let npcs_for_tick = Arc::clone(&self.combat_npcs);
        let invs_for_tick = Arc::clone(&self.last_inventories);
        let task_id = scheduler::every(Owner::Global, 20, 20, move |_ctx| {
            on_second_tick(&engine_for_tick, &bossbars_for_tick, &npcs_for_tick, &invs_for_tick);
            Ok(())
        })?;
        *self.tick_task.lock() = Some(task_id);

        let users = self.engine.store().count_users().unwrap_or(0);
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, db_users={}, tag={}s, newbie={}s, service={})",
            env!("CARGO_PKG_VERSION"),
            self.engine.config_dir().display(),
            users,
            self.engine.config().combat_tag_time_secs,
            self.engine.config().newbie_time_secs,
            service::SERVICE_PVPCONTROL_V1,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        if let Some(task) = self.tick_task.lock().take() {
            let _ = task.cancel();
        }
        // Hide and drop all active BossBars cleanly on disable.
        let bar_keys: Vec<u128> = self.bossbars.iter().map(|e| *e.key()).collect();
        for k in bar_keys {
            if let Some((_, bar_mtx)) = self.bossbars.remove(&k) {
                let _ = bar_mtx.lock().hide(&[Uuid::from_u128(k)]);
            }
        }
        // Despawn all active combat-log NPC clones cleanly on disable.
        let npc_entries: Vec<(u128, WorldHandle)> = self
            .combat_npcs
            .iter()
            .map(|e| (*e.key(), e.value().world))
            .collect();
        for (npc_key, world) in npc_entries {
            self.combat_npcs.remove(&npc_key);
            let npc_uuid = Uuid::from_u128(npc_key);
            let _ = scheduler::run_on(Owner::World(world), 0, move |wctx| {
                let _ = wctx.entity(npc_uuid).remove();
                Ok(())
            });
        }
        self.last_inventories.clear();
        let _ = placeholders::unregister();
        let _ = service::withdraw();
        service::clear_global_engine();
        self.engine.shutdown(now_ms());
        Ok(())
    }
}

/// Public helper for `/untag` command to hide & remove a player's combat BossBar immediately.
pub(crate) fn clear_bossbar_for(self_bars: &DashMap<u128, Mutex<BossBar>>, player: Uuid) {
    if let Some((_, bar_mtx)) = self_bars.remove(&player.to_u128()) {
        let _ = bar_mtx.lock().hide(&[player]);
    }
}

fn update_bossbar_for(
    bars: &DashMap<u128, Mutex<BossBar>>,
    engine: &PvpEngine,
    player: Uuid,
    tag: &crate::engine::CombatTag,
    now: i64,
) {
    let cfg = engine.config();
    let total_ms = f32::from(u16::try_from(cfg.combat_tag_time_secs.clamp(1, 65_535)).unwrap_or(15)) * 1000.0;
    let rem_ms = tag.remaining_ms(now) as f32;
    let progress = (rem_ms / total_ms).clamp(0.0, 1.0);
    let secs = tag.remaining_secs(now);
    let title = if tag.opponent_name.is_empty() {
        format!("§c§lCOMBAT §7• §e{secs}s")
    } else {
        format!("§c§lCOMBAT §7• §f{} §7• §e{secs}s", tag.opponent_name)
    };
    let text = Text::legacy(&title);
    let key = player.to_u128();
    if let Some(entry) = bars.get(&key) {
        let mut bar = entry.lock();
        let _ = bar.set_name(text);
        let _ = bar.set_progress(progress);
        let _ = bar.show(&[player]);
    } else if let Ok(bar) = BossBar::new(text, progress, BarColor::Red, BarStyle::Progress) {
        let _ = bar.show(&[player]);
        bars.insert(key, Mutex::new(bar));
    }
}

fn is_safe_player_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
}

fn compute_money_amount(spec: f64, victim_balance: f64) -> Option<f64> {
    if !spec.is_finite() || spec <= 0.0 {
        return None;
    }
    let bal = if victim_balance.is_finite() && victim_balance > 0.0 {
        victim_balance
    } else {
        0.0
    };
    let amt = if spec <= 1.0 { bal * spec } else { spec };
    if amt.is_finite() && amt > 0.0 {
        Some(amt)
    } else {
        None
    }
}

fn capture_live_inventory(ctx: &Ctx<'_>, player: Uuid) -> Option<Vec<(String, String)>> {
    let pm = ctx.player(player);
    let mut saved = Vec::new();
    let mut read_any = false;
    for i in 0..36u32 {
        let slot_name = format!("container.{i}");
        if let Ok(stack) = pm.slot(&slot_name) {
            read_any = true;
            if !stack.is_empty()
                && let Ok(snbt) = stack.to_snbt()
            {
                saved.push((slot_name, snbt));
            }
        }
    }
    for equip in [
        "weapon.mainhand",
        "weapon.offhand",
        "armor.head",
        "armor.chest",
        "armor.legs",
        "armor.feet",
    ] {
        if let Ok(stack) = pm.slot(equip) {
            read_any = true;
            if !stack.is_empty()
                && let Ok(snbt) = stack.to_snbt()
            {
                saved.push((equip.to_owned(), snbt));
            }
        }
    }
    read_any.then_some(saved)
}

fn snapshot_player_inventory(
    invs: Arc<DashMap<u128, Vec<(String, String)>>>,
    player: Uuid,
) {
    let _ = scheduler::run_on(Owner::of_entity(player), 0, move |pctx| {
        if let Some(saved) = capture_live_inventory(pctx, player) {
            invs.insert(player.to_u128(), saved);
        }
        Ok(())
    });
}

fn on_second_tick(
    engine: &PvpEngine,
    bossbars: &DashMap<u128, Mutex<BossBar>>,
    combat_npcs: &DashMap<u128, CombatLogNpc>,
    last_invs: &Arc<DashMap<u128, Vec<(String, String)>>>,
) {
    let now = now_ms();
    let cfg = engine.config();

    let active = engine.active_tags(now);
    let active_keys: std::collections::HashSet<u128> =
        active.iter().map(|(u, _)| u.to_u128()).collect();

    for (uuid, tag) in &active {
        if cfg.action_bar.enabled {
            let bar = engine.format_actionbar(tag, now);
            let _ = Player::new(*uuid).action_bar(Text::legacy(&colorize_legacy(&bar)));
        }
        update_bossbar_for(bossbars, engine, *uuid, tag, now);
        snapshot_player_inventory(Arc::clone(last_invs), *uuid);
    }

    // Clean up any BossBars whose player was untagged externally (e.g. /untag or kill).
    let stale_bars: Vec<u128> = bossbars
        .iter()
        .filter(|e| !active_keys.contains(e.key()))
        .map(|e| *e.key())
        .collect();
    for k in stale_bars {
        clear_bossbar_for(bossbars, Uuid::from_u128(k));
    }

    // Despawn timed-out combat-log NPC clones.
    let expired_npcs: Vec<(u128, WorldHandle)> = combat_npcs
        .iter()
        .filter(|e| e.value().despawn_at_ms <= now)
        .map(|e| (*e.key(), e.value().world))
        .collect();
    for (npc_key, world) in expired_npcs {
        combat_npcs.remove(&npc_key);
        let npc_uuid = Uuid::from_u128(npc_key);
        let _ = scheduler::run_on(Owner::World(world), 0, move |wctx| {
            let _ = wctx.entity(npc_uuid).remove();
            Ok(())
        });
    }

    let (expired_tags, expired_newbies) = engine.tick(now);
    for (uuid, _tag) in expired_tags {
        clear_bossbar_for(bossbars, uuid);
        last_invs.remove(&uuid.to_u128());
        send_msg(engine, Some(uuid), None, "Out_Of_Combat", &[]);
        send_msg(engine, Some(uuid), None, "Out_Of_Combat_ActionBar", &[]);
    }
    for uuid in expired_newbies {
        send_msg(engine, Some(uuid), None, "Newbie_Protection_End", &[]);
    }
}

fn resolve_world_name(handle: soulshale_abi::WorldHandle) -> String {
    let mut name = String::new();
    let _ = World(handle).info(|info| {
        if !info.folder.ptr.is_null() && info.folder.len > 0 {
            // SAFETY: Host guarantees `info.folder` bytes are valid for the duration of this closure.
            let bytes = unsafe { std::slice::from_raw_parts(info.folder.ptr, info.folder.len) };
            if let Ok(s) = std::str::from_utf8(bytes) {
                name = s.to_owned();
            }
        }
    });
    if name.is_empty() {
        "world".to_owned()
    } else {
        name
    }
}

fn is_exempt(uuid: Uuid, node: &str) -> bool {
    let p = Player::new(uuid);
    p.has_permission(node).unwrap_or(false)
        || p.has_permission(PERM_EXEMPT_ALL).unwrap_or(false)
        || p.has_permission(PERM_ADMIN).unwrap_or(false)
}

fn register_events(load: &mut Load<PvPControl, soulshale_plugin::Concurrent>) -> Result<()> {
    load.on::<event::PlayerJoin>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            let player = ev.player();
            let world_name = resolve_world_name(ev.world());
            let (show_newbie, rem_ms) =
                plugin
                    .engine
                    .on_player_join(player, ev.name(), &world_name, now_ms());
            if show_newbie && rem_ms > 0 {
                let secs = u64::try_from((rem_ms + 999) / 1000).unwrap_or(0);
                let t = PvpEngine::format_time(secs);
                send_msg(
                    &plugin.engine,
                    Some(player),
                    None,
                    "Newbie_Protection",
                    &[("time", &t)],
                );
            }
            // If this player's combat-log NPC clone was still alive, despawn it cleanly.
            let stale_npcs: Vec<(u128, WorldHandle)> = plugin
                .combat_npcs
                .iter()
                .filter(|e| e.value().player_uuid.to_u128() == player.to_u128())
                .map(|e| (*e.key(), e.value().world))
                .collect();
            for (npc_key, world) in stale_npcs {
                plugin.combat_npcs.remove(&npc_key);
                let npc_uuid = Uuid::from_u128(npc_key);
                let _ = scheduler::run_on(Owner::World(world), 0, move |wctx| {
                    let _ = wctx.entity(npc_uuid).remove();
                    Ok(())
                });
            }
            // If their combat-log NPC clone was killed while offline, apply death & clear inv.
            if let Some((_, killer_name)) = plugin.pending_cl_deaths.remove(&player.to_u128()) {
                let cfg = plugin.engine.config();
                let drop_inv = cfg.combat_log.drop_inventory;
                let drop_armor = cfg.combat_log.drop_armor;
                let prefix = plugin.engine.messages().prefix().to_owned();
                let _ = scheduler::run_on(Owner::of_entity(player), 0, move |pctx| {
                    let pm = pctx.player(player);
                    let air = ItemStack::of("minecraft:air", 1).ok();
                    if drop_inv
                        && let Some(ref air) = air
                    {
                        for i in 0..36u32 {
                            let sn = format!("container.{i}");
                            if let Err(err) = pm.set_slot(&sn, air) {
                                soulshale_plugin::warn!(
                                    "pvpcontrol: failed to clear {sn} on CL rejoin for {player:?}: {err}"
                                );
                            }
                        }
                        if let Err(err) = pm.set_slot("weapon.offhand", air) {
                            soulshale_plugin::warn!(
                                "pvpcontrol: failed to clear weapon.offhand on CL rejoin for {player:?}: {err}"
                            );
                        }
                    }
                    if drop_armor
                        && let Some(ref air) = air
                    {
                        for slot in ["armor.head", "armor.chest", "armor.legs", "armor.feet"] {
                            if let Err(err) = pm.set_slot(slot, air) {
                                soulshale_plugin::warn!(
                                    "pvpcontrol: failed to clear {slot} on CL rejoin for {player:?}: {err}"
                                );
                            }
                        }
                    }
                    if let Err(err) = pm.damage(1000.0, &soulshale_plugin::Damage::generic()) {
                        soulshale_plugin::warn!(
                            "pvpcontrol: failed to apply CL death damage to {player:?}: {err}"
                        );
                    }
                    let _ = Player::new(player).send(Text::legacy(&colorize_legacy(&format!(
                        "{prefix} &cYour combat-log clone was killed by &f{killer_name}&c!"
                    ))));
                    Ok(())
                });
            }
            Ok(())
        })?;

    load.on::<event::PlayerLeave>()
        .priority(Priority::MONITOR)
        .handle(|plugin, ctx, ev| {
            let player = ev.player();
            clear_bossbar_for(&plugin.bossbars, player);
            let cached_items = plugin
                .last_inventories
                .remove(&player.to_u128())
                .map(|(_, v)| v)
                .unwrap_or_default();
            // Prefer a synchronous live inventory snapshot on leave over the 1s-stale cache.
            let saved_items = capture_live_inventory(ctx, player).unwrap_or(cached_items);
            let last_pos = Player::new(player).position().ok();
            let exempt = is_exempt(player, PERM_NOCOMBATLOG);
            if let Some(cl) = plugin
                .engine
                .on_player_leave(player, ev.name(), now_ms(), exempt)
                && cl.punish
            {
                let cfg = plugin.engine.config();
                let bal = Economy::balance(player, "").unwrap_or(0.0);
                if let Some(amt) = compute_money_amount(cfg.combat_log.money_penalty, bal)
                    && let Err(err) = Economy::withdraw(player, "", amt)
                {
                    soulshale_plugin::warn!(
                        "pvpcontrol: combat-log money penalty withdraw ({amt}) failed for {}: {err}",
                        cl.player_name
                    );
                }
                let prefix = plugin.engine.messages().prefix().to_owned();
                for cmd_tpl in &cfg.combat_log.commands_on_combat_log {
                    let msg = cmd_tpl
                        .replace("{player}", &cl.player_name)
                        .replace("{prefix}", &prefix);
                    if let Some(text) = msg.strip_prefix("announce ") {
                        let _ = soulshale_plugin::server::broadcast(Text::legacy(&colorize_legacy(text)));
                    }
                }
                // Spawn a real killable player NPC clone via `soulshale.ai::spawn_npc`.
                if let Some(loc) = last_pos {
                    let npc_name: String = cl.player_name.chars().take(16).collect();
                    let npc_name = if npc_name.is_empty() {
                        "CombatLog".to_owned()
                    } else {
                        npc_name
                    };
                    let world = loc.world;
                    let despawn_at_ms = now_ms().saturating_add(
                        i64::try_from(cl.remaining_secs.max(cfg.combat_tag_time_secs).max(10).saturating_mul(1000))
                            .unwrap_or(15_000),
                    );
                    let npcs = Arc::clone(&plugin.combat_npcs);
                    let p_name = cl.player_name.clone();
                    let drop_inv = cfg.combat_log.drop_inventory;
                    let drop_armor = cfg.combat_log.drop_armor;
                    let items_for_npc = saved_items;
                    let _ = scheduler::run_on(Owner::World(world), 0, move |wctx| {
                        let spec = Npc::player(&npc_name).listed(false).ai(false);
                        if let Ok(npc_uuid) = wctx.world(world).spawn_npc(&spec, loc.pos, loc.yaw, loc.pitch) {
                            let em = wctx.entity(npc_uuid);
                            let _ = em.set_name(&Text::legacy(&format!("§c[CL] §f{p_name}")));
                            // Equip visible armor / held weapons on the NPC clone.
                            for (slot, snbt) in &items_for_npc {
                                if (slot.starts_with("weapon.") || slot.starts_with("armor."))
                                    && let Ok(stack) = ItemStack::from_snbt(snbt)
                                {
                                    let _ = em.set_slot(slot, &stack);
                                }
                            }
                            let stored_items: Vec<(String, String)> = items_for_npc
                                .into_iter()
                                .filter(|(slot, _)| {
                                    (drop_inv && (slot.starts_with("container.") || slot == "weapon.offhand"))
                                        || (drop_armor && slot.starts_with("armor."))
                                })
                                .collect();
                            npcs.insert(
                                npc_uuid.to_u128(),
                                CombatLogNpc {
                                    player_uuid: player,
                                    player_name: p_name,
                                    despawn_at_ms,
                                    world,
                                    saved_items: stored_items,
                                    killed: false,
                                },
                            );
                        }
                        Ok(())
                    });
                }
            }
            Ok(())
        })?;

    load.on::<event::EntityDeath>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            let dead_uuid = ev.entity();
            let Some((_, mut npc)) = plugin.combat_npcs.remove(&dead_uuid.to_u128()) else {
                return Ok(());
            };
            npc.killed = true;
            let killer = ev.killer();
            let killer_name = if killer.is_nil() {
                "Unknown".to_owned()
            } else {
                Player::new(killer)
                    .name()
                    .unwrap_or_else(|_| "Unknown".to_owned())
            };
            plugin
                .pending_cl_deaths
                .insert(npc.player_uuid.to_u128(), killer_name.clone());
            // Record PvP kill/death stats if killer is a tracked player.
            if !killer.is_nil() && plugin.engine.get_profile(killer).is_some() {
                let _ = plugin.engine.record_kill(killer, npc.player_uuid, now_ms());
            }
            // Broadcast combat-log clone death.
            let prefix = plugin.engine.messages().prefix().to_owned();
            let _ = soulshale_plugin::server::broadcast(Text::legacy(&colorize_legacy(&format!(
                "{prefix} &e{}&c's combat-log clone was slain by &f{killer_name}&c!",
                npc.player_name
            ))));
            // Drop saved inventory items at the NPC's death location.
            if !npc.saved_items.is_empty() {
                let world = ev.world();
                let items = npc.saved_items;
                let _ = scheduler::run_on(Owner::World(world), 0, move |wctx| {
                    let at = wctx
                        .entity(dead_uuid)
                        .location()
                        .map(|l| l.pos)
                        .unwrap_or(Vec3 {
                            x: 0.0,
                            y: 64.0,
                            z: 0.0,
                        });
                    if let Ok(item_kind) = Key::of("minecraft:item") {
                        for (_slot, snbt) in items {
                            let nbt = format!("{{Item:{snbt}}}");
                            let _ = wctx.world(world).spawn(item_kind, at, 0.0, 0.0, &nbt);
                        }
                    }
                    Ok(())
                });
            }
            Ok(())
        })?;

    load.on::<event::PlayerChangeWorld>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            plugin
                .engine
                .set_player_world(ev.player(), &resolve_world_name(ev.to().world));
            Ok(())
        })?;

    load.on::<event::PlayerRespawn>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            plugin.engine.on_player_respawn(ev.player(), now_ms());
            Ok(())
        })?;

    load.on::<event::PlayerTeleport>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let now = now_ms();
            let cfg = plugin.engine.config();
            if cfg.block_teleport_in_combat && plugin.engine.is_in_combat(ev.player(), now) {
                ev.cancel();
                send_msg(
                    &plugin.engine,
                    Some(ev.player()),
                    None,
                    "Teleport_Blocked_InCombat",
                    &[],
                );
                return Ok(());
            }
            plugin.engine.on_player_teleport(ev.player(), now);
            Ok(())
        })?;

    load.on::<event::PlayerToggleFlight>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            if plugin.engine.config().disable_on_hit.fly
                && plugin.engine.is_in_combat(ev.player(), now_ms())
                && ev.on()
            {
                ev.cancel();
            }
            Ok(())
        })?;

    load.on::<event::PlayerGameModeChange>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            if plugin.engine.config().disable_on_hit.game_mode
                && plugin.engine.is_in_combat(ev.player(), now_ms())
                && ev.to() != 0
            {
                ev.cancel();
            }
            Ok(())
        })?;

    load.on::<event::BlockPlace>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let uuid = ev.player();
            if plugin.engine.config().block_place_in_combat
                && plugin.engine.is_in_combat(uuid, now_ms())
            {
                ev.cancel();
                send_msg(
                    &plugin.engine,
                    Some(uuid),
                    None,
                    "Block_Place_Blocked_InCombat",
                    &[],
                );
            }
            Ok(())
        })?;

    load.on::<event::BlockBreak>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let uuid = ev.player();
            if plugin.engine.config().block_break_in_combat
                && plugin.engine.is_in_combat(uuid, now_ms())
            {
                ev.cancel();
                send_msg(
                    &plugin.engine,
                    Some(uuid),
                    None,
                    "Block_Break_Blocked_InCombat",
                    &[],
                );
            }
            Ok(())
        })?;

    load.on::<event::PlayerCommand>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let uuid = ev.player();
            let now = now_ms();
            let cfg = plugin.engine.config();
            let text = ev.text();
            if plugin.engine.is_in_combat(uuid, now)
                && !is_exempt(uuid, PERM_EXEMPT_BLOCKCMD)
                && !cfg.combat_commands.is_allowed(text)
            {
                ev.cancel();
                send_msg(
                    &plugin.engine,
                    Some(uuid),
                    None,
                    "Command_Denied_InCombat",
                    &[],
                );
            } else if plugin.engine.is_newbie(uuid, now) {
                let root = text
                    .trim()
                    .trim_start_matches('/')
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if cfg.newbie_command_blacklist.contains(&root) {
                    ev.cancel();
                    send_msg(
                        &plugin.engine,
                        Some(uuid),
                        None,
                        "Newbie_Command_Blocked",
                        &[],
                    );
                }
            }
            Ok(())
        })?;

    load.on::<event::EntityDamage>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let cfg = plugin.engine.config();
            if cfg.ignore_no_damage_hits && ev.amount() <= 0.0 {
                return Ok(());
            }
            let victim = ev.entity();
            let attacker = ev.attacker();
            if attacker.is_nil() {
                return Ok(());
            }
            let victim_prof = plugin.engine.get_profile(victim);
            let attacker_prof = plugin.engine.get_profile(attacker);
            if victim_prof.is_none() || attacker_prof.is_none() {
                return Ok(());
            }
            let world_name = resolve_world_name(ev.world());
            let now = now_ms();

            match plugin.engine.can_attack(attacker, victim, &world_name, now) {
                Ok(()) => {
                    if !is_exempt(attacker, PERM_EXEMPT_TAG) && !is_exempt(victim, PERM_EXEMPT_TAG)
                    {
                        let a_name = attacker_prof.map(|p| p.row.name).unwrap_or_default();
                        let v_name = victim_prof.map(|p| p.row.name).unwrap_or_default();
                        let (a_new, v_new) = plugin
                            .engine
                            .tag_combat(attacker, &a_name, victim, &v_name, now, None);
                        if a_new {
                            send_msg(
                                &plugin.engine,
                                Some(attacker),
                                None,
                                "Tagged_Attacker",
                                &[("player", &v_name)],
                            );
                        }
                        if v_new {
                            send_msg(
                                &plugin.engine,
                                Some(victim),
                                None,
                                "Tagged_Defender",
                                &[("player", &a_name)],
                            );
                        }
                        if let Some(t) = plugin.engine.active_tag(attacker, now) {
                            update_bossbar_for(&plugin.bossbars, &plugin.engine, attacker, &t, now);
                        }
                        if let Some(t) = plugin.engine.active_tag(victim, now) {
                            update_bossbar_for(&plugin.bossbars, &plugin.engine, victim, &t, now);
                        }
                        snapshot_player_inventory(Arc::clone(&plugin.last_inventories), attacker);
                        snapshot_player_inventory(Arc::clone(&plugin.last_inventories), victim);
                    }
                }
                Err(reason) => {
                    ev.cancel();
                    let v_name = victim_prof.map(|p| p.row.name).unwrap_or_default();
                    let (key, repls): (&str, &[(&str, &str)]) = match reason {
                        AttackDenyReason::GlobalDisabled => ("Global_Protection", &[]),
                        AttackDenyReason::WorldDisabled => ("World_Protection", &[]),
                        AttackDenyReason::AttackerNewbie => ("Newbie_Protection_On_Hit", &[]),
                        AttackDenyReason::VictimNewbie => {
                            ("Newbie_Protection_Attacker", &[("player", &v_name)])
                        }
                        AttackDenyReason::AttackerPvpOff => ("Attack_Denied_You", &[]),
                        AttackDenyReason::VictimPvpOff => {
                            ("Attack_Denied_Other", &[("player", &v_name)])
                        }
                        AttackDenyReason::VictimRespawnProtected => {
                            ("Respawn_Protection_Other", &[("player", &v_name)])
                        }
                        AttackDenyReason::VictimTeleportProtected => {
                            ("Teleport_Protection_Other", &[("player", &v_name)])
                        }
                        AttackDenyReason::DuelModeThirdParty => ("Duel_Mode_Protection", &[]),
                    };
                    send_msg(&plugin.engine, Some(attacker), None, key, repls);
                }
            }
            Ok(())
        })?;

    load.on::<event::PlayerDeath>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            let victim = ev.player();
            let killer = ev.killer();
            let now = now_ms();
            let active_enemy = plugin.engine.active_tag(victim, now).map(|t| t.opponent);
            let effective_killer = if !killer.is_nil() {
                Some(killer)
            } else if plugin.engine.config().deaths_while_tagged_count_pvp {
                active_enemy.filter(|u| !u.is_nil())
            } else {
                None
            };

            if let Some(k) = effective_killer {
                let rec = plugin.engine.record_kill(k, victim, now);
                let cfg = plugin.engine.config();
                if cfg.kill_money_reward > 0.0 || cfg.kill_money_penalty > 0.0 {
                    let v_bal = Economy::balance(victim, "").unwrap_or(0.0);
                    let reward = compute_money_amount(cfg.kill_money_reward, v_bal);
                    let penalty = compute_money_amount(cfg.kill_money_penalty, v_bal);
                    if let Some(reward) = reward
                        && k.to_u128() != victim.to_u128()
                    {
                        if cfg.kill_money_steal {
                            // Atomic anti-minting invariant: withdraw from victim FIRST and
                            // only credit killer if the withdrawal actually succeeded.
                            match Economy::withdraw(victim, "", reward) {
                                Ok(out) if out.is_done() => {
                                    if let Err(err) = Economy::deposit(k, "", reward) {
                                        soulshale_plugin::warn!(
                                            "pvpcontrol: failed to credit stolen reward {reward} to killer {k:?}: {err}"
                                        );
                                        let _ = Economy::deposit(victim, "", reward);
                                    }
                                }
                                Ok(_) => {}
                                Err(err) => {
                                    soulshale_plugin::warn!(
                                        "pvpcontrol: steal withdraw {reward} failed from victim {victim:?}: {err}"
                                    );
                                }
                            }
                        } else if let Err(err) = Economy::deposit(k, "", reward) {
                            soulshale_plugin::warn!(
                                "pvpcontrol: kill reward deposit {reward} failed for killer {k:?}: {err}"
                            );
                        }
                    }
                    if let Some(penalty) = penalty
                        && !cfg.kill_money_steal
                        && let Err(err) = Economy::withdraw(victim, "", penalty)
                    {
                        soulshale_plugin::warn!(
                            "pvpcontrol: kill penalty withdraw {penalty} failed for victim {victim:?}: {err}"
                        );
                    }
                }
                match rec.abuse {
                    KillAbuseVerdict::Warn => {
                        send_msg(&plugin.engine, Some(k), None, "Kill_Abuse_Warning", &[]);
                    }
                    KillAbuseVerdict::Punish => {
                        let k_name = plugin
                            .engine
                            .get_profile(k)
                            .map(|p| p.row.name)
                            .or_else(|| Player::new(k).name().ok())
                            .unwrap_or_default();
                        let v_name = plugin
                            .engine
                            .get_profile(victim)
                            .map(|p| p.row.name)
                            .or_else(|| Player::new(victim).name().ok())
                            .unwrap_or_default();
                        if is_safe_player_name(&k_name) {
                            let safe_v = if is_safe_player_name(&v_name) {
                                v_name.as_str()
                            } else {
                                "unknown"
                            };
                            let prefix = plugin.engine.messages().prefix().to_owned();
                            for tpl in &cfg.anti_kill_abuse.commands_on_abuse {
                                let cmd = tpl
                                    .replace("{player}", &k_name)
                                    .replace("{victim}", safe_v)
                                    .replace("{prefix}", &prefix);
                                if let Some(text) = cmd.strip_prefix("announce ") {
                                    let _ = soulshale_plugin::server::broadcast(Text::legacy(
                                        &colorize_legacy(text),
                                    ));
                                } else if !cmd.trim().is_empty()
                                    && let Err(err) = soulshale_plugin::run_console(&cmd)
                                {
                                    soulshale_plugin::warn!(
                                        "pvpcontrol: abuse command '{cmd}' failed: {err}"
                                    );
                                }
                            }
                        }
                    }
                    KillAbuseVerdict::Clean => {}
                }
            }
            Ok(())
        })?;

    Ok(())
}

soulshale_plugin::export_plugin!(concurrent PvPControl);

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};
    use std::path::Path;

    use abi_support::service::validate_table_header;
    use soulshale_abi::{Bool, status};

    use crate::config::{Messages, PluginHooksConfig, PvpConfig, load_from_dir};
    use crate::engine::{PvpEngine, ToggleOutcome};
    use crate::placeholders::resolve_placeholder;
    use crate::service::{
        PVPCONTROL_SERVICE_V1, PvpControlServiceV1, SERVICE_PVPCONTROL_V1, set_global_engine,
    };
    use crate::storage::{ForcePvp, PvpStore, parse_uuid, uuid_to_dashed};

    fn uid(n: u64) -> Uuid {
        Uuid {
            hi: 0xabcd_0001,
            lo: n,
        }
    }

    fn make_engine(cfg: PvpConfig) -> PvpEngine {
        let store = PvpStore::open_in_memory().expect("in-memory sqlite");
        PvpEngine::from_parts(
            PathBuf::from("test_data"),
            PathBuf::from("test_cfg"),
            cfg,
            Messages::default(),
            PluginHooksConfig::default(),
            store,
            Vec::new(),
        )
    }

    #[test]
    fn real_lab_pvpmanager_db_and_configs_readonly() {
        let lab_dir = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\PvPManager");
        if !lab_dir.join("database.db").is_file() {
            return;
        }

        // Verify config.yml + messages.properties + plugin-hooks.yml parse cleanly
        let loaded = load_from_dir(lab_dir);
        assert!(
            loaded.warnings.is_empty(),
            "unexpected config warnings: {:?}",
            loaded.warnings
        );
        assert_eq!(loaded.config.combat_tag_time_secs, 15);
        assert!(loaded.config.combat_tag_enabled);
        assert!(loaded.config.newbie_enabled);
        assert_eq!(loaded.config.newbie_time_secs, 600);
        assert!(loaded.config.default_pvp);
        assert_eq!(loaded.config.pvp_toggle_cooldown_secs, 15);
        assert_eq!(loaded.config.config_version, 208);
        assert!(loaded.messages.len() >= 60);
        assert!(loaded.messages.raw("Tagged_Attacker").is_some());
        assert!(loaded.hooks.protect_afk);

        // Verify real pmr_users rows strictly read-only (>= 21 tolerates live-lab growth)
        let store = PvpStore::open_read_only(&lab_dir.join("database.db"))
            .expect("open lab database read-only");
        let count = store.count_users().expect("count users");
        assert!(count >= 21, "expected >= 21 pmr_users rows, got {count}");
        assert_eq!(store.schema_version().expect("schema version"), Some(1));
        let users = store.list_users().expect("list users");
        assert!(users.len() >= 21, "expected >= 21 pmr_users rows, got {}", users.len());
        assert!(users.iter().any(|u| u.name == "FDxMinh"));
        let sample = &users[0];
        let parsed = parse_uuid(&sample.uuid).expect("valid UUID");
        assert_eq!(uuid_to_dashed(parsed), sample.uuid.to_ascii_lowercase());
    }

    #[test]
    fn combat_tag_expiry_and_combat_log() {
        let cfg = PvpConfig {
            combat_tag_time_secs: 10,
            ..Default::default()
        };
        let engine = make_engine(cfg);
        let a = uid(1);
        let b = uid(2);
        engine.on_player_join(a, "Alice", "world", 1_000);
        engine.on_player_join(b, "Bob", "world", 1_000);
        engine.remove_newbie(a, 1_000);
        engine.remove_newbie(b, 1_000);

        let (a_new, b_new) = engine.tag_combat(a, "Alice", b, "Bob", 1_000, None);
        assert!(a_new && b_new);
        assert!(engine.is_in_combat(a, 5_000));
        assert_eq!(
            engine.active_tag(a, 5_000).expect("tag").remaining_secs(5_000),
            6
        );

        // Logout while tagged produces combat-log event
        let cl = engine
            .on_player_leave(a, "Alice", 5_000, false)
            .expect("combat log");
        assert!(cl.punish);
        assert_eq!(cl.opponent_name, "Bob");
        assert_eq!(cl.remaining_secs, 6);

        // Expiry clears Bob's tag
        let (expired, _) = engine.tick(12_000);
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].0.to_u128(), b.to_u128());
        assert!(!engine.is_in_combat(b, 12_000));
    }

    #[test]
    fn newbie_protection_and_toggle_cooldown() {
        let cfg = PvpConfig {
            newbie_enabled: true,
            newbie_time_secs: 60,
            pvp_toggle_cooldown_secs: 15,
            ..Default::default()
        };
        let engine = make_engine(cfg);
        let a = uid(10);
        let b = uid(11);
        engine.on_player_join(a, "NewbieA", "world", 10_000);
        engine.on_player_join(b, "VetB", "world", 10_000);
        engine.remove_newbie(b, 10_000);

        assert!(engine.is_newbie(a, 10_000));
        assert_eq!(
            engine.can_attack(b, a, "world", 10_000),
            Err(AttackDenyReason::VictimNewbie)
        );
        assert_eq!(
            engine.can_attack(a, b, "world", 10_000),
            Err(AttackDenyReason::AttackerNewbie)
        );

        engine.remove_newbie(a, 10_000);
        assert_eq!(engine.can_attack(b, a, "world", 10_000), Ok(()));

        // Toggle off works, immediate re-toggle hits cooldown
        assert_eq!(
            engine.toggle_pvp(a, Some(false), 10_000, false),
            ToggleOutcome::Changed(false)
        );
        assert_eq!(
            engine.toggle_pvp(a, Some(true), 12_000, false),
            ToggleOutcome::Cooldown(13)
        );
        assert_eq!(
            engine.toggle_pvp(a, Some(true), 26_000, false),
            ToggleOutcome::Changed(true)
        );

        // World forcepvp override
        engine.set_world_rule("arena", ForcePvp::On);
        engine.set_player_world(a, "arena");
        assert_eq!(
            engine.toggle_pvp(a, Some(false), 50_000, true),
            ToggleOutcome::WorldForceOn
        );
        engine.set_world_rule("spawn", ForcePvp::Off);
        engine.set_player_world(a, "spawn");
        assert_eq!(
            engine.can_attack(b, a, "spawn", 50_000),
            Err(AttackDenyReason::WorldDisabled)
        );
    }

    #[test]
    fn kills_deaths_kdr_and_kill_abuse() {
        let mut cfg = PvpConfig::default();
        cfg.anti_kill_abuse.enabled = true;
        cfg.anti_kill_abuse.max_kills = 3;
        cfg.anti_kill_abuse.time_limit_secs = 20;
        cfg.anti_kill_abuse.warn_before = true;
        let engine = make_engine(cfg);
        let k = uid(20);
        let v = uid(21);
        engine.on_player_join(k, "Killer", "world", 1_000);
        engine.on_player_join(v, "Victim", "world", 1_000);

        assert_eq!(engine.record_kill(k, v, 1_000).abuse, KillAbuseVerdict::Clean);
        assert_eq!(engine.record_kill(k, v, 2_000).abuse, KillAbuseVerdict::Clean);
        assert_eq!(engine.record_kill(k, v, 3_000).abuse, KillAbuseVerdict::Warn);
        let fourth = engine.record_kill(k, v, 4_000);
        assert_eq!(fourth.abuse, KillAbuseVerdict::Punish);
        assert_eq!(fourth.killer_kills, 4);
        assert_eq!(fourth.victim_deaths, 4);
        assert_eq!(fourth.killer_streak, 4);

        let kp = engine.get_profile(k).expect("killer profile");
        assert!((kp.kdr() - 4.0).abs() < f64::EPSILON);
    }

    #[test]
    fn placeholders_and_c_abi_service() {
        let cfg = PvpConfig {
            newbie_enabled: false,
            ..Default::default()
        };
        let engine = Arc::new(make_engine(cfg));
        let a = uid(30);
        let b = uid(31);
        engine.on_player_join(a, "Alpha", "world", 1_000);
        engine.on_player_join(b, "Beta", "world", 1_000);
        engine.tag_combat(a, "Alpha", b, "Beta", 1_000, Some(12));
        engine.record_kill(a, b, 1_000);
        engine.tag_combat(a, "Alpha", b, "Beta", 1_000, Some(12));

        assert_eq!(
            resolve_placeholder(&engine, Some(a), "in_combat", 2_000).as_deref(),
            Some("true")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(a), "combat_timeleft", 2_000).as_deref(),
            Some("11")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(a), "pvp_status", 2_000).as_deref(),
            Some("true")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(a), "is_newbie", 2_000).as_deref(),
            Some("false")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(a), "newbie_timeleft", 2_000).as_deref(),
            Some("0")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(a), "kills", 2_000).as_deref(),
            Some("1")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(a), "deaths", 2_000).as_deref(),
            Some("0")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(a), "kdr", 2_000).as_deref(),
            Some("1.00")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(a), "combat_tag_opponent", 2_000).as_deref(),
            Some("Beta")
        );

        // ABI header layout & service callbacks
        assert_eq!(offset_of!(PvpControlServiceV1, header), 0);
        assert!(size_of::<PvpControlServiceV1>() > size_of::<abi_support::service::ServiceHeader>());
        assert_eq!(SERVICE_PVPCONTROL_V1, "pvpcontrol.v1");
        let raw_ptr = (&raw const PVPCONTROL_SERVICE_V1).cast::<std::ffi::c_void>();
        // SAFETY: `PVPCONTROL_SERVICE_V1` is a valid `'static` service table with header at offset 0.
        let validated = unsafe {
            validate_table_header::<PvpControlServiceV1>(
                raw_ptr,
                PVPCONTROL_SERVICE_V1.header.version,
                1,
            )
        };
        assert!(validated.is_some());

        set_global_engine(Arc::clone(&engine));
        let mut out: Bool = 0;
        assert_eq!(
            (PVPCONTROL_SERVICE_V1.is_pvp_enabled)(a, &raw mut out),
            status::OK
        );
        assert_eq!(out, 1);
        assert_eq!(
            (PVPCONTROL_SERVICE_V1.is_newbie)(a, &raw mut out),
            status::OK
        );
        assert_eq!(out, 0);
        assert_eq!(
            (PVPCONTROL_SERVICE_V1.is_in_combat)(a, &raw mut out),
            status::OK
        );
        assert_eq!(out, 0); // now_ms() is far past 13_000
    }

    #[test]
    fn command_blocking_actionbar_and_sqlite_wal_persistence() {
        let cfg = PvpConfig::default();
        assert!(cfg.combat_commands.is_allowed("/msg Bob hi"));
        assert!(cfg.combat_commands.is_allowed("tell Bob hi"));
        assert!(!cfg.combat_commands.is_allowed("/spawn"));
        assert!(!cfg.combat_commands.is_allowed("/home base"));

        let engine = make_engine(cfg);
        let a = uid(40);
        let b = uid(41);
        engine.on_player_join(a, "Warrior", "world", 1_000);
        engine.on_player_join(b, "Rival", "world", 1_000);
        engine.tag_combat(a, "Warrior", b, "Rival", 1_000, Some(15));

        let tag = engine.active_tag(a, 8_500).expect("active tag");
        let bar = engine.format_actionbar(&tag, 8_500);
        assert!(bar.contains("COMBAT"));
        assert!(bar.contains("Rival"));

        // Verify SQLite upsert & cleanup_inactive roundtrip
        let row = engine
            .store()
            .get_user(&uuid_to_dashed(a))
            .expect("query")
            .expect("row");
        assert_eq!(row.name, "Warrior");
        assert_eq!(engine.store().cleanup_inactive(5_000).expect("cleanup"), 2);
    }

    #[test]
    fn duel_mode_respawn_protection_and_override() {
        let cfg = PvpConfig {
            duel_mode: true,
            newbie_enabled: false,
            ..Default::default()
        };
        let engine = make_engine(cfg);
        let a = uid(50);
        let b = uid(51);
        let c = uid(52);
        engine.on_player_join(a, "P1", "world", 1_000);
        engine.on_player_join(b, "P2", "world", 1_000);
        engine.on_player_join(c, "ThirdParty", "world", 1_000);

        engine.tag_combat(a, "P1", b, "P2", 1_000, Some(15));
        assert_eq!(
            engine.can_attack(c, b, "world", 2_000),
            Err(AttackDenyReason::DuelModeThirdParty)
        );
        // Admin override bypasses duel mode & respawn protection
        assert!(engine.toggle_override(c));
        assert_eq!(engine.can_attack(c, b, "world", 2_000), Ok(()));
        assert!(!engine.toggle_override(c));

        engine.on_player_respawn(a, 5_000);
        assert_eq!(
            engine.can_attack(b, a, "world", 6_000),
            Err(AttackDenyReason::VictimRespawnProtected)
        );
        assert_eq!(engine.can_attack(b, a, "world", 9_000), Ok(()));
    }

    #[test]
    fn money_amount_validation_and_history_eviction_and_wallclock_grant() {
        assert_eq!(compute_money_amount(f64::NAN, 100.0), None);
        assert_eq!(compute_money_amount(f64::INFINITY, 100.0), None);
        assert_eq!(compute_money_amount(-5.0, 100.0), None);
        assert_eq!(compute_money_amount(0.0, 100.0), None);
        assert_eq!(compute_money_amount(0.1, 100.0), Some(10.0));
        assert_eq!(compute_money_amount(25.0, 100.0), Some(25.0));
        assert_eq!(compute_money_amount(0.5, f64::NAN), None);
        assert!(is_safe_player_name("Alex_99"));
        assert!(!is_safe_player_name("Alex;op Alex"));

        let mut cfg = PvpConfig::default();
        cfg.anti_kill_abuse.enabled = true;
        cfg.anti_kill_abuse.max_kills = 5;
        cfg.anti_kill_abuse.time_limit_secs = 10;
        let engine = make_engine(cfg);
        let a = uid(70);
        let b = uid(71);
        engine.on_player_join(a, "A", "world", 1_000);
        engine.on_player_join(b, "B", "world", 1_000);
        engine.record_kill(a, b, 1_000);
        assert_eq!(engine.kill_history_counts(), (1, 0));

        // Real elapsed wall-clock decrement on pvpgrant_timeleft
        engine.grant_protection(a, 1, 1_000); // 60_000ms
        engine.tick(1_000); // initialize last_tick_ms
        engine.tick(6_000); // elapsed = 5_000ms
        let prof = engine.get_profile(a).expect("profile");
        assert_eq!(prof.row.pvpgrant_timeleft, 55_000);

        // Leave evicts kill_history entries involving leaving player
        engine.on_player_leave(b, "B", 6_000, false);
        assert_eq!(engine.kill_history_counts(), (0, 0));
    }
}
