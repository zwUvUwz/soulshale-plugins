//! `treefeller` — 1:1 native Rust Soulshale replacement for `TreeFeller-1.30.2.jar`.
//!
//! Features:
//! - Direct read-only compatibility with sibling `../TreeFeller/config.yml` (fallback `data_dir`).
//! - BFS tree detection distinguishing natural trees (`persistent=false` leaves) from player houses
//!   (horizontal pillar length, vertical-to-horizontal log ratio, max trunks, banned blocks).
//! - Protection enforcement via `services::may(Action::Break, ...)`.
//! - Tool durability deduction honoring `damage-mult`, `prevent-breakage`, `respect-unbreakable`,
//!   and vanilla Unbreaking enchantment math.
//! - Optional sapling replanting on valid ground blocks.
//! - Per-player toggle (`/treefeller on|off|toggle`) and interactive Chest GUI (`/treefeller config`)
//!   powered by `OpenMenuTracker`.
//! - Commands: `/treefeller` (`/tf`: `on`, `off`, `toggle`, `reload`, `config`, `status`,
//!   `version`, `help`).
//! - Permissions: `treefeller.feller`, `treefeller.toggle`, `treefeller.reload`, `treefeller.config`,
//!   `treefeller.admin`.

pub mod config;
pub mod detector;
pub mod gui;


/// Submits permission metadata to `permcore.meta.v1` when available.
pub(crate) fn register_permission_meta() {
    const META: &[(&str, &str, &str, &str, u32)] = &[
        ("treefeller.feller", "Chặt toàn bộ cây khi đốn gốc", "Fell entire trees when chopping base", "/tf", 1),
        ("treefeller.toggle", "Bật/tắt chặt cây cho bản thân", "Toggle tree felling for self", "/tf toggle", 1),
        ("treefeller.reload", "Tải lại cấu hình TreeFeller", "Reload TreeFeller configuration", "/tf reload", 2),
        ("treefeller.config", "Chỉnh sửa cấu hình TreeFeller trong game", "Edit TreeFeller config in-game", "/tf config", 2),
        ("treefeller.admin", "Quản trị toàn bộ TreeFeller", "Administer TreeFeller", "/tf", 2),
    ];
    for &(node, desc_vi, desc_en, command, default_val) in META {
        abi_support::perms::register_perm_meta(node, desc_vi, desc_en, command, default_val);
    }
}

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use abi_support::i18n::I18n;
use abi_support::menu::OpenMenuTracker;
use dashmap::DashMap;
use parking_lot::RwLock;
use rand::Rng;
use soulshale_plugin::abi::entities::prop;
use soulshale_plugin::abi::players::player_flag;
use soulshale_plugin::abi::{self, BlockPos, Vec3};
use soulshale_plugin::prelude::*;
use soulshale_plugin::services::{self, Action};
use soulshale_plugin::{BlockState, Concurrent, Invocation, ItemStack, Sender, Uuid, World};

use crate::config::{
    EffectiveScanParams, FellBehavior, TreeDef, TreeFellerConfig, load_config, normalize_material,
    resolve_config_dir, to_namespaced,
};
use crate::detector::{
    BlockInfo, Pos3, calculate_durability_damage, default_tool_max_damage, detect_tree,
    expected_durability_damage, parse_enchant_level_from_snbt, parse_unbreaking_from_snbt,
    sapling_for_log,
};
use crate::gui::{ConfigMenuSession, open_config_gui, register_menu_events};

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "treefeller";
/// Permission to fell trees (`default: true`).
pub const PERM_FELLER: &str = "treefeller.feller";
/// Permission to toggle TreeFeller for oneself (`default: true`).
pub const PERM_TOGGLE: &str = "treefeller.toggle";
/// Permission to reload `config.yml` (`default: op`).
pub const PERM_RELOAD: &str = "treefeller.reload";
/// Permission to open/edit `/treefeller config` (`default: op`).
pub const PERM_CONFIG: &str = "treefeller.config";
/// Admin permission (`default: op`).
pub const PERM_ADMIN: &str = "treefeller.admin";

/// Shared concurrent runtime state for `treefeller`.
#[derive(Debug)]
pub struct TreeFellerState {
    config_dir: PathBuf,
    config: RwLock<Arc<TreeFellerConfig>>,
    player_toggles: DashMap<u128, bool>,
    cooldowns: DashMap<u128, Instant>,
    active_fellers: DashMap<u128, ()>,
    trees_felled_count: AtomicU64,
    logs_broken_count: AtomicU64,
}

/// RAII guard removing a player from `active_fellers` even on early return or panic.
struct ActiveFellGuard<'a> {
    state: &'a TreeFellerState,
    key: u128,
}

impl Drop for ActiveFellGuard<'_> {
    fn drop(&mut self) {
        self.state.active_fellers.remove(&self.key);
    }
}

impl TreeFellerState {
    /// Creates a new state loading `config.yml` from sibling `../TreeFeller` or `data_dir`.
    #[must_use]
    pub fn new(data_dir: PathBuf) -> Self {
        let config_dir = resolve_config_dir(&data_dir);
        let cfg = load_config(&config_dir);
        Self {
            config_dir,
            config: RwLock::new(Arc::new(cfg)),
            player_toggles: DashMap::new(),
            cooldowns: DashMap::new(),
            active_fellers: DashMap::new(),
            trees_felled_count: AtomicU64::new(0),
            logs_broken_count: AtomicU64::new(0),
        }
    }

    /// Returns a cheap Arc snapshot of the active configuration.
    #[must_use]
    pub fn config(&self) -> Arc<TreeFellerConfig> {
        Arc::clone(&self.config.read())
    }

    /// Reloads `config.yml` from disk and returns any non-fatal warnings.
    pub fn reload(&self) -> Vec<String> {
        let fresh = load_config(&self.config_dir);
        let warnings = fresh.warnings.clone();
        *self.config.write() = Arc::new(fresh);
        warnings
    }

    /// Applies an in-place live mutation to a cloned copy of the active config (e.g. GUI toggle).
    pub fn update_config(&self, f: impl FnOnce(&mut TreeFellerConfig)) {
        let mut cloned = (*self.config()).clone();
        f(&mut cloned);
        *self.config.write() = Arc::new(cloned);
    }

    /// Returns whether TreeFeller is enabled for `player`.
    #[must_use]
    pub fn is_enabled_for(&self, player: Uuid, default_enabled: bool) -> bool {
        self.player_toggles
            .get(&player.to_u128())
            .map(|v| *v)
            .unwrap_or(default_enabled)
    }

    /// Explicitly sets whether TreeFeller is enabled for `player`.
    pub fn set_enabled_for(&self, player: Uuid, enabled: bool) {
        self.player_toggles.insert(player.to_u128(), enabled);
    }

    /// Flips TreeFeller enabled state for `player` and returns the new state.
    pub fn toggle_player(&self, player: Uuid, default_enabled: bool) -> bool {
        let next = !self.is_enabled_for(player, default_enabled);
        self.player_toggles.insert(player.to_u128(), next);
        next
    }

    /// Checks and records cooldown. Returns remaining cooldown in ms if still cooling down.
    pub fn check_cooldown(&self, player: Uuid, cooldown_ticks: u64) -> Option<u64> {
        if cooldown_ticks == 0 {
            return None;
        }
        let now = Instant::now();
        let key = player.to_u128();
        if let Some(until) = self.cooldowns.get(&key)
            && *until > now
        {
            return Some((*until - now).as_millis() as u64);
        }
        let _ = cooldown_ticks;
        None
    }

    /// Starts a cooldown for `player`.
    pub fn start_cooldown(&self, player: Uuid, cooldown_ticks: u64) {
        if cooldown_ticks == 0 {
            return;
        }
        let dur = Duration::from_millis(cooldown_ticks.saturating_mul(50));
        self.cooldowns.insert(player.to_u128(), Instant::now() + dur);
    }

    /// Clears transient per-player state on disconnect to avoid unbounded growth.
    pub fn on_player_leave(&self, player: Uuid) {
        let key = player.to_u128();
        self.cooldowns.remove(&key);
        self.active_fellers.remove(&key);
        self.player_toggles.remove(&key);
    }

    /// Total trees felled since enable.
    #[must_use]
    pub fn trees_felled(&self) -> u64 {
        self.trees_felled_count.load(Ordering::Relaxed)
    }

    /// Total logs broken via TreeFeller since enable.
    #[must_use]
    pub fn logs_broken(&self) -> u64 {
        self.logs_broken_count.load(Ordering::Relaxed)
    }
}

/// Main concurrent Soulshale plugin handle for `treefeller`.
#[derive(Debug)]
pub struct TreeFeller {
    /// Shared runtime state.
    pub state: Arc<TreeFellerState>,
    /// Open `/treefeller config` Chest GUI sessions.
    pub menus: Arc<OpenMenuTracker<ConfigMenuSession>>,
    /// Multi-language message catalog.
    pub i18n: Arc<I18n>,
}

impl ConcurrentPlugin for TreeFeller {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/treefeller"));
        let state = Arc::new(TreeFellerState::new(data_dir.clone()));
        let locale = state.config().locale.clone();
        let i18n = Arc::new(I18n::load(
            &data_dir,
            &locale,
            &[("en", EN_YML), ("vi", VI_YML)],
        ));

        load.permission(PERM_FELLER, PermissionDefault::True)?;
        load.permission(PERM_TOGGLE, PermissionDefault::True)?;
        load.permission(PERM_RELOAD, PermissionDefault::Op)?;
        load.permission(PERM_CONFIG, PermissionDefault::Op)?;
        load.permission(PERM_ADMIN, PermissionDefault::Op)?;

        register_commands(load)?;
        register_events(load)?;
        register_menu_events(load)?;

        Ok(Self {
            state,
            menus: Arc::new(OpenMenuTracker::new()),
            i18n,
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        register_permission_meta();
        let cfg = self.state.config();
        for w in &cfg.warnings {
            soulshale_plugin::warn!("{PLUGIN_ID}: {w}");
        }
        if cfg.startup_logs {
            let src = cfg
                .source_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "<defaults>".to_owned());
            soulshale_plugin::info!(
                "{PLUGIN_ID} v{} enabled (config={}, tools={}, trees={}, required_logs={}, required_leaves={}, max_logs={}, replant={})",
                env!("CARGO_PKG_VERSION"),
                src,
                cfg.tools.len(),
                cfg.trees.len(),
                cfg.required_logs,
                cfg.required_leaves,
                cfg.max_logs,
                cfg.replant_saplings,
            );
        }
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        self.state.active_fellers.clear();
        self.state.cooldowns.clear();
        self.menus.clear();
        soulshale_plugin::info!(
            "{PLUGIN_ID} disabled (trees_felled={}, logs_broken={})",
            self.state.trees_felled(),
            self.state.logs_broken(),
        );
        Ok(())
    }
}

type Cmd = Command<TreeFeller, Concurrent>;

fn register_commands(load: &mut Load<TreeFeller, Concurrent>) -> Result<()> {
    for root in ["treefeller", "tf"] {
        load.command(
            Cmd::literal(root)
                .executes(|plugin, _ctx, inv| cmd_status(plugin, inv))
                .then(Cmd::literal("on").executes(|plugin, _ctx, inv| cmd_set_toggle(plugin, inv, true)))
                .then(
                    Cmd::literal("off")
                        .executes(|plugin, _ctx, inv| cmd_set_toggle(plugin, inv, false)),
                )
                .then(Cmd::literal("toggle").executes(|plugin, _ctx, inv| cmd_toggle(plugin, inv)))
                .then(Cmd::literal("reload").executes(|plugin, _ctx, inv| cmd_reload(plugin, inv)))
                .then(Cmd::literal("config").executes(cmd_config))
                .then(Cmd::literal("status").executes(|plugin, _ctx, inv| cmd_status(plugin, inv)))
                .then(
                    Cmd::literal("version").executes(|plugin, _ctx, inv| cmd_version(plugin, inv)),
                )
                .then(Cmd::literal("help").executes(|plugin, _ctx, inv| cmd_help(plugin, inv))),
        )?;
    }
    Ok(())
}

fn has_perm(sender: &Sender, perm: &str) -> bool {
    match sender {
        Sender::Player(uuid) => {
            let p = Player::new(*uuid);
            p.has_permission(perm).unwrap_or(false) || p.has_permission(PERM_ADMIN).unwrap_or(false)
        }
        _ => true,
    }
}

fn cmd_set_toggle(plugin: &TreeFeller, inv: &Invocation<'_>, enabled: bool) -> Result<i32> {
    let Sender::Player(uuid) = inv.sender() else {
        inv.reply(&Text::legacy(&plugin.i18n.raw("errors.player_only")))?;
        return Ok(0);
    };
    if !has_perm(&inv.sender(), PERM_TOGGLE) {
        inv.reply(&Text::legacy(&plugin.i18n.raw("errors.no_perm")))?;
        return Ok(0);
    }
    plugin.state.set_enabled_for(uuid, enabled);
    let key = if enabled {
        "cmd.toggle.on"
    } else {
        "cmd.toggle.off"
    };
    inv.reply(&Text::legacy(&plugin.i18n.raw(key)))?;
    Ok(1)
}

fn cmd_toggle(plugin: &TreeFeller, inv: &Invocation<'_>) -> Result<i32> {
    let Sender::Player(uuid) = inv.sender() else {
        inv.reply(&Text::legacy(&plugin.i18n.raw("errors.player_only")))?;
        return Ok(0);
    };
    if !has_perm(&inv.sender(), PERM_TOGGLE) {
        inv.reply(&Text::legacy(&plugin.i18n.raw("errors.no_perm")))?;
        return Ok(0);
    }
    let def = plugin.state.config().default_enabled;
    let now_on = plugin.state.toggle_player(uuid, def);
    let key = if now_on {
        "cmd.toggle.on"
    } else {
        "cmd.toggle.off"
    };
    inv.reply(&Text::legacy(&plugin.i18n.raw(key)))?;
    Ok(1)
}

fn cmd_reload(plugin: &TreeFeller, inv: &Invocation<'_>) -> Result<i32> {
    if !has_perm(&inv.sender(), PERM_RELOAD) {
        inv.reply(&Text::legacy(&plugin.i18n.raw("errors.no_perm")))?;
        return Ok(0);
    }
    let warnings = plugin.state.reload();
    let locale = plugin.state.config().locale.clone();
    plugin.i18n.set_locale(&locale);
    plugin.i18n.reload();
    for w in warnings {
        soulshale_plugin::warn!("{PLUGIN_ID}: {w}");
    }
    inv.reply(&Text::legacy(&plugin.i18n.raw("cmd.reload.ok")))?;
    Ok(1)
}

fn cmd_config(plugin: &TreeFeller, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let Sender::Player(uuid) = inv.sender() else {
        inv.reply(&Text::legacy(&plugin.i18n.raw("errors.gui_player_only")))?;
        return Ok(0);
    };
    if !has_perm(&inv.sender(), PERM_CONFIG) {
        inv.reply(&Text::legacy(&plugin.i18n.raw("errors.no_perm")))?;
        return Ok(0);
    }
    let st = Arc::clone(&plugin.state);
    let i18n = Arc::clone(&plugin.i18n);
    let menus = Arc::clone(&plugin.menus);
    let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
        open_config_gui(&st, &i18n, pctx, uuid, &menus)
    });
    Ok(1)
}

fn cmd_status(plugin: &TreeFeller, inv: &Invocation<'_>) -> Result<i32> {
    let cfg = plugin.state.config();
    let self_state = match inv.sender() {
        Sender::Player(u) => {
            if plugin.state.is_enabled_for(u, cfg.default_enabled) {
                plugin.i18n.raw("cmd.status.on")
            } else {
                plugin.i18n.raw("cmd.status.off")
            }
        }
        _ => plugin.i18n.raw("cmd.status.na"),
    };
    let tools = cfg.tools.len().to_string();
    let trees = cfg.trees.len().to_string();
    let min_logs = cfg.required_logs.to_string();
    let max_logs = cfg.max_logs.to_string();
    let min_leaves = cfg.required_leaves.to_string();
    let replant = cfg.replant_saplings.to_string();
    let felled = plugin.state.trees_felled().to_string();
    inv.reply(&Text::legacy(&plugin.i18n.get(
        "cmd.status",
        &[
            ("version", env!("CARGO_PKG_VERSION")),
            ("state", &self_state),
            ("tools", &tools),
            ("trees", &trees),
            ("min_logs", &min_logs),
            ("max_logs", &max_logs),
            ("min_leaves", &min_leaves),
            ("replant", &replant),
            ("felled", &felled),
        ],
    )))?;
    Ok(1)
}

fn cmd_version(plugin: &TreeFeller, inv: &Invocation<'_>) -> Result<i32> {
    let cfg = plugin.state.config();
    let src = cfg
        .source_path
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "<defaults>".to_owned());
    inv.reply(&Text::legacy(&plugin.i18n.get(
        "cmd.version",
        &[("version", env!("CARGO_PKG_VERSION")), ("config", &src)],
    )))?;
    Ok(1)
}

fn cmd_help(plugin: &TreeFeller, inv: &Invocation<'_>) -> Result<i32> {
    inv.reply(&Text::legacy(&plugin.i18n.raw("help.usage")))?;
    Ok(1)
}

fn register_events(load: &mut Load<TreeFeller, Concurrent>) -> Result<()> {
    load.on::<event::PlayerLeave>().handle(|plugin, _ctx, e| {
        plugin.state.on_player_leave(e.player());
        plugin.menus.close(e.player());
        Ok(())
    })?;

    load.on::<event::BlockBreak>()
        .priority(Priority::NORMAL)
        .handle(|plugin, ctx, e| {
            if e.is_cancelled() {
                return Ok(());
            }
            let player_uuid = e.player();
            let player_key = player_uuid.to_u128();
            if player_key == 0 || plugin.state.active_fellers.contains_key(&player_key) {
                return Ok(());
            }
            let cfg = plugin.state.config();

            // Permission check (fail-closed)
            let player = Player::new(player_uuid);
            if !player.has_permission(PERM_FELLER).unwrap_or(false)
                && !player.has_permission(PERM_ADMIN).unwrap_or(false)
            {
                return Ok(());
            }
            for req in &cfg.required_permissions {
                if !player.has_permission(req).unwrap_or(false) {
                    return Ok(());
                }
            }

            // Player toggle check
            if !plugin.state.is_enabled_for(player_uuid, cfg.default_enabled) {
                return Ok(());
            }

            // World whitelist/blacklist check
            let world_name = world_name_of(e.world()).unwrap_or_else(|| "world".to_owned());
            if !cfg.is_world_allowed(&world_name) {
                return Ok(());
            }

            // Held tool lookup
            let held = match ctx.entity(player_uuid).slot("weapon.mainhand") {
                Ok(h) if !h.is_empty() => h,
                _ => return Ok(()),
            };
            let tool_key = held
                .kind()
                .ok()
                .and_then(|k| k.name().ok())
                .unwrap_or_default();
            let tool_mat = normalize_material(&tool_key);
            let Some(tool_def) = cfg.match_tool(&tool_mat) else {
                return Ok(());
            };
            for req in &tool_def.required_permissions {
                if !player.has_permission(req).unwrap_or(false) {
                    return Ok(());
                }
            }

            // Origin block check
            let origin = e.pos();
            let origin_pos = Pos3::from(origin);
            let world_mut = ctx.world(e.world());
            let event_state = BlockState(e.state());
            let origin_state = if event_state != BlockState::NONE {
                event_state
            } else {
                match world_mut.block(origin) {
                    Ok(s) if s != BlockState::NONE => s,
                    _ => return Ok(()),
                }
            };
            let origin_text = origin_state.text().unwrap_or_default();
            let origin_info = BlockInfo::from_state_text(&origin_text);
            let candidates = cfg.candidate_trees(&origin_info.material);
            if candidates.is_empty() {
                return Ok(());
            }

            // Sneak state check (authoritative `player_flag::SNEAKING`, with `prop::SNEAKING` fallback)
            let sneaking = ctx
                .player(player_uuid)
                .state()
                .map(|st| (st.flags & player_flag::SNEAKING) != 0)
                .unwrap_or_else(|_| {
                    ctx.entity(player_uuid)
                        .get(prop::SNEAKING)
                        .ok()
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
                });

            // Check enchantment requirements on tool
            let enchants_snbt = held
                .component("minecraft:enchantments")
                .unwrap_or_default();
            for (ench, min_lvl) in &tool_def.required_enchantments {
                if parse_enchant_level_from_snbt(&enchants_snbt, ench) < *min_lvl {
                    return Ok(());
                }
            }
            for (ench, ban_lvl) in &tool_def.banned_enchantments {
                if parse_enchant_level_from_snbt(&enchants_snbt, ench) >= *ban_lvl {
                    return Ok(());
                }
            }

            // Try each candidate TreeDef in order
            let mut matched: Option<(&TreeDef, EffectiveScanParams, detector::DetectedTree)> = None;
            for tree in candidates {
                if let Some(allowed) = &tool_def.allowed_trees
                    && !allowed.contains(&tree.index)
                {
                    continue;
                }
                let params = cfg.effective_scan_params(tree, tool_def);
                if sneaking && !params.with_sneak {
                    continue;
                }
                if !sneaking && !params.without_sneak {
                    continue;
                }
                if plugin
                    .state
                    .check_cooldown(player_uuid, params.cooldown_ticks)
                    .is_some()
                {
                    return Ok(());
                }
                let detected = detect_tree(origin_pos, tree, &cfg, &params, |pos| {
                    if pos == origin_pos {
                        return Some(origin_info.clone());
                    }
                    let st = world_mut.block(BlockPos::from(pos)).ok()?;
                    if st == BlockState::NONE {
                        return None;
                    }
                    let txt = st.text().ok()?;
                    Some(BlockInfo::from_state_text(&txt))
                });
                if let Ok(found) = detected {
                    matched = Some((tree, params, found));
                    break;
                }
            }

            let Some((tree_def, params, detected)) = matched else {
                return Ok(());
            };

            // Tool durability & prevent-breakage check
            let unbreaking_lvl = parse_unbreaking_from_snbt(&enchants_snbt);
            let is_unbreakable = params.respect_unbreakable
                && held
                    .component("minecraft:unbreakable")
                    .map(|s| !s.is_empty())
                    .unwrap_or(false);
            let max_damage = held
                .component("minecraft:max_damage")
                .ok()
                .and_then(|s| s.trim().parse::<i32>().ok())
                .or_else(|| default_tool_max_damage(&tool_mat));
            let current_damage = held
                .component("minecraft:damage")
                .ok()
                .and_then(|s| s.trim().parse::<i32>().ok())
                .unwrap_or(0);

            if let Some(max_d) = max_damage {
                let remaining = (max_d - current_damage).max(0);
                if let Some(min_d) = tool_def.min_durability
                    && remaining < min_d
                {
                    return Ok(());
                }
                if let Some(max_d_req) = tool_def.max_durability
                    && remaining > max_d_req
                {
                    return Ok(());
                }
                if max_d > 0 {
                    let pct = f64::from(remaining) / f64::from(max_d);
                    if let Some(min_pct) = tool_def.min_durability_percent
                        && pct < min_pct
                    {
                        return Ok(());
                    }
                    if let Some(max_pct) = tool_def.max_durability_percent
                        && pct > max_pct
                    {
                        return Ok(());
                    }
                }
                if params.prevent_breakage && !is_unbreakable {
                    let needed = expected_durability_damage(
                        detected.logs.len(),
                        params.damage_mult,
                        unbreaking_lvl,
                        params.respect_unbreaking,
                    );
                    if needed >= remaining {
                        return Ok(());
                    }
                }
            }

            // Protection check for every log block using `services::may(Action::Break, ...)`
            let world_handle = e.world();
            let world = World(world_handle);
            for &log_pos in &detected.logs {
                if !services::may(
                    Some(player_uuid),
                    Action::Break,
                    world,
                    BlockPos::from(log_pos),
                )
                .unwrap_or(false)
                {
                    return Ok(());
                }
            }

            // Perform felling (guarded per-player with RAII drop guard against re-entrant events/panics)
            plugin.state.active_fellers.insert(player_key, ());
            let _fell_guard = ActiveFellGuard {
                state: &plugin.state,
                key: player_key,
            };
            let air = BlockState::parse("minecraft:air").unwrap_or(BlockState::NONE);
            let mut rng = rand::rng();
            let mut broken_logs = 0usize;

            for &log_pos in &detected.logs {
                if log_pos == origin_pos {
                    broken_logs += 1;
                    continue;
                }
                let raw_pos = BlockPos::from(log_pos);
                let Ok(st) = world_mut.block(raw_pos) else {
                    continue;
                };
                if st == BlockState::NONE {
                    continue;
                }
                let info = BlockInfo::from_state_text(&st.text().unwrap_or_default());
                if let Some(converted) = cfg.block_conversions.get(&info.material) {
                    if let Ok(conv_state) = BlockState::parse(&to_namespaced(converted)) {
                        let _ = world_mut.set_block(raw_pos, conv_state);
                    }
                    continue;
                }
                // Only award drops and count log when `set_block` actually succeeds (prevents dupes).
                if world_mut.set_block(raw_pos, air).is_err() {
                    continue;
                }
                broken_logs += 1;

                if cfg.log_drop_chance >= 1.0 || rng.random::<f64>() < cfg.log_drop_chance {
                    let drop_mat = cfg
                        .drop_conversions
                        .get(&info.material)
                        .map(String::as_str)
                        .unwrap_or(&info.material);
                    deliver_drop(
                        ctx,
                        &world_mut,
                        player_uuid,
                        raw_pos,
                        drop_mat,
                        params.log_behavior,
                    );
                }
            }

            for &leaf_pos in &detected.leaves {
                let raw_leaf = BlockPos::from(leaf_pos);
                if !services::may(Some(player_uuid), Action::Break, world, raw_leaf)
                    .unwrap_or(false)
                {
                    continue;
                }
                let Ok(st) = world_mut.block(raw_leaf) else {
                    continue;
                };
                if st == BlockState::NONE {
                    continue;
                }
                let _ = world_mut.set_block(raw_leaf, air);
                // Optional leaf sapling drop when breaking leaves
                if (cfg.leaf_drop_chance >= 1.0 || rng.random::<f64>() < cfg.leaf_drop_chance)
                    && rng.random::<f64>() < 0.05
                    && let Some(sap) = tree_def
                        .saplings
                        .first()
                        .map(String::as_str)
                        .or_else(|| sapling_for_log(&origin_info.material))
                {
                    deliver_drop(
                        ctx,
                        &world_mut,
                        player_uuid,
                        raw_leaf,
                        sap,
                        params.leaf_behavior,
                    );
                }
            }

            // Optional sapling replanting scheduled 1 tick later on `Owner::World` so Vanilla
            // finishes breaking `origin` before the sapling is placed at the stump base.
            if params.replant_saplings {
                let sapling_mat = tree_def
                    .saplings
                    .first()
                    .cloned()
                    .or_else(|| sapling_for_log(&origin_info.material).map(str::to_owned));
                if let Some(sap) = sapling_mat {
                    let grass_set = tree_def.grass.clone().unwrap_or_else(|| cfg.grass.clone());
                    let max_sap = tree_def.max_saplings.unwrap_or(1);
                    let bases = detected.base_positions.clone();
                    let _ = scheduler::run_on(Owner::World(world_handle), 1, move |task_ctx| {
                        let wm = task_ctx.world(world_handle);
                        let Ok(sap_state) = BlockState::parse(&to_namespaced(&sap)) else {
                            return Ok(());
                        };
                        let mut planted = 0usize;
                        for base_pos in bases {
                            if planted >= max_sap {
                                break;
                            }
                            let raw_base = BlockPos::from(base_pos);
                            if let Ok(cur_st) = wm.block(raw_base)
                                && cur_st != BlockState::NONE
                            {
                                let cur_mat =
                                    BlockInfo::from_state_text(&cur_st.text().unwrap_or_default())
                                        .material;
                                if cur_mat != "AIR" && cur_mat != "CAVE_AIR" && cur_mat != "VOID_AIR"
                                {
                                    continue;
                                }
                            }
                            let below = BlockPos {
                                x: base_pos.x,
                                y: base_pos.y - 1,
                                z: base_pos.z,
                            };
                            let Ok(below_st) = wm.block(below) else {
                                continue;
                            };
                            let below_info =
                                BlockInfo::from_state_text(&below_st.text().unwrap_or_default());
                            if grass_set.contains(&below_info.material)
                                && services::may(
                                    Some(player_uuid),
                                    Action::Place,
                                    World(world_handle),
                                    raw_base,
                                )
                                .unwrap_or(false)
                            {
                                let _ = wm.set_block(raw_base, sap_state);
                                planted += 1;
                            }
                        }
                        Ok(())
                    });
                }
            }

            // Apply durability damage to tool
            if !is_unbreakable && broken_logs > 0 {
                let extra_logs = broken_logs.saturating_sub(1); // origin takes vanilla damage
                let dmg = calculate_durability_damage(
                    extra_logs,
                    params.damage_mult,
                    unbreaking_lvl,
                    params.respect_unbreaking,
                    &mut || rng.random::<f64>(),
                );
                if dmg > 0 {
                    apply_tool_damage(ctx, player_uuid, held, current_damage, dmg, max_damage);
                }
            }

            drop(_fell_guard);
            plugin.state.start_cooldown(player_uuid, params.cooldown_ticks);
            plugin
                .state
                .trees_felled_count
                .fetch_add(1, Ordering::Relaxed);
            plugin
                .state
                .logs_broken_count
                .fetch_add(broken_logs as u64, Ordering::Relaxed);

            Ok(())
        })?;

    Ok(())
}

fn world_name_of(handle: abi::WorldHandle) -> Option<String> {
    let mut name = None;
    let _ = World(handle).info(|info| {
        // SAFETY: The Soulshale host lends `info.folder` as a valid `abi::Str` slice for the
        // duration of this `World::info` closure.
        let folder = unsafe { abi_support::ffi::read_str(info.folder) }.unwrap_or("");
        // SAFETY: The Soulshale host lends `info.dimension` as a valid `abi::Str` slice for the
        // duration of this `World::info` closure.
        let dim = unsafe { abi_support::ffi::read_str(info.dimension) }.unwrap_or("");
        let chosen = if !folder.is_empty() { folder } else { dim };
        if !chosen.is_empty() {
            name = Some(chosen.to_owned());
        }
    });
    name
}

fn deliver_drop(
    ctx: &Ctx<'_>,
    world_mut: &soulshale_plugin::WorldMut<'_>,
    player_uuid: Uuid,
    pos: BlockPos,
    material: &str,
    behavior: FellBehavior,
) {
    let key_str = to_namespaced(material);
    let Ok(stack) = ItemStack::of(&key_str, 1) else {
        return;
    };
    if matches!(behavior, FellBehavior::Inventory) && ctx.player(player_uuid).give(&stack).is_ok() {
        return;
    }
    if let Ok(item_key) = Key::of("minecraft:item") {
        let snbt = stack
            .to_snbt()
            .map(|s| format!("{{Item:{s},PickupDelay:10}}"))
            .unwrap_or_default();
        if !snbt.is_empty() {
            let at = Vec3 {
                x: f64::from(pos.x) + 0.5,
                y: f64::from(pos.y) + 0.5,
                z: f64::from(pos.z) + 0.5,
            };
            let _ = world_mut.spawn(item_key, at, 0.0, 0.0, &snbt);
        }
    }
}

fn apply_tool_damage(
    ctx: &Ctx<'_>,
    player_uuid: Uuid,
    held: ItemStack,
    current_damage: i32,
    add_damage: i32,
    max_damage: Option<i32>,
) {
    let new_damage = current_damage.saturating_add(add_damage);
    if let Some(max_d) = max_damage
        && new_damage >= max_d
    {
        let _ = ctx
            .entity(player_uuid)
            .set_slot("weapon.mainhand", &ItemStack::from_handle(abi::item_stack::EMPTY));
        return;
    }
    let _ = held.set_component("minecraft:damage", &new_damage.to_string());
    let _ = ctx.entity(player_uuid).set_slot("weapon.mainhand", &held);
}

soulshale_plugin::export_plugin!(concurrent TreeFeller);
