//! `veinminer` — 1:1 native Rust Soulshale replacement for `veinminer-paper-2.14.1.jar`.
//!
//! Features:
//! - Direct `settings.json`, `groups.json`, and `blocks.json` compatibility with sibling
//!   `../Veinminer/` (including `#c:ores`, `#minecraft:pickaxes`, overrides, and array/object
//!   `blocks.json` formats).
//! - Stone/deepslate ore equivalence aliases (`coal_ore` <-> `deepslate_coal_ore`, etc.) and
//!   custom alias groups from `blocks.json`.
//! - Activation strategies (`SNEAK`, `STAND`, `ALWAYS`, `NONE`) and vein patterns
//!   (`veinminer:expansive` 26-neighbor BFS, `veinminer:tunnel`, `veinminer:staircase_up`,
//!   `veinminer:staircase_down`).
//! - Protection check via `services::may(Action::Break)` per block.
//! - Hunger exhaustion cost, optional Vault economy cost (`services::Economy`), `repairFriendly`
//!   durability guard, and optional item collection at the origin block.
//! - Full `/veinminer` (`/vm`) command tree and `veinminer.*` permissions.

pub mod commands;
pub mod config;
pub mod durability;
pub mod pattern;

use std::collections::{BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use abi_support::i18n::I18n;
use dashmap::DashMap;
use parking_lot::RwLock;
use soulshale_plugin::abi::blocks::destroy_flag;
use soulshale_plugin::abi::players::player_flag;
use soulshale_plugin::abi::{BlockPos, Location, Uuid, Vec3, WorldHandle};
use soulshale_plugin::prelude::*;
use soulshale_plugin::services::{self, Action, Economy};
use soulshale_plugin::{BlockState, ItemStack, Key, PlayerMut, World, WorldMut, tag_entries};

use crate::commands::can_veinmine_category;
use crate::config::{Settings, VeinminerConfig, load_config, resolve_config_dir, save_config};
use crate::durability::{
    ToolDurability, compute_unbreaking_damage, parse_int_component, parse_unbreaking_level,
};
use crate::pattern::{ActivationStrategy, CardinalDir, VeinPattern, collect_vein};

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "veinminer";

/// Per-player Veinminer preferences stored in memory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayerPrefs {
    pub enabled: bool,
    pub mode: ActivationStrategy,
    pub pattern: VeinPattern,
    pub disabled_categories: BTreeSet<String>,
}

impl PlayerPrefs {
    fn from_settings(settings: &Settings) -> Self {
        Self {
            enabled: true,
            mode: settings.activation_strategy(),
            pattern: settings.vein_pattern(),
            disabled_categories: BTreeSet::new(),
        }
    }

    fn is_category_enabled(&self, category: &str) -> bool {
        self.enabled
            && !self
                .disabled_categories
                .contains(&category.to_ascii_lowercase())
    }
}

/// Shared concurrent state for `veinminer`.
#[derive(Debug)]
pub struct VeinminerState {
    config_dir: PathBuf,
    config: RwLock<VeinminerConfig>,
    prefs: DashMap<u128, PlayerPrefs>,
    cooldowns: DashMap<u128, Instant>,
    active_miners: DashMap<u128, ()>,
    running: AtomicBool,
    mined_total: AtomicU64,
    last_warning: RwLock<Option<String>>,
}

impl VeinminerState {
    /// Creates state loading JSON config files from `data_dir` or sibling `../Veinminer`.
    pub fn new(data_dir: PathBuf) -> Self {
        let config_dir = resolve_config_dir(&data_dir);
        let (cfg, warning) = load_config(&config_dir);
        Self {
            config_dir,
            config: RwLock::new(cfg),
            prefs: DashMap::new(),
            cooldowns: DashMap::new(),
            active_miners: DashMap::new(),
            running: AtomicBool::new(true),
            mined_total: AtomicU64::new(0),
            last_warning: RwLock::new(warning),
        }
    }

    /// Evicts transient per-player state on disconnect to prevent unbounded growth.
    pub fn on_player_leave(&self, uuid: Uuid) {
        let key = uuid.to_u128();
        self.prefs.remove(&key);
        self.cooldowns.remove(&key);
        self.active_miners.remove(&key);
    }

    /// Returns a cloned snapshot of the active configuration.
    pub fn config(&self) -> VeinminerConfig {
        self.config.read().clone()
    }

    /// Reloads config JSONs from disk.
    pub fn reload_config(&self) -> Option<String> {
        let (cfg, warning) = load_config(&self.config_dir);
        *self.config.write() = cfg;
        *self.last_warning.write() = warning.clone();
        warning
    }

    /// Mutates config and persists `settings.json`, `groups.json`, and `blocks.json`.
    pub fn mutate_config<T>(
        &self,
        f: impl FnOnce(&mut VeinminerConfig) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut guard = self.config.write();
        let out = f(&mut guard)?;
        save_config(&self.config_dir, &guard)?;
        Ok(out)
    }

    /// Total extra blocks mined via veinmining since load.
    pub fn mined_total(&self) -> u64 {
        self.mined_total.load(Ordering::Relaxed)
    }

    /// Returns a player's current preferences (initializing from `settings` if absent).
    pub fn player_prefs(&self, uuid: Uuid, settings: &Settings) -> PlayerPrefs {
        self.prefs
            .get(&uuid.to_u128())
            .map(|r| r.clone())
            .unwrap_or_else(|| PlayerPrefs::from_settings(settings))
    }

    /// Toggles global veinmining for a player; returns the new state.
    pub fn toggle_player(&self, uuid: Uuid, settings: &Settings) -> bool {
        let mut entry = self
            .prefs
            .entry(uuid.to_u128())
            .or_insert_with(|| PlayerPrefs::from_settings(settings));
        entry.enabled = !entry.enabled;
        entry.enabled
    }

    /// Toggles a single category for a player; returns whether the category is now enabled.
    pub fn toggle_player_category(&self, uuid: Uuid, category: &str, settings: &Settings) -> bool {
        let key = category.to_ascii_lowercase();
        let mut entry = self
            .prefs
            .entry(uuid.to_u128())
            .or_insert_with(|| PlayerPrefs::from_settings(settings));
        if entry.disabled_categories.contains(&key) {
            entry.disabled_categories.remove(&key);
            true
        } else {
            entry.disabled_categories.insert(key);
            false
        }
    }

    /// Sets a player's activation strategy.
    pub fn set_player_mode(&self, uuid: Uuid, mode: ActivationStrategy, settings: &Settings) {
        let mut entry = self
            .prefs
            .entry(uuid.to_u128())
            .or_insert_with(|| PlayerPrefs::from_settings(settings));
        entry.mode = mode;
    }

    /// Sets a player's vein pattern.
    pub fn set_player_pattern(&self, uuid: Uuid, pattern: VeinPattern, settings: &Settings) {
        let mut entry = self
            .prefs
            .entry(uuid.to_u128())
            .or_insert_with(|| PlayerPrefs::from_settings(settings));
        entry.pattern = pattern;
    }

    fn check_and_arm_cooldown(&self, uuid: Uuid, ticks: u64) -> bool {
        if ticks == 0 {
            return true;
        }
        let now = Instant::now();
        let key = uuid.to_u128();
        if let Some(until) = self.cooldowns.get(&key)
            && *until > now
        {
            return false;
        }
        let dur = Duration::from_millis(ticks.saturating_mul(50));
        self.cooldowns.insert(key, now + dur);
        true
    }
}

/// Main concurrent plugin handle for `veinminer`.
#[derive(Debug)]
pub struct Veinminer {
    /// Shared plugin state.
    pub state: Arc<VeinminerState>,
    /// Multi-language message catalog.
    pub i18n: Arc<I18n>,
}

impl ConcurrentPlugin for Veinminer {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/veinminer"));
        let state = Arc::new(VeinminerState::new(dir.clone()));
        let locale = state.config().settings.effective_locale().to_owned();
        let i18n = Arc::new(I18n::load(
            &dir,
            &locale,
            &[("en", EN_YML), ("vi", VI_YML)],
        ));
        commands::register_permissions(load)?;
        commands::register_commands(load)?;

        load.on::<event::PlayerLeave>().handle(|plugin, _ctx, ev| {
            plugin.state.on_player_leave(ev.player());
            Ok(())
        })?;

        load.on::<event::BlockBreak>()
            .priority(Priority::HIGH)
            .handle(|plugin, ctx, event| {
                if event.is_cancelled() {
                    return Ok(());
                }
                let player_uuid = event.player();
                let miner_key = player_uuid.to_u128();
                // Prevent recursion if a host implementation fires BlockBreak during destroy.
                if plugin.state.active_miners.contains_key(&miner_key) {
                    return Ok(());
                }
                let origin = event.pos();
                let world_handle = event.world();
                let origin_state = BlockState(event.state());
                let Ok(origin_kind) = origin_state.kind() else {
                    return Ok(());
                };
                let Ok(origin_id) = origin_kind.name() else {
                    return Ok(());
                };

                let player_mut = ctx.player(player_uuid);
                let tool = player_mut.slot("weapon.mainhand").ok();
                let tool_id = tool
                    .as_ref()
                    .filter(|s| !s.is_empty())
                    .and_then(|s| s.kind().ok())
                    .and_then(|k| k.name().ok());

                let cfg = plugin.state.config();
                let resolver = |registry: &str, tag: &str| {
                    tag_entries(registry, tag).unwrap_or_default()
                };
                let Some(group) = cfg.find_group(&origin_id, tool_id.as_deref(), &resolver) else {
                    return Ok(());
                };

                let world = World(world_handle);
                if let Some(wname) = resolve_world_name(world_handle)
                    && group.is_world_disabled(&wname, &cfg.settings)
                {
                    return Ok(());
                }

                let restricted = group.effective_permission_restricted(&cfg.settings);
                if !can_veinmine_category(player_uuid, &group.name, restricted) {
                    return Ok(());
                }

                let prefs = plugin.state.player_prefs(player_uuid, &cfg.settings);
                if !prefs.is_category_enabled(&group.name) {
                    return Ok(());
                }

                let Ok(pstate) = player_mut.state() else {
                    return Ok(());
                };
                let is_sneaking = (pstate.flags & player_flag::SNEAKING) != 0;
                let effective_mode = match group.effective_must_sneak() {
                    Some(true) => ActivationStrategy::Sneak,
                    Some(false) if prefs.mode == ActivationStrategy::Sneak => {
                        ActivationStrategy::Always
                    }
                    _ => prefs.mode,
                };
                if !effective_mode.is_active(is_sneaking) {
                    return Ok(());
                }

                let cooldown_ticks = group.effective_cooldown(&cfg.settings);
                if !plugin.state.check_and_arm_cooldown(player_uuid, cooldown_ticks) {
                    return Ok(());
                }

                let max_chain = group.effective_max_chain(&cfg.settings);
                let radius = group.effective_search_radius(&cfg.settings);
                let dir = CardinalDir::from_yaw(pstate.yaw);
                let world_mut = ctx.world(world_handle);

                let candidates = collect_vein(
                    prefs.pattern,
                    origin,
                    dir,
                    radius,
                    max_chain,
                    |pos| {
                        let st = world_mut.block(pos).ok()?;
                        if st == BlockState::NONE {
                            return None;
                        }
                        st.kind().ok()?.name().ok()
                    },
                    |candidate_id| cfg.blocks_equivalent(&origin_id, candidate_id),
                );
                if candidates.is_empty() {
                    return Ok(());
                }

                let decrease_durability = group.effective_decrease_durability(&cfg.settings);
                let repair_friendly = group.effective_repair_friendly(&cfg.settings);
                let mut allowed = candidates.len();
                if let Some(ref stack) = tool
                    && !stack.is_empty()
                {
                    let dur = read_tool_durability(stack);
                    allowed = dur.max_blocks_allowed(allowed, decrease_durability, repair_friendly);
                }
                if allowed == 0 {
                    return Ok(());
                }

                let hunger_per = group.effective_hunger_per_block(&cfg.settings);
                let hunger_per = if hunger_per.is_finite() { hunger_per } else { 0.0 };
                let vault_cost = group.effective_cost(&cfg.settings);
                let vault_cost = if vault_cost.is_finite() { vault_cost } else { 0.0 };
                let collect_origin = cfg.settings.collect_at_origin();

                let mut to_mine = Vec::with_capacity(allowed);
                for pos in candidates.into_iter().take(allowed) {
                    // Fail-CLOSED: if protection service errors/is unavailable, deny veinmining.
                    if services::may(Some(player_uuid), Action::Break, world, pos).unwrap_or(false) {
                        to_mine.push(pos);
                    }
                }
                if to_mine.is_empty() {
                    return Ok(());
                }

                let total_cost = vault_cost * to_mine.len() as f64;
                let charged = if total_cost > 0.0 && total_cost.is_finite() {
                    match Economy::withdraw(player_uuid, "", total_cost) {
                        Ok(res) if res.is_done() => total_cost,
                        _ => {
                            let cost_s = format!("{total_cost:.2}");
                            let _ = Player::new(player_uuid).action_bar(Text::legacy_section(
                                &plugin
                                    .i18n
                                    .get("errors.not_enough_funds", &[("cost", &cost_s)]),
                            ));
                            return Ok(());
                        }
                    }
                } else {
                    0.0
                };

                let delay_ticks = group.effective_delay(&cfg.settings);
                plugin.state.active_miners.insert(miner_key, ());

                if delay_ticks == 0 {
                    let mined = mine_batch(
                        ctx,
                        world_mut,
                        player_mut,
                        player_uuid,
                        origin,
                        &to_mine,
                        tool.as_ref(),
                        decrease_durability,
                        hunger_per,
                        collect_origin,
                    );
                    plugin.state.active_miners.remove(&miner_key);
                    plugin.state.mined_total.fetch_add(mined, Ordering::Relaxed);
                    // Refund any blocks that failed to break.
                    let unmined = to_mine.len().saturating_sub(mined as usize);
                    if charged > 0.0 && unmined > 0 {
                        let refund = vault_cost * unmined as f64;
                        if refund > 0.0 && refund.is_finite() {
                            let _ = Economy::deposit(player_uuid, "", refund);
                        }
                    }
                } else {
                    let expected_tool = tool_id.clone();
                    schedule_delayed_vein_step(
                        Arc::clone(&plugin.state),
                        world_handle,
                        player_uuid,
                        miner_key,
                        origin,
                        VecDeque::from(to_mine),
                        delay_ticks,
                        decrease_durability,
                        hunger_per,
                        collect_origin,
                        expected_tool,
                        vault_cost,
                        charged > 0.0,
                    );
                }
                Ok(())
            })?;

        Ok(Self { state, i18n })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        self.state.running.store(true, Ordering::Release);
        register_permission_meta();
        if let Some(warn) = self.state.last_warning.read().clone() {
            soulshale_plugin::warn!("{PLUGIN_ID}: {warn}");
        }
        let cfg = self.state.config();
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, groups={}, maxChain={}, cooldown={}t, mustSneak={})",
            env!("CARGO_PKG_VERSION"),
            self.state.config_dir.display(),
            cfg.groups.len(),
            cfg.settings.max_chain,
            cfg.settings.cooldown,
            cfg.settings.must_sneak,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        self.state.running.store(false, Ordering::Release);
        self.state.active_miners.clear();
        self.state.cooldowns.clear();
        Ok(())
    }
}

fn resolve_world_name(world: WorldHandle) -> Option<String> {
    let mut name = None;
    let _ = World(world).info(|info| {
        // SAFETY: host lends `info.folder` for the duration of this closure.
        let folder = unsafe { abi_support::ffi::read_str(info.folder) }.unwrap_or("");
        // SAFETY: host lends `info.dimension` for the duration of this closure.
        let dim = unsafe { abi_support::ffi::read_str(info.dimension) }.unwrap_or("");
        let chosen = if !folder.is_empty() { folder } else { dim };
        if !chosen.is_empty() {
            name = Some(chosen.to_owned());
        }
    });
    name
}

#[allow(clippy::too_many_arguments)]
fn schedule_delayed_vein_step(
    state: Arc<VeinminerState>,
    world_handle: WorldHandle,
    player_uuid: Uuid,
    miner_key: u128,
    origin: BlockPos,
    mut remaining: VecDeque<BlockPos>,
    delay_ticks: u64,
    decrease_durability: bool,
    hunger_per: f64,
    collect_origin: bool,
    expected_tool: Option<String>,
    vault_cost: f64,
    charged: bool,
) {
    if !state.running.load(Ordering::Acquire) {
        if charged && vault_cost > 0.0 && !remaining.is_empty() {
            let refund = vault_cost * remaining.len() as f64;
            if refund > 0.0 && refund.is_finite() {
                let _ = Economy::deposit(player_uuid, "", refund);
            }
        }
        state.active_miners.remove(&miner_key);
        return;
    }
    let Some(pos) = remaining.pop_front() else {
        state.active_miners.remove(&miner_key);
        return;
    };
    let remaining_len_on_err = remaining.len() + 1;
    let state_for_err = Arc::clone(&state);
    let res = scheduler::run_on(Owner::World(world_handle), delay_ticks.max(1), move |tctx| {
        if !state.running.load(Ordering::Acquire) || !state.active_miners.contains_key(&miner_key) {
            if charged && vault_cost > 0.0 {
                let refund = vault_cost * (remaining.len() + 1) as f64;
                if refund > 0.0 && refund.is_finite() {
                    let _ = Economy::deposit(player_uuid, "", refund);
                }
            }
            state.active_miners.remove(&miner_key);
            return Ok(());
        }
        // Re-check claim protection right before breaking.
        if !services::may(Some(player_uuid), Action::Break, World(world_handle), pos)
            .unwrap_or(false)
        {
            if charged && vault_cost > 0.0 && vault_cost.is_finite() {
                let _ = Economy::deposit(player_uuid, "", vault_cost);
            }
        } else {
            let wm = tctx.world(world_handle);
            let pm = tctx.player(player_uuid);
            let cur_tool = pm.slot("weapon.mainhand").ok();
            let cur_tool_id = cur_tool
                .as_ref()
                .filter(|s| !s.is_empty())
                .and_then(|s| s.kind().ok())
                .and_then(|k| k.name().ok());
            // Stop cleanly (with refund) if player swapped tools so we never damage an unrelated item.
            if cur_tool_id != expected_tool {
                if charged && vault_cost > 0.0 {
                    let refund = vault_cost * (remaining.len() + 1) as f64;
                    if refund > 0.0 && refund.is_finite() {
                        let _ = Economy::deposit(player_uuid, "", refund);
                    }
                }
                state.active_miners.remove(&miner_key);
                return Ok(());
            }
            let mined = mine_batch(
                tctx,
                wm,
                pm,
                player_uuid,
                origin,
                &[pos],
                cur_tool.as_ref(),
                decrease_durability,
                hunger_per,
                collect_origin,
            );
            state.mined_total.fetch_add(mined, Ordering::Relaxed);
            if mined == 0 && charged && vault_cost > 0.0 && vault_cost.is_finite() {
                let _ = Economy::deposit(player_uuid, "", vault_cost);
            }
        }
        if remaining.is_empty() {
            state.active_miners.remove(&miner_key);
        } else {
            schedule_delayed_vein_step(
                state,
                world_handle,
                player_uuid,
                miner_key,
                origin,
                remaining,
                delay_ticks,
                decrease_durability,
                hunger_per,
                collect_origin,
                expected_tool,
                vault_cost,
                charged,
            );
        }
        Ok(())
    });
    if res.is_err() {
        if charged && vault_cost > 0.0 {
            let refund = vault_cost * remaining_len_on_err as f64;
            if refund > 0.0 && refund.is_finite() {
                let _ = Economy::deposit(player_uuid, "", refund);
            }
        }
        state_for_err.active_miners.remove(&miner_key);
    }
}

fn read_tool_durability(stack: &ItemStack) -> ToolDurability {
    let damage = stack
        .component("minecraft:damage")
        .ok()
        .and_then(|s| parse_int_component(&s))
        .unwrap_or(0);
    let max_damage = stack
        .component("minecraft:max_damage")
        .ok()
        .and_then(|s| parse_int_component(&s))
        .unwrap_or(0);
    let unbreakable = stack
        .component("minecraft:unbreakable")
        .ok()
        .is_some_and(|s| !s.trim().is_empty());
    ToolDurability {
        damage,
        max_damage,
        unbreakable,
    }
}

#[allow(clippy::too_many_arguments)]
fn mine_batch(
    ctx: &Ctx<'_>,
    world_mut: WorldMut<'_>,
    player_mut: PlayerMut<'_>,
    player_uuid: Uuid,
    origin: BlockPos,
    positions: &[BlockPos],
    tool: Option<&ItemStack>,
    decrease_durability: bool,
    hunger_per: f64,
    collect_origin: bool,
) -> u64 {
    let tool_handle = tool
        .filter(|s| !s.is_empty())
        .map(ItemStack::handle)
        .unwrap_or(soulshale_plugin::abi::item_stack::EMPTY);
    let flags = destroy_flag::DROP_ITEMS | destroy_flag::DROP_XP | destroy_flag::EFFECTS;
    let mut mined = 0u64;

    for &pos in positions {
        let destroyed = soulshale_plugin::raw::blocks::destroy(
            ctx,
            world_mut.world().0,
            pos,
            tool_handle,
            player_uuid,
            flags,
        )
        .unwrap_or(false);
        if destroyed {
            mined += 1;
            if collect_origin
                && let Ok(item_key) = Key::of("minecraft:item")
                && let Ok(near) = world_mut.entities_near(
                    Vec3 {
                        x: f64::from(pos.x) + 0.5,
                        y: f64::from(pos.y) + 0.5,
                        z: f64::from(pos.z) + 0.5,
                    },
                    1.5,
                    item_key,
                )
            {
                let dest = Location {
                    world: world_mut.world().0,
                    pos: Vec3 {
                        x: f64::from(origin.x) + 0.5,
                        y: f64::from(origin.y) + 0.5,
                        z: f64::from(origin.z) + 0.5,
                    },
                    yaw: 0.0,
                    pitch: 0.0,
                };
                for ent_id in near {
                    let _ = ctx.entity(ent_id).teleport(&dest);
                }
            }
        }
    }

    if mined > 0 && decrease_durability && let Some(stack) = tool && !stack.is_empty() {
        let dur = read_tool_durability(stack);
        if !dur.unbreakable && dur.max_damage > 0 {
            let unbreaking = stack
                .component("minecraft:enchantments")
                .map(|s| parse_unbreaking_level(&s))
                .unwrap_or(0);
            let mut seed = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0)
                ^ player_uuid.hi
                ^ player_uuid.lo
                ^ mined;
            let add_dmg = compute_unbreaking_damage(mined, unbreaking, &mut || {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((seed >> 11) as f64) / ((1u64 << 53) as f64)
            });
            if add_dmg > 0 {
                let new_dmg = dur.damage.saturating_add(add_dmg).min(dur.max_damage);
                if stack
                    .set_component("minecraft:damage", &new_dmg.to_string())
                    .is_ok()
                {
                    let _ = player_mut.set_slot("weapon.mainhand", stack);
                }
            }
        }
    }

    if mined > 0 && hunger_per > 0.0 && let Ok(current) = player_mut.exhaustion() {
        let next = (current + hunger_per * mined as f64).min(40.0);
        let _ = player_mut.set_exhaustion(next);
    }

    mined
}

soulshale_plugin::export_plugin!(concurrent Veinminer);


/// Submits permission metadata to `permcore.meta.v1` when available.
pub(crate) fn register_permission_meta() {
    const META: &[(&str, &str, &str, &str, u32)] = &[
        ("veinminer.veinmine.*", "Đào theo mạch cho mọi công cụ", "Veinmine with all tools", "/vm", 1),
        ("veinminer.toggle", "Bật/tắt chế độ đào theo mạch", "Toggle veinmine mode", "/vm toggle", 1),
        ("veinminer.mode", "Đổi chế độ kích hoạt đào theo mạch", "Change veinmine activation mode", "/vm mode", 1),
        ("veinminer.pattern", "Đổi kiểu đào theo mạch", "Change veinmine pattern", "/vm pattern", 1),
        ("veinminer.reload", "Tải lại cấu hình Veinminer", "Reload Veinminer configuration", "/vm reload", 2),
        ("veinminer.blocklist.*", "Quản lý danh sách khối đào theo mạch", "Manage veinmine blocklist", "/vm blocklist", 2),
        ("veinminer.toollist.*", "Quản lý danh sách công cụ đào theo mạch", "Manage veinmine toollist", "/vm toollist", 2),
        ("veinminer.admin", "Quản trị toàn bộ Veinminer", "Administer Veinminer", "/vm", 2),
    ];
    for &(node, desc_vi, desc_en, command, default_val) in META {
        abi_support::perms::register_perm_meta(node, desc_vi, desc_en, command, default_val);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::Path;

    use super::*;
    use crate::config::BlocksConfig;

    fn coords(positions: &[BlockPos]) -> Vec<(i32, i32, i32)> {
        positions.iter().map(|p| (p.x, p.y, p.z)).collect()
    }

    #[test]
    fn parses_real_lab_veinminer_files_readonly() {
        let lab_dir = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\Veinminer");
        if !lab_dir.join("settings.json").exists() {
            return;
        }
        let (cfg, warn) = load_config(lab_dir);
        assert!(warn.is_none(), "unexpected parse warning: {warn:?}");
        assert_eq!(cfg.settings.cooldown, 20);
        assert!(!cfg.settings.must_sneak);
        assert_eq!(cfg.settings.max_chain, 100);
        assert!(cfg.settings.need_correct_tool);
        assert_eq!(cfg.settings.search_radius, 1);
        assert!(cfg.settings.decrease_durability);
        assert_eq!(cfg.groups.len(), 1);
        assert_eq!(cfg.groups[0].name, "Ores");
        assert_eq!(cfg.groups[0].blocks, vec!["#c:ores"]);
        assert_eq!(cfg.groups[0].tools, vec!["#minecraft:pickaxes"]);
        assert!(cfg.blocks.is_array_format);
        // Live lab blocks.json may hold custom/vanilla block overrides; verify every entry is valid.
        assert!(cfg.blocks.global.iter().all(|b| b.contains(':')));

        let no_tags = |_reg: &str, _tag: &str| Vec::new();
        assert!(cfg.find_group("minecraft:deepslate_diamond_ore", Some("minecraft:iron_pickaxe"), &no_tags).is_some());
        assert!(cfg.find_group("minecraft:stone", Some("minecraft:iron_pickaxe"), &no_tags).is_none());
        assert!(cfg.blocks_equivalent("minecraft:iron_ore", "minecraft:deepslate_iron_ore"));
        assert!(!cfg.blocks_equivalent("minecraft:iron_ore", "minecraft:gold_ore"));
    }

    #[test]
    fn expansive_bfs_finds_26_neighbor_diagonal_ore_vein() {
        let mut world: HashMap<(i32, i32, i32), &str> = HashMap::new();
        world.insert((0, 0, 0), "minecraft:diamond_ore");
        world.insert((1, 1, 1), "minecraft:deepslate_diamond_ore"); // diagonal corner
        world.insert((2, 1, 2), "minecraft:diamond_ore"); // second hop diagonal
        world.insert((5, 5, 5), "minecraft:diamond_ore"); // disconnected

        let origin = BlockPos { x: 0, y: 0, z: 0 };
        let found = collect_vein(
            VeinPattern::Expansive,
            origin,
            CardinalDir::South,
            1,
            10,
            |p| world.get(&(p.x, p.y, p.z)).map(|s| (*s).to_owned()),
            |id| id == "minecraft:diamond_ore" || id == "minecraft:deepslate_diamond_ore",
        );
        let found_coords = coords(&found);
        assert_eq!(found_coords.len(), 2);
        assert!(found_coords.contains(&(1, 1, 1)));
        assert!(found_coords.contains(&(2, 1, 2)));
    }

    #[test]
    fn tunnel_and_staircase_patterns_follow_direction() {
        let mut world: HashMap<(i32, i32, i32), &str> = HashMap::new();
        // Tunnel east (+x)
        for x in 0..=4 {
            world.insert((x, 10, 0), "minecraft:stone");
        }
        let tunnel = collect_vein(
            VeinPattern::Tunnel,
            BlockPos { x: 0, y: 10, z: 0 },
            CardinalDir::from_yaw(-90.0), // East
            1,
            4,
            |p| world.get(&(p.x, p.y, p.z)).map(|s| (*s).to_owned()),
            |id| id == "minecraft:stone",
        );
        assert_eq!(coords(&tunnel), vec![(1, 10, 0), (2, 10, 0), (3, 10, 0)]);

        // Staircase up north (-z)
        world.clear();
        for i in 0..=3 {
            world.insert((0, 10 + i, -i), "minecraft:iron_ore");
        }
        let stair_up = collect_vein(
            VeinPattern::StaircaseUp,
            BlockPos { x: 0, y: 10, z: 0 },
            CardinalDir::from_yaw(180.0), // North
            1,
            10,
            |p| world.get(&(p.x, p.y, p.z)).map(|s| (*s).to_owned()),
            |id| id == "minecraft:iron_ore",
        );
        let stair_up_coords = coords(&stair_up);
        assert_eq!(stair_up_coords.len(), 3);
        assert_eq!(stair_up_coords[0], (0, 11, -1));
        assert_eq!(stair_up_coords[2], (0, 13, -3));

        // Staircase down south (+z)
        world.clear();
        for i in 0..=2 {
            world.insert((0, 10 - i, i), "minecraft:coal_ore");
        }
        let stair_down = collect_vein(
            VeinPattern::StaircaseDown,
            BlockPos { x: 0, y: 10, z: 0 },
            CardinalDir::from_yaw(0.0), // South
            1,
            10,
            |p| world.get(&(p.x, p.y, p.z)).map(|s| (*s).to_owned()),
            |id| id == "minecraft:coal_ore",
        );
        let stair_down_coords = coords(&stair_down);
        assert_eq!(stair_down_coords.len(), 2);
        assert_eq!(stair_down_coords[1], (0, 8, 2));
    }

    #[test]
    fn repair_friendly_leaves_one_durability() {
        let tool = ToolDurability {
            damage: 245,
            max_damage: 250,
            unbreakable: false,
        };
        assert_eq!(tool.remaining(), 5);
        assert_eq!(tool.max_blocks_allowed(20, true, false), 5);
        assert_eq!(tool.max_blocks_allowed(20, true, true), 4);
        assert_eq!(tool.max_blocks_allowed(20, false, true), 20);
        let depleted = ToolDurability {
            damage: 249,
            max_damage: 250,
            unbreakable: false,
        };
        assert_eq!(depleted.max_blocks_allowed(5, true, true), 0);
        assert_eq!(parse_int_component("249i"), Some(249));
        assert_eq!(parse_unbreaking_level("{levels:{\"minecraft:unbreaking\":3}}"), 3);
        assert_eq!(parse_unbreaking_level("{}"), 0);
        // Unbreaking III with roll=0.5 (never < 0.25) deals 0 damage; roll=0.1 deals full damage.
        assert_eq!(compute_unbreaking_damage(10, 3, &mut || 0.5), 0);
        assert_eq!(compute_unbreaking_damage(10, 3, &mut || 0.1), 10);
        assert_eq!(compute_unbreaking_damage(10, 0, &mut || 0.9), 10);
    }

    #[test]
    fn blocks_json_supports_array_and_object_formats() {
        let arr = BlocksConfig::parse_json("[]").expect("array parse");
        assert!(arr.is_array_format);
        assert!(arr.global.is_empty());

        let obj = BlocksConfig::parse_json(
            r#"{"global":["minecraft:glowstone"],"categories":{"Ores":["minecraft:amethyst_cluster"]},"aliases":[["a:x","b:y"]]}"#,
        )
        .expect("object parse");
        assert!(!obj.is_array_format);
        assert_eq!(obj.global, vec!["minecraft:glowstone"]);
        assert_eq!(
            obj.categories.get("Ores").cloned().unwrap_or_default(),
            vec!["minecraft:amethyst_cluster"]
        );
        assert_eq!(obj.aliases.len(), 1);
    }
}
