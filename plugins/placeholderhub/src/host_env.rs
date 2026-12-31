//! Live Soulshale host implementation of [`ResolveEnv`], player snapshot refresher,
//! thread-local re-entrancy guard for delegated `soulshale.services` lookups, and
//! host memory telemetry.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::Instant;

use dashmap::DashMap;
use soulshale_plugin::abi::players::{client_flag, player_flag};
use soulshale_plugin::abi::server::tick_flag;
use soulshale_plugin::abi::services::{ProtectionQuery, protection_action};
use soulshale_plugin::abi::{BlockPos, Uuid as AbiUuid, WorldHandle};
use soulshale_plugin::prelude::*;
use soulshale_plugin::services::{GroupValue, Groups, Holder};
use soulshale_plugin::{Player, World, raw, server};
use uuid::Uuid;

use crate::registry::{
    ArmorItemSnapshot, GroupField, PlayerSnapshot, ProtectionKind, ResolveEnv, ServerMetrics,
    TeamSnapshot, WorldSnapshot,
};

/// Key vanilla statistics pre-cached into every player snapshot (covers DeluxeMenus + common HUDs).
pub const TRACKED_STATS: &[&str] = &[
    "minecraft:custom:minecraft:play_time",
    "minecraft:custom:minecraft:deaths",
    "minecraft:custom:minecraft:mob_kills",
    "minecraft:custom:minecraft:player_kills",
    "minecraft:custom:minecraft:jump",
    "minecraft:custom:minecraft:damage_dealt",
    "minecraft:custom:minecraft:damage_taken",
    "minecraft:custom:minecraft:leave_game",
    "minecraft:custom:minecraft:sleep_in_bed",
    "minecraft:custom:minecraft:fish_caught",
    "minecraft:custom:minecraft:animals_bred",
    "minecraft:custom:minecraft:traded_with_villager",
    "minecraft:custom:minecraft:walk_one_cm",
    "minecraft:custom:minecraft:sprint_one_cm",
    "minecraft:custom:minecraft:fly_one_cm",
    "minecraft:custom:minecraft:swim_one_cm",
    "minecraft:custom:minecraft:boat_one_cm",
    "minecraft:custom:minecraft:fall_one_cm",
];

thread_local! {
    static ACTIVE_EXTERNAL_KEYS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn to_abi_uuid(u: Uuid) -> AbiUuid {
    AbiUuid::from_u128(u.as_u128())
}

fn from_abi_uuid(u: AbiUuid) -> Uuid {
    Uuid::from_u128(u.to_u128())
}

fn read_abi_str(s: soulshale_plugin::abi::Str) -> String {
    if s.ptr.is_null() || s.len == 0 {
        return String::new();
    }
    // SAFETY: Host passes valid UTF-8 strings for the duration of the callback.
    let bytes = unsafe { std::slice::from_raw_parts(s.ptr, s.len) };
    std::str::from_utf8(bytes).unwrap_or("").to_owned()
}

fn extract_json_plain_text(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) {
        return flatten_json_text(&v);
    }
    trimmed.to_owned()
}

fn flatten_json_text(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(arr) => arr.iter().map(flatten_json_text).collect(),
        serde_json::Value::Object(map) => {
            let mut out = String::new();
            if let Some(t) = map.get("text").and_then(serde_json::Value::as_str) {
                out.push_str(t);
            }
            if let Some(extra) = map.get("extra").and_then(serde_json::Value::as_array) {
                for child in extra {
                    out.push_str(&flatten_json_text(child));
                }
            }
            out
        }
        _ => String::new(),
    }
}

/// Live host environment backed by `DashMap<Uuid, PlayerSnapshot>` + thread-safe Soulshale calls.
#[derive(Debug)]
pub struct HostEnv {
    snapshots: DashMap<Uuid, PlayerSnapshot>,
    started_at: Instant,
}

impl Default for HostEnv {
    fn default() -> Self {
        Self::new()
    }
}

impl HostEnv {
    pub fn new() -> Self {
        Self {
            snapshots: DashMap::new(),
            started_at: Instant::now(),
        }
    }

    /// Removes a player's cached snapshot on quit to prevent memory leaks.
    pub fn remove_player(&self, uuid: Uuid) {
        self.snapshots.remove(&uuid);
    }

    /// Updates a player's context-requiring snapshot fields on the player's owner thread.
    pub fn refresh_player(&self, ctx: &Ctx<'_>, abi_uuid: AbiUuid) {
        let uuid = from_abi_uuid(abi_uuid);
        let mut snap = self
            .snapshots
            .get(&uuid)
            .map(|r| r.clone())
            .unwrap_or_default();

        self.fill_thread_safe_player(abi_uuid, &mut snap);

        let pm = ctx.player(abi_uuid);
        if let Ok(state) = pm.state() {
            snap.x = state.pos.x;
            snap.y = state.pos.y;
            snap.z = state.pos.z;
            snap.yaw = state.yaw;
            snap.pitch = state.pitch;
            snap.on_ground = (state.flags & player_flag::ON_GROUND) != 0;
            snap.sprinting = (state.flags & player_flag::SPRINTING) != 0;
            snap.sneaking = (state.flags & player_flag::SNEAKING) != 0;
            snap.swimming = (state.flags & player_flag::SWIMMING) != 0;
            snap.gliding = (state.flags & player_flag::FALL_FLYING) != 0;
            if (state.flags & player_flag::DETAILED) != 0 {
                snap.flying = (state.flags & player_flag::FLYING) != 0;
            }
        }

        let ent = pm.entity();
        if let Ok(v) = ent.health() {
            snap.health = v;
        }
        if let Ok(v) = ent.max_health() {
            snap.max_health = v;
        }
        if let Ok(v) = ent.absorption() {
            snap.absorption = v;
        }
        if let Ok(v) = ent.air() {
            snap.air = v;
        }
        if let Ok(v) = pm.food() {
            snap.food = v;
        }
        if let Ok(v) = pm.saturation() {
            snap.saturation = v;
        }
        if let Ok(v) = pm.xp_level() {
            snap.xp_level = v;
        }
        if let Ok(v) = pm.xp_progress() {
            snap.xp_progress = v;
        }
        if let Ok(v) = pm.xp_total() {
            snap.xp_total = v;
        }
        if let Ok(v) = pm.game_mode() {
            snap.gamemode = v.clamp(0, 3) as u32;
        }
        if let Ok(v) = pm.flying() {
            snap.flying = v;
        }
        if let Ok(v) = pm.may_fly() {
            snap.may_fly = v;
        }
        if let Ok(v) = pm.walk_speed() {
            snap.walk_speed = v;
        }
        if let Ok(v) = pm.fly_speed() {
            snap.fly_speed = v;
        }
        if let Ok(v) = pm.selected_slot() {
            snap.selected_slot = v;
        }
        if let Ok(v) = pm.time() {
            snap.player_time = v;
        }
        if let Ok(v) = pm.time_fixed() {
            snap.player_time_fixed = v;
        }
        if let Ok(v) = pm.weather() {
            snap.player_weather = v;
        }

        // Equipment & armor slots.
        snap.main_hand = read_slot(ctx, abi_uuid, "weapon.mainhand");
        snap.off_hand = read_slot(ctx, abi_uuid, "weapon.offhand");
        snap.armor = [
            read_slot(ctx, abi_uuid, "armor.head"),
            read_slot(ctx, abi_uuid, "armor.chest"),
            read_slot(ctx, abi_uuid, "armor.legs"),
            read_slot(ctx, abi_uuid, "armor.feet"),
        ];

        // Count empty main inventory slots (0..36).
        let mut empty = 0u32;
        for idx in 0..36 {
            let slot_name = format!("container.{idx}");
            match raw::inventories::slot(ctx, abi_uuid, &slot_name) {
                Ok(h) => {
                    let st = ItemStack::from_handle(h);
                    if st.is_empty() {
                        empty += 1;
                    }
                }
                Err(_) => break,
            }
        }
        snap.empty_slots = empty;

        // Tracked vanilla statistics (critical for DeluxeMenus JS checks).
        let mut stats: HashMap<String, i32> = snap.stats;
        for &stat_key in TRACKED_STATS {
            if let Ok(val) = pm.statistic(stat_key) {
                stats.insert(stat_key.to_owned(), val);
            }
        }
        snap.stats = stats;

        // World biome & light level at player feet.
        if let Ok(info) = Player::new(abi_uuid).info() {
            let wm = ctx.world(info.world);
            let pos = BlockPos {
                x: snap.x.floor() as i32,
                y: snap.y.floor() as i32,
                z: snap.z.floor() as i32,
            };
            if let Ok(biome) = wm.biome(pos)
                && let Ok(name) = biome.name()
            {
                snap.biome = name;
            }
            if let Ok(light) = wm.light(pos) {
                snap.light_block = light.block as i32;
                snap.light_sky = light.sky as i32;
            }
        }

        // Advancement progress snapshot.
        if let Ok(adv_list) = raw::strings(raw::advancements::list) {
            snap.total_advancements = adv_list.len();
            let mut done = HashSet::new();
            for key in adv_list {
                if pm.advancement_done(&key).unwrap_or(false) {
                    done.insert(key);
                }
            }
            snap.advancements_done = done;
        }

        self.snapshots.insert(uuid, snap);
    }

    /// Refreshes a single advancement completion mark quickly on event.
    pub fn mark_advancement_done(&self, abi_uuid: AbiUuid, key: &str) {
        let uuid = from_abi_uuid(abi_uuid);
        if let Some(mut entry) = self.snapshots.get_mut(&uuid) {
            entry.advancements_done.insert(key.to_owned());
        }
    }

    fn fill_thread_safe_player(&self, abi_uuid: AbiUuid, snap: &mut PlayerSnapshot) {
        let player = Player::new(abi_uuid);
        if let Ok(name) = player.name() {
            snap.name = name;
        }
        if let Ok(dn) = raw::players::display_name(abi_uuid) {
            snap.display_name = extract_json_plain_text(&dn);
        }
        if let Ok(ln) = raw::players::list_name(abi_uuid) {
            snap.list_name = extract_json_plain_text(&ln);
        }
        if let Ok(info) = player.info() {
            snap.gamemode = info.game_mode;
            snap.op_level = info.op_level;
            snap.ping = info.ping;
            if let Some(w_name) = world_name_from_handle(info.world) {
                snap.world = w_name;
            }
        }
        if let Ok(pos) = player.position() {
            snap.x = pos.pos.x;
            snap.y = pos.pos.y;
            snap.z = pos.pos.z;
            snap.yaw = pos.yaw;
            snap.pitch = pos.pitch;
            if let Some(w_name) = world_name_from_handle(pos.world) {
                snap.world = w_name;
            }
        }
        let _ = player.client(|ci| {
            snap.edition = ci.edition;
            snap.protocol = ci.protocol;
            snap.client_version = read_abi_str(ci.version);
            snap.brand = read_abi_str(ci.brand);
            snap.ip = read_abi_str(ci.address);
            let _ = ci.flags & client_flag::TRANSLATED;
        });
        if let Ok(pt) = raw::players::play_times(abi_uuid) {
            snap.played_before = pt.played_before != 0;
            snap.first_played_ms = pt.first_played;
            snap.last_played_ms = pt.last_login;
        }
    }
}

fn read_slot(ctx: &Ctx<'_>, player: AbiUuid, slot_name: &str) -> ArmorItemSnapshot {
    let Ok(handle) = raw::inventories::slot(ctx, player, slot_name) else {
        return ArmorItemSnapshot::default();
    };
    let stack = ItemStack::from_handle(handle);
    if stack.is_empty() {
        return ArmorItemSnapshot::default();
    }
    let id = stack
        .kind()
        .ok()
        .and_then(|k| k.name().ok())
        .unwrap_or_else(|| "minecraft:air".to_owned());
    let count = stack.count().unwrap_or(1);
    let display_name = stack
        .component("minecraft:custom_name")
        .ok()
        .map(|s| extract_json_plain_text(&s))
        .unwrap_or_default();
    let damage = stack
        .component("minecraft:damage")
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .unwrap_or(0);
    let max_damage = stack
        .component("minecraft:max_damage")
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .unwrap_or(0);

    ArmorItemSnapshot {
        id,
        display_name,
        count,
        damage,
        max_damage,
    }
}

fn world_name_from_handle(handle: WorldHandle) -> Option<String> {
    let mut name = None;
    let _ = World(handle).info(|info| {
        name = Some(read_abi_str(info.folder));
    });
    name
}

fn build_world_snapshot(w: World) -> Option<WorldSnapshot> {
    let mut snap = WorldSnapshot::default();
    w.info(|info| {
        snap.name = read_abi_str(info.folder);
        snap.dimension = read_abi_str(info.dimension);
        snap.environment = info.environment;
        snap.seed = info.seed;
        snap.min_y = info.min_y;
        snap.height = info.height;
    })
    .ok()?;
    if let Ok(t) = w.time() {
        snap.time = t;
    }
    if let Ok(weather) = w.weather() {
        snap.weather = weather.weather;
        snap.raining = weather.raining != 0;
        snap.thundering = weather.thundering != 0;
    }
    snap.players = Player::online()
        .map(|list| {
            list.into_iter()
                .filter(|p| {
                    p.info().is_ok_and(|i| {
                        (i.world.index, i.world.generation) == (w.0.index, w.0.generation)
                    })
                })
                .count() as u32
        })
        .unwrap_or(0);
    snap.difficulty = "NORMAL".to_owned();
    Some(snap)
}

#[cfg(windows)]
fn host_memory_bytes() -> (u64, u64, u64, u64) {
    #[repr(C)]
    struct MemoryStatusEx {
        length: u32,
        memory_load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page_file: u64,
        avail_page_file: u64,
        total_virtual: u64,
        avail_virtual: u64,
        avail_extended_virtual: u64,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalMemoryStatusEx(buffer: *mut MemoryStatusEx) -> i32;
    }
    let mut status = MemoryStatusEx {
        length: std::mem::size_of::<MemoryStatusEx>() as u32,
        memory_load: 0,
        total_phys: 0,
        avail_phys: 0,
        total_page_file: 0,
        avail_page_file: 0,
        total_virtual: 0,
        avail_virtual: 0,
        avail_extended_virtual: 0,
    };
    // SAFETY: `status.length` is initialized to the exact struct size as required by Win32.
    let ok = unsafe { GlobalMemoryStatusEx(&raw mut status) };
    if ok != 0 {
        let used = status.total_phys.saturating_sub(status.avail_phys);
        (used, status.avail_phys, status.total_phys, status.total_phys)
    } else {
        (0, 0, 0, 0)
    }
}

#[cfg(not(windows))]
fn host_memory_bytes() -> (u64, u64, u64, u64) {
    (0, 0, 0, 0)
}

impl ResolveEnv for HostEnv {
    fn player_snapshot(&self, uuid: Uuid) -> Option<PlayerSnapshot> {
        let abi_u = to_abi_uuid(uuid);
        let mut snap = self
            .snapshots
            .get(&uuid)
            .map(|r| r.clone())
            .unwrap_or_default();
        self.fill_thread_safe_player(abi_u, &mut snap);
        if snap.name.is_empty() && !self.is_online(uuid) {
            return None;
        }
        Some(snap)
    }

    fn online_players(&self) -> Vec<(Uuid, String, String)> {
        Player::online()
            .unwrap_or_default()
            .into_iter()
            .map(|p| {
                let name = p.name().unwrap_or_default();
                let world = p
                    .info()
                    .ok()
                    .and_then(|i| world_name_from_handle(i.world))
                    .unwrap_or_default();
                (from_abi_uuid(p.uuid()), name, world)
            })
            .collect()
    }

    fn is_online(&self, uuid: Uuid) -> bool {
        Player::new(to_abi_uuid(uuid)).name().is_ok()
    }

    fn has_permission(&self, uuid: Uuid, node: &str) -> Option<bool> {
        Player::new(to_abi_uuid(uuid)).has_permission(node).ok()
    }

    fn world_info(&self, name: &str) -> Option<WorldSnapshot> {
        let target = World::find(name).ok().or_else(|| {
            World::all().ok()?.into_iter().find(|w| {
                let mut found = false;
                let _ = w.info(|i| {
                    let folder = read_abi_str(i.folder);
                    let dim = read_abi_str(i.dimension);
                    found = folder.eq_ignore_ascii_case(name) || dim.eq_ignore_ascii_case(name);
                });
                found
            })
        })?;
        build_world_snapshot(target)
    }

    fn all_worlds(&self) -> Vec<WorldSnapshot> {
        World::all()
            .unwrap_or_default()
            .into_iter()
            .filter_map(build_world_snapshot)
            .collect()
    }

    fn server_metrics(&self) -> ServerMetrics {
        let stats = server::stats().ok();
        let ver = server::version().ok();
        let (tps_1, tps_5, tps_15, mspt_min, mspt_max, mspt_median, mspt_p95) = {
            let w1 = raw::server::tick_window(1200, 95.0).ok();
            let w5 = raw::server::tick_window(6000, 95.0).ok();
            let w15 = raw::server::tick_window(18000, 95.0).ok();
            let base = stats.as_ref().map(|s| s.tps).unwrap_or(20.0);
            let base_mspt = stats.as_ref().map(|s| s.mspt).unwrap_or(0.0);
            (
                w1.as_ref().map(|w| w.tps).unwrap_or(base),
                w5.as_ref().map(|w| w.tps).unwrap_or(base),
                w15.as_ref().map(|w| w.tps).unwrap_or(base),
                w1.as_ref().map(|w| w.min).unwrap_or(base_mspt),
                w1.as_ref().map(|w| w.max).unwrap_or(base_mspt),
                w1.as_ref().map(|w| w.median).unwrap_or(base_mspt),
                w1.as_ref().map(|w| w.p95).unwrap_or(base_mspt),
            )
        };
        let (ram_used, ram_free, ram_total, ram_max) = host_memory_bytes();
        let unique_joins = {
            let mut count = 0usize;
            let _ = raw::players::known(&mut |_| count += 1);
            count
        };
        let paused = raw::server::tick_state()
            .map(|f| (f & tick_flag::PAUSED) != 0)
            .unwrap_or(false);
        let whitelist_on = raw::server::whitelist_enforced().unwrap_or(false);
        let motd = server::motd()
            .ok()
            .map(|t| extract_json_plain_text(t.as_str()))
            .unwrap_or_default();

        ServerMetrics {
            online: stats.as_ref().map(|s| s.online).unwrap_or(0),
            max_players: stats.as_ref().map(|s| s.max_players).unwrap_or(20),
            tick: stats.as_ref().map(|s| s.tick).unwrap_or(0),
            tps: stats.as_ref().map(|s| s.tps).unwrap_or(20.0),
            tps_1,
            tps_5,
            tps_15,
            mspt: stats.as_ref().map(|s| s.mspt).unwrap_or(0.0),
            mspt_min,
            mspt_max,
            mspt_median,
            mspt_p95,
            tick_rate: stats.as_ref().map(|s| s.tick_rate).unwrap_or(20.0),
            ram_used_bytes: ram_used,
            ram_free_bytes: ram_free,
            ram_total_bytes: ram_total,
            ram_max_bytes: ram_max,
            uptime_secs: self.started_at.elapsed().as_secs(),
            version: ver.as_ref().map(|v| v.game.clone()).unwrap_or_default(),
            protocol: ver.as_ref().map(|v| v.protocol).unwrap_or(0),
            software: ver
                .as_ref()
                .map(|v| v.software.clone())
                .unwrap_or_else(|| "Soulshale".to_owned()),
            software_version: ver
                .as_ref()
                .map(|v| v.software_version.clone())
                .unwrap_or_default(),
            motd,
            unique_joins,
            whitelist_on,
            paused,
        }
    }

    fn team_of(&self, holder: &str) -> Option<TeamSnapshot> {
        let team_name = raw::scoreboard::team_of(holder).ok()?;
        if team_name.is_empty() {
            return None;
        }
        let mut snap = None;
        let _ = raw::scoreboard::team(&team_name, &mut |info| {
            snap = Some(TeamSnapshot {
                name: read_abi_str(info.name),
                display_name: extract_json_plain_text(&read_abi_str(info.display_name)),
                prefix: extract_json_plain_text(&read_abi_str(info.prefix)),
                suffix: extract_json_plain_text(&read_abi_str(info.suffix)),
                color: read_abi_str(info.color),
                friendly_fire: info.friendly_fire != 0,
                collision_rule: read_abi_str(info.collision_rule),
                nametag_visibility: read_abi_str(info.nametag_visibility),
                member_count: info.members.len,
            });
        });
        snap
    }

    fn current_tick(&self) -> u64 {
        server::stats()
            .map(|s| s.tick)
            .unwrap_or_else(|_| self.started_at.elapsed().as_millis() as u64 / 50)
    }

    fn unix_timestamp_ms(&self) -> i64 {
        chrono::Utc::now().timestamp_millis()
    }

    fn external_placeholder(
        &self,
        namespace: &str,
        params: &str,
        player: Option<Uuid>,
    ) -> Option<String> {
        let key = format!("{}:{params}", namespace.to_ascii_lowercase());
        // Guard against re-entrant cycles on the same external namespace:params while allowing
        // legitimate nested lookups into distinct external namespaces (up to depth 8).
        let can_enter = ACTIVE_EXTERNAL_KEYS.with(|stack| {
            let mut s = stack.borrow_mut();
            if s.len() >= 8 || s.iter().any(|k| k == &key) {
                return false;
            }
            s.push(key.clone());
            true
        });
        if !can_enter {
            return None;
        }
        let res = soulshale_plugin::services::placeholder(
            namespace,
            params,
            player.map(to_abi_uuid),
        )
        .ok()
        .flatten();
        ACTIVE_EXTERNAL_KEYS.with(|stack| {
            stack.borrow_mut().pop();
        });
        res
    }

    fn groups_of(&self, player: Uuid) -> Vec<String> {
        Groups::of(to_abi_uuid(player), "").unwrap_or_default()
    }

    fn group_value(&self, player: Uuid, kind: GroupField<'_>) -> Option<String> {
        let gv = match kind {
            GroupField::PrimaryGroup => GroupValue::PrimaryGroup,
            GroupField::Prefix => GroupValue::Prefix,
            GroupField::Suffix => GroupValue::Suffix,
            GroupField::Meta(k) => GroupValue::Meta(k),
        };
        Groups::value(Holder::Player(to_abi_uuid(player)), "", gv)
            .ok()
            .flatten()
    }

    fn economy_balance(&self, player: Uuid, currency: &str) -> Option<f64> {
        soulshale_plugin::services::Economy::balance(to_abi_uuid(player), currency).ok()
    }

    fn economy_format(&self, currency: &str, amount: f64) -> Option<String> {
        soulshale_plugin::services::Economy::format(currency, amount).ok()
    }

    fn economy_currency_name(&self, currency: &str, plural: bool) -> Option<String> {
        soulshale_plugin::services::Economy::currency_name(currency, plural).ok()
    }

    fn economy_has_account(&self, player: Uuid) -> Option<bool> {
        soulshale_plugin::services::Economy::has_account(to_abi_uuid(player)).ok()
    }

    fn pointledger_value(&self, player: Option<Uuid>, params: &str) -> Option<String> {
        // Delegate to `playerpoints` / `pointsapi` namespace on `soulshale.services` without recursion.
        self.external_placeholder("playerpoints", params, player)
    }

    fn protection_may(&self, player: Uuid, action: ProtectionKind) -> Option<bool> {
        let abi_u = to_abi_uuid(player);
        let pos = Player::new(abi_u).position().ok()?;
        let act = match action {
            ProtectionKind::Place => protection_action::PLACE,
            ProtectionKind::Break => protection_action::BREAK,
            ProtectionKind::Interact => protection_action::INTERACT,
            ProtectionKind::Enter => protection_action::ENTER,
        };
        let query = ProtectionQuery {
            size: soulshale_plugin::abi::size_of::<ProtectionQuery>(),
            action: act,
            player: abi_u,
            world: pos.world,
            pos: BlockPos {
                x: pos.pos.x.floor() as i32,
                y: pos.pos.y.floor() as i32,
                z: pos.pos.z.floor() as i32,
            },
            target: AbiUuid::NIL,
            state: soulshale_plugin::abi::block_state::NONE,
            entity_type: 0,
        };
        raw::services::may(&query).ok()
    }
}
