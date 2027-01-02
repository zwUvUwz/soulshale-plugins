//! Runtime refresh engine for `tablistpro`: manages snapshots, diff-cached tablist
//! header/footer, player list names, scoreboard teams (sorting + prefix/suffix),
//! per-player sidebar scoreboards, bossbars, playerlist objectives, and `playerdata.yml`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

use dashmap::DashMap;
use parking_lot::{Mutex, RwLock};
use soulshale_abi::players::client_edition;
use soulshale_abi::worlds::world_flag;
use soulshale_plugin::bossbar::{BarColor, BarStyle, BossBar};
use soulshale_plugin::prelude::*;
use soulshale_plugin::scoreboard::{
    Board, CollisionRule, DisplaySlot, NumberFormat, RenderType, Team, TeamOptions, Visibility,
};
use soulshale_plugin::services::{self, Groups};
use soulshale_plugin::server;

use crate::animations::AnimationEngine;
use crate::cache::{
    CachedBossBarState, CachedScoreboardState, CachedTeamState, CpuMetrics, PlayerRenderCache,
};
use crate::conditions::{evaluate_disable_condition, evaluate_display_condition};
use crate::config::{BossBarDef, PlayerDataStore, ScoreboardDef, TabState};
use crate::placeholders::{PlayerSnapshot, ResolveEnv, resolve_host_placeholders, system_memory_mb};
use crate::render::{render_json, render_text, trailing_team_color};
use crate::sorting::{build_team_name, compute_sort_key, rank_to_list_order};

/// Sidebar objective name used on per-player [`Board`]s.
const SIDEBAR_OBJECTIVE: &str = "tab_sidebar";
/// Playerlist objective name used when `playerlist-objective.enabled` is true.
const PLAYERLIST_OBJECTIVE: &str = "tab_plist";

/// Invisible unique scoreboard entry names (up to 15 sidebar lines).
/// Using color-code reset pairs guarantees internal identifiers like `tab_sb_06`
/// can NEVER leak onto any Java, Bedrock, or legacy client.
const SIDEBAR_HOLDERS: [&str; 15] = [
    "§0§r", "§1§r", "§2§r", "§3§r", "§4§r", "§5§r", "§6§r", "§7§r", "§8§r", "§9§r", "§a§r", "§b§r",
    "§c§r", "§d§r", "§e§r",
];

/// Returns the invisible unique scoreboard holder string for sidebar line `idx`.
pub fn sidebar_holder(idx: usize) -> &'static str {
    SIDEBAR_HOLDERS.get(idx).copied().unwrap_or("§f§r")
}

/// Loaded snapshot of configuration + compiled animation engine swapped atomically on reload.
#[derive(Clone, Debug)]
pub struct LoadedBundle {
    pub state: Arc<TabState>,
    pub animations: Arc<AnimationEngine>,
}

/// Cached group and staff metadata for an online player, invalidated on join, world change,
/// reload, and `services::on_groups_changed`.
#[derive(Clone, Debug)]
struct CachedPlayerMeta {
    world: String,
    group: String,
    groups: Vec<String>,
    prefix: String,
    suffix: String,
    is_staff: bool,
}

/// Reused team + playerlist-objective state cached across staggered `refresh_batch` slices.
#[derive(Clone, Debug, Default)]
struct TeamBatchSnapshot {
    computed_teams: Vec<(Uuid, String, String, Option<CachedTeamState>)>,
    rank_by_uuid: HashMap<u128, i32>,
    team_rev: u64,
    precomputed_plo: Option<Vec<(String, i32, String)>>,
    snapshots: Vec<PlayerSnapshot>,
    date_str: String,
    time_str: String,
    last_build_ms: u64,
}

/// Core runtime state of `tablistpro`, shared across event handlers, commands, and scheduler.
#[derive(Debug)]
pub struct TabEngine {
    data_dir: PathBuf,
    bundle: RwLock<LoadedBundle>,
    playerdata: RwLock<PlayerDataStore>,
    caches: DashMap<u128, PlayerRenderCache>,
    player_meta_cache: DashMap<u128, CachedPlayerMeta>,
    player_perm_cache: DashMap<u128, HashMap<String, bool>>,
    world_name_cache: DashMap<(u32, u32), String>,
    player_boards: DashMap<u128, Arc<Board>>,
    player_bars: DashMap<u128, HashMap<String, Mutex<BossBar>>>,
    active_teams: DashMap<u128, String>,
    managed_teams: Mutex<HashSet<String>>,
    join_times_ms: DashMap<u128, u64>,
    last_team_batch: RwLock<Option<Arc<TeamBatchSnapshot>>>,
    refresh_cursor: AtomicUsize,
    team_revision: AtomicU64,
    refresh_in_progress: AtomicBool,
    hide_nametags_override: AtomicBool,
    start_instant: Instant,
    pub metrics: CpuMetrics,
}

impl TabEngine {
    /// Loads configuration and `playerdata.yml` from disk and initializes the engine.
    pub fn new(data_dir: PathBuf) -> Self {
        let state = Arc::new(TabState::load_from_disk(&data_dir));
        let animations = Arc::new(AnimationEngine::new(state.animations.clone()));
        let playerdata = PlayerDataStore::load_from_dir(&state.config_dir);

        Self {
            data_dir,
            bundle: RwLock::new(LoadedBundle { state, animations }),
            playerdata: RwLock::new(playerdata),
            caches: DashMap::new(),
            player_meta_cache: DashMap::new(),
            player_perm_cache: DashMap::new(),
            world_name_cache: DashMap::new(),
            player_boards: DashMap::new(),
            player_bars: DashMap::new(),
            active_teams: DashMap::new(),
            managed_teams: Mutex::new(HashSet::new()),
            join_times_ms: DashMap::new(),
            last_team_batch: RwLock::new(None),
            refresh_cursor: AtomicUsize::new(0),
            team_revision: AtomicU64::new(1),
            refresh_in_progress: AtomicBool::new(false),
            hide_nametags_override: AtomicBool::new(false),
            start_instant: Instant::now(),
            metrics: CpuMetrics::default(),
        }
    }

    /// Updates the merged nametag module's override forcing vanilla scoreboard-team nametags to
    /// `Visibility::Never`. Invalidates cached teams only when the flag actually flips.
    pub fn set_hide_nametags_override(&self, hide: bool) {
        let prev = self.hide_nametags_override.swap(hide, Ordering::Relaxed);
        if prev != hide {
            self.invalidate_all();
        }
    }

    /// Cheap snapshot of the active config and animation engine.
    pub fn bundle(&self) -> LoadedBundle {
        self.bundle.read().clone()
    }

    /// Current monotonic milliseconds since plugin load (drives deterministic animation frames).
    pub fn now_ms(&self) -> u64 {
        u64::try_from(self.start_instant.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Computes optimal scheduler period in ticks (1 tick = 50ms) from loaded animation intervals.
    pub fn recommended_period_ticks(&self) -> u64 {
        let bundle = self.bundle();
        let min_anim_ms = bundle
            .state
            .animations
            .values()
            .map(|a| a.change_interval_ms)
            .min()
            .unwrap_or(bundle.state.config.default_refresh_interval_ms);
        let effective_ms = min_anim_ms.min(bundle.state.config.default_refresh_interval_ms);
        (effective_ms / 50).clamp(1, 10)
    }

    /// Reloads all YAML files from disk, clears diff caches, resets CPU stats, and triggers an
    /// immediate refresh of all online players.
    pub fn reload(&self) -> Arc<TabState> {
        let fresh_state = Arc::new(TabState::load_from_disk(&self.data_dir));
        let fresh_anims = Arc::new(AnimationEngine::new(fresh_state.animations.clone()));
        let fresh_pd = PlayerDataStore::load_from_dir(&fresh_state.config_dir);

        *self.bundle.write() = LoadedBundle {
            state: Arc::clone(&fresh_state),
            animations: fresh_anims,
        };
        *self.playerdata.write() = fresh_pd;
        self.metrics.reset();

        // Clear caches & bossbars so every online player gets a clean re-render.
        self.caches.clear();
        self.player_meta_cache.clear();
        self.player_perm_cache.clear();
        self.world_name_cache.clear();
        *self.last_team_batch.write() = None;
        self.player_bars.clear();
        self.player_boards.clear();
        self.team_revision.fetch_add(1, Ordering::Relaxed);
        for player in Player::online().unwrap_or_default() {
            let _ = Board::show_main(player.uuid());
        }
        self.refresh_all();
        fresh_state
    }

    /// Marks a player as joined and immediately triggers their initial tablist/team render.
    pub fn on_player_join(&self, uuid: Uuid) {
        let key = uuid.to_u128();
        self.join_times_ms.insert(key, self.now_ms());
        self.caches.remove(&key);
        self.player_meta_cache.remove(&key);
        self.team_revision.fetch_add(1, Ordering::Relaxed);
        self.refresh_all();
    }

    /// Cleans up per-player caches, sidebar board, bossbars, and team membership on disconnect.
    pub fn on_player_leave(&self, uuid: Uuid, player_name: &str) {
        let key = uuid.to_u128();
        self.caches.remove(&key);
        self.player_meta_cache.remove(&key);
        self.player_perm_cache.remove(&key);
        self.join_times_ms.remove(&key);
        self.player_boards.remove(&key);
        self.player_bars.remove(&key);

        if let Some((_, old_team)) = self.active_teams.remove(&key) {
            let _ = Team::leave(player_name);
            let _ = Team::of(&old_team).remove();
            self.managed_teams.lock().remove(&old_team);
            self.team_revision.fetch_add(1, Ordering::Relaxed);
            for board_entry in self.player_boards.iter() {
                let _ = board_entry.value().remove_team(&old_team);
            }
            for mut cache_entry in self.caches.iter_mut() {
                cache_entry.value_mut().board_teams.remove(&old_team);
            }
        }
    }

    /// Invalidates a player's diff cache when they change world or groups/meta change.
    pub fn invalidate_player(&self, uuid: Uuid) {
        let key = uuid.to_u128();
        self.caches.remove(&key);
        self.player_meta_cache.remove(&key);
        self.player_perm_cache.remove(&key);
        self.team_revision.fetch_add(1, Ordering::Relaxed);
    }

    /// Invalidates all online players' diff caches (e.g. after `/tab group` or group change).
    pub fn invalidate_all(&self) {
        self.caches.clear();
        self.player_meta_cache.clear();
        self.player_perm_cache.clear();
        self.team_revision.fetch_add(1, Ordering::Relaxed);
    }

    /// Cleans up all plugin-owned boards, bossbars, and managed teams on plugin disable.
    pub fn shutdown(&self) {
        for player in Player::online().unwrap_or_default() {
            let _ = Board::show_main(player.uuid());
            let _ = player.set_list_name(&Text::plain(""));
        }
        self.player_boards.clear();
        self.player_bars.clear();
        self.caches.clear();
        self.player_meta_cache.clear();
        self.world_name_cache.clear();
        self.active_teams.clear();
        let teams: Vec<String> = self.managed_teams.lock().drain().collect();
        for t in teams {
            let _ = Team::of(&t).remove();
        }
    }

    /// Toggles or sets a player's sidebar scoreboard visibility and persists `playerdata.yml`
    /// when `remember-toggle-choice` is enabled. Returns the new visibility state.
    pub fn set_scoreboard_visibility(&self, uuid: Uuid, mode: ToggleMode) -> bool {
        let bundle = self.bundle();
        let sb_cfg = &bundle.state.config.scoreboard;
        let uuid_str = uuid_to_dashed(uuid);

        let new_visible = {
            let mut pd = self.playerdata.write();
            let current = pd.is_scoreboard_visible(&uuid_str, sb_cfg.hidden_by_default);
            let target = match mode {
                ToggleMode::Toggle => !current,
                ToggleMode::On => true,
                ToggleMode::Off => false,
            };
            pd.set_scoreboard_visible(&uuid_str, target, sb_cfg.hidden_by_default);
            if sb_cfg.remember_toggle_choice
                && let Err(err) = pd.save_to_dir(&bundle.state.config_dir)
            {
                soulshale_plugin::warn!("tablistpro: failed to save playerdata.yml: {err}");
            }
            target
        };

        let key = uuid.to_u128();
        if !new_visible {
            self.player_boards.remove(&key);
            let _ = Board::show_main(uuid);
        }
        if let Some(mut cache) = self.caches.get_mut(&key) {
            cache.scoreboard = CachedScoreboardState::default();
            cache.board_teams.clear();
        }
        self.refresh_all();
        new_visible
    }

    /// Forces a specific named scoreboard (from `config.yml`) for `uuid` (`/tab scoreboard show`).
    pub fn force_scoreboard(&self, uuid: Uuid, scoreboard_name: &str) -> bool {
        let bundle = self.bundle();
        let exists = bundle
            .state
            .config
            .scoreboard
            .scoreboards
            .iter()
            .any(|(n, _)| n.eq_ignore_ascii_case(scoreboard_name));
        if !exists {
            return false;
        }
        let canonical = bundle
            .state
            .config
            .scoreboard
            .scoreboards
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(scoreboard_name))
            .map(|(n, _)| n.clone())
            .unwrap_or_else(|| scoreboard_name.to_owned());

        let uuid_str = uuid_to_dashed(uuid);
        {
            let mut pd = self.playerdata.write();
            pd.set_scoreboard_visible(
                &uuid_str,
                true,
                bundle.state.config.scoreboard.hidden_by_default,
            );
            pd.forced_scoreboard.insert(uuid_str, canonical);
        }
        if let Some(mut cache) = self.caches.get_mut(&uuid.to_u128()) {
            cache.scoreboard = CachedScoreboardState::default();
        }
        self.refresh_all();
        true
    }

    /// Toggles or sets a player's bossbar visibility and persists `playerdata.yml` when configured.
    pub fn set_bossbar_visibility(&self, uuid: Uuid, mode: ToggleMode) -> bool {
        let bundle = self.bundle();
        let bb_cfg = &bundle.state.config.bossbar;
        let uuid_str = uuid_to_dashed(uuid);

        let new_visible = {
            let mut pd = self.playerdata.write();
            let current = pd.is_bossbar_visible(&uuid_str, bb_cfg.hidden_by_default);
            let target = match mode {
                ToggleMode::Toggle => !current,
                ToggleMode::On => true,
                ToggleMode::Off => false,
            };
            pd.set_bossbar_visible(&uuid_str, target, bb_cfg.hidden_by_default);
            if bb_cfg.remember_toggle_choice
                && let Err(err) = pd.save_to_dir(&bundle.state.config_dir)
            {
                soulshale_plugin::warn!("tablistpro: failed to save playerdata.yml: {err}");
            }
            target
        };

        if let Some(mut cache) = self.caches.get_mut(&uuid.to_u128()) {
            cache.bossbars.clear();
        }
        self.refresh_all();
        new_visible
    }

    /// Updates a group property in memory and persists `groups.yml` to disk.
    pub fn set_group_property(&self, group: &str, prop: &str, value: Option<String>) -> Result<()> {
        let mut next_state = (*self.bundle().state).clone();
        next_state.groups.set_property(group, prop, value);
        save_text_atomic(
            &next_state.config_dir,
            "groups.yml",
            &next_state
                .groups
                .to_yaml_string()
                .map_err(|e| Error::msg(format!("failed to serialize groups.yml: {e}")))?,
        )?;
        self.swap_state(next_state);
        Ok(())
    }

    /// Removes all properties of a group in memory and persists `groups.yml`.
    pub fn remove_group(&self, group: &str) -> Result<bool> {
        let mut next_state = (*self.bundle().state).clone();
        let removed = next_state.groups.remove_group(group);
        if removed {
            save_text_atomic(
                &next_state.config_dir,
                "groups.yml",
                &next_state
                    .groups
                    .to_yaml_string()
                    .map_err(|e| Error::msg(format!("failed to serialize groups.yml: {e}")))?,
            )?;
            self.swap_state(next_state);
        }
        Ok(removed)
    }

    /// Updates a user property in memory and persists `users.yml` to disk.
    pub fn set_user_property(&self, user: &str, prop: &str, value: Option<String>) -> Result<()> {
        let mut next_state = (*self.bundle().state).clone();
        next_state.users.set_property(user, prop, value);
        save_text_atomic(
            &next_state.config_dir,
            "users.yml",
            &next_state
                .users
                .to_yaml_string()
                .map_err(|e| Error::msg(format!("failed to serialize users.yml: {e}")))?,
        )?;
        self.swap_state(next_state);
        Ok(())
    }

    /// Removes all properties of a user in memory and persists `users.yml`.
    pub fn remove_user(&self, user: &str) -> Result<bool> {
        let mut next_state = (*self.bundle().state).clone();
        let removed = next_state.users.remove_user(user);
        if removed {
            save_text_atomic(
                &next_state.config_dir,
                "users.yml",
                &next_state
                    .users
                    .to_yaml_string()
                    .map_err(|e| Error::msg(format!("failed to serialize users.yml: {e}")))?,
            )?;
            self.swap_state(next_state);
        }
        Ok(removed)
    }

    fn swap_state(&self, next_state: TabState) {
        let animations = Arc::new(AnimationEngine::new(next_state.animations.clone()));
        *self.bundle.write() = LoadedBundle {
            state: Arc::new(next_state),
            animations,
        };
        self.caches.clear();
        self.player_meta_cache.clear();
        self.team_revision.fetch_add(1, Ordering::Relaxed);
        self.refresh_all();
    }

    /// Builds a live [`PlayerSnapshot`] for a single online player (used by `/tab parse`,
    /// `/tab dump`, `/tab debug`, and placeholder service queries).
    pub fn snapshot_single(&self, uuid: Uuid) -> Option<PlayerSnapshot> {
        let bundle = self.bundle();
        let online = Player::online().unwrap_or_default();
        let snaps = self.collect_snapshots(&online, &bundle.state);
        let target = uuid.to_u128();
        snaps.into_iter().find(|s| s.uuid.to_u128() == target)
    }

    /// Resolves `template` for a live player using all built-in TAB placeholders, animations,
    /// conditions, and `soulshale.services` placeholders.
    pub fn parse_for_player(&self, uuid: Uuid, template: &str) -> String {
        let bundle = self.bundle();
        let Some(snap) = self.snapshot_single(uuid) else {
            return bundle.animations.expand(template, self.now_ms());
        };
        let date_str = crate::placeholders::format_java_time(
            &bundle.state.config.placeholders.date_format,
            bundle.state.config.placeholders.time_offset_hours,
        );
        let time_str = crate::placeholders::format_java_time(
            &bundle.state.config.placeholders.time_format,
            bundle.state.config.placeholders.time_offset_hours,
        );
        let perm_fn = |node: &str| Player::new(uuid).has_permission(node).unwrap_or(false);
        let env = ResolveEnv {
            state: &bundle.state,
            animations: &bundle.animations,
            player: &snap,
            now_ms: self.now_ms(),
            date_str: &date_str,
            time_str: &time_str,
            external_resolver: &resolve_host_placeholders,
            perm_checker: &perm_fn,
        };
        env.resolve_text(template)
    }

    /// Resolves a TAB expansion placeholder `%tab_<params>%` for `soulshale.services`.
    pub fn resolve_tab_expansion(&self, player: Option<Uuid>, params: &str) -> Option<String> {
        let uuid = player?;
        let bundle = self.bundle();
        let uuid_str = uuid_to_dashed(uuid);
        match params {
            "scoreboard_visible" => {
                let vis = self
                    .playerdata
                    .read()
                    .is_scoreboard_visible(&uuid_str, bundle.state.config.scoreboard.hidden_by_default);
                Some(vis.to_string())
            }
            "bossbar_visible" => {
                let vis = self
                    .playerdata
                    .read()
                    .is_bossbar_visible(&uuid_str, bundle.state.config.bossbar.hidden_by_default);
                Some(vis.to_string())
            }
            "group" => self.snapshot_single(uuid).map(|s| s.group),
            prop => {
                let snap = self.snapshot_single(uuid)?;
                let raw = bundle.state.resolve_property(
                    &snap.uuid_str,
                    &snap.name,
                    &snap.group,
                    &snap.world,
                    prop,
                )?;
                Some(self.parse_for_player(uuid, raw))
            }
        }
    }

    /// Cached per-player permission lookup (invalidated on join/leave/world/group change/reload).
    #[inline]
    fn has_perm_cached(&self, uuid: Uuid, node: &str) -> bool {
        let key = uuid.to_u128();
        if let Some(map) = self.player_perm_cache.get(&key)
            && let Some(&val) = map.get(node)
        {
            return val;
        }
        let val = Player::new(uuid).has_permission(node).unwrap_or(false);
        self.player_perm_cache
            .entry(key)
            .or_default()
            .insert(node.to_owned(), val);
        val
    }

    /// Executes one full non-blocking diff-cached refresh tick across all online players.
    pub fn refresh_all(&self) {
        self.refresh_batch(1);
    }

    /// Executes a staggered slice of the per-player UI refresh across `slices` ticks,
    /// keeping sorting teams coherent while eliminating periodic 40ms spikes at 50+ players.
    pub fn refresh_batch(&self, slices: usize) {
        if self
            .refresh_in_progress
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return;
        }
        let _guard = ResetFlag(&self.refresh_in_progress);

        let online = match Player::online() {
            Ok(list) if !list.is_empty() => list,
            _ => return,
        };

        let tick_start = Instant::now();
        let bundle = self.bundle();
        let state = &bundle.state;
        let anims = &bundle.animations;
        let now_ms = self.now_ms();
        let mm = state.config.minimessage_support;
        let slices = slices.max(1);
        let slot = if slices == 1 {
            0
        } else {
            self.refresh_cursor.fetch_add(1, Ordering::Relaxed) % slices
        };
        let period_ms = state.config.default_refresh_interval_ms.max(200);
        let cached_batch = self.last_team_batch.read().clone();
        let need_full_snapshot = slices == 1
            || slot == 0
            || cached_batch
                .as_ref()
                .is_none_or(|b| b.snapshots.len() != online.len() || now_ms.saturating_sub(b.last_build_ms) >= period_ms);

        let batch: Arc<TeamBatchSnapshot> = if !need_full_snapshot
            && let Some(existing) = cached_batch
        {
            existing
        } else {
            let date_str = crate::placeholders::format_java_time(
                &state.config.placeholders.date_format,
                state.config.placeholders.time_offset_hours,
            );
            let time_str = crate::placeholders::format_java_time(
                &state.config.placeholders.time_format,
                state.config.placeholders.time_offset_hours,
            );

            // 1. Collect cheap thread-safe snapshots for all online players (with cached group/staff meta).
            let snap_start = Instant::now();
            let snapshots = self.collect_snapshots(&online, state);
            CpuMetrics::add(
                &self.metrics.snapshot_ns,
                u64::try_from(snap_start.elapsed().as_nanos()).unwrap_or(0),
            );

            // 2. Compute sorting keys and team states for all online players.
            let teams_start = Instant::now();
            let mut computed_teams: Vec<(Uuid, String, String, Option<CachedTeamState>)> =
                Vec::with_capacity(snapshots.len());
            let collision = if state.config.scoreboard_teams.enable_collision {
                CollisionRule::Always
            } else {
                CollisionRule::Never
            };
            let hide_for_nametag = self.hide_nametags_override.load(Ordering::Relaxed);
            let visibility = if state.config.scoreboard_teams.invisible_nametags || hide_for_nametag
            {
                Visibility::Never
            } else {
                Visibility::Always
            };
            let see_invisibles = state.config.scoreboard_teams.can_see_friendly_invisibles;

            for snap in &snapshots {
                let perm_fn = |node: &str| self.has_perm_cached(snap.uuid, node);
                let env = ResolveEnv {
                    state,
                    animations: anims,
                    player: snap,
                    now_ms,
                    date_str: &date_str,
                    time_str: &time_str,
                    external_resolver: &resolve_host_placeholders,
                    perm_checker: &perm_fn,
                };

                let sort_key = compute_sort_key(
                    &state.config.scoreboard_teams.sorting_types,
                    state.config.scoreboard_teams.case_sensitive_sorting,
                    &snap.group,
                    &snap.name,
                    &env,
                );

                let team_disabled = (!state.config.scoreboard_teams.enabled && !hide_for_nametag)
                    || evaluate_disable_condition(
                        state.config.scoreboard_teams.disable_condition.as_deref(),
                        &env,
                    );

                let team_state = if team_disabled {
                    None
                } else if !state.config.scoreboard_teams.enabled {
                    // Minimal hidden-nametag team owned solely by TabEngine when TAB teams are off
                    // but text-display nametags are active.
                    Some(CachedTeamState {
                        team_name: build_team_name(&sort_key, &snap.uuid_str),
                        prefix_json: r#"{"text":""}"#.to_owned(),
                        suffix_json: r#"{"text":""}"#.to_owned(),
                        color: None,
                        collision,
                        visibility: Visibility::Never,
                        see_invisibles,
                    })
                } else {
                    let team_name = build_team_name(&sort_key, &snap.uuid_str);
                    let raw_prefix = state
                        .resolve_property(
                            &snap.uuid_str,
                            &snap.name,
                            &snap.group,
                            &snap.world,
                            "tagprefix",
                        )
                        .unwrap_or("");
                    let raw_suffix = state
                        .resolve_property(
                            &snap.uuid_str,
                            &snap.name,
                            &snap.group,
                            &snap.world,
                            "tagsuffix",
                        )
                        .unwrap_or("");
                    let resolved_prefix = env.resolve_text(raw_prefix);
                    let resolved_suffix = env.resolve_text(raw_suffix);
                    let prefix_json = render_json(&resolved_prefix, mm);
                    let suffix_json = render_json(&resolved_suffix, mm);
                    let color = self
                        .caches
                        .get(&snap.uuid.to_u128())
                        .and_then(|c| c.team.as_ref().filter(|t| t.prefix_json == prefix_json).map(|t| t.color))
                        .unwrap_or_else(|| trailing_team_color(&resolved_prefix));

                    Some(CachedTeamState {
                        team_name,
                        prefix_json,
                        suffix_json,
                        color,
                        collision,
                        visibility,
                        see_invisibles,
                    })
                };

                computed_teams.push((snap.uuid, snap.name.clone(), sort_key, team_state));
            }

            let mut order_indices: Vec<usize> = (0..computed_teams.len()).collect();
            order_indices.sort_by(|&a, &b| {
                computed_teams[a]
                    .2
                    .cmp(&computed_teams[b].2)
                    .then_with(|| computed_teams[a].1.cmp(&computed_teams[b].1))
            });
            let mut rank_by_uuid: HashMap<u128, i32> = HashMap::with_capacity(order_indices.len());
            let total_players = order_indices.len();
            for (rank, &idx) in order_indices.iter().enumerate() {
                rank_by_uuid.insert(
                    computed_teams[idx].0.to_u128(),
                    rank_to_list_order(rank, total_players),
                );
            }

            let mut any_team_changed = false;
            for (uuid, player_name, _, team_opt) in &computed_teams {
                let key = uuid.to_u128();
                let mut cache = self.caches.entry(key).or_default();
                if let Some(team_state) = team_opt {
                    let (changed, prev_team) = cache.diff_team(team_state);
                    if changed {
                        any_team_changed = true;
                        if let Some(old_name) = prev_team {
                            let _ = Team::of(&old_name).remove();
                            self.managed_teams.lock().remove(&old_name);
                        }
                        apply_main_team(team_state, player_name);
                        self.active_teams.insert(key, team_state.team_name.clone());
                        self.managed_teams
                            .lock()
                            .insert(team_state.team_name.clone());
                        self.metrics.packets_sent.fetch_add(1, Ordering::Relaxed);
                    } else {
                        self.metrics.cache_hits.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            let team_rev = if any_team_changed {
                self.team_revision.fetch_add(1, Ordering::Relaxed) + 1
            } else {
                self.team_revision.load(Ordering::Relaxed)
            };
            CpuMetrics::add(
                &self.metrics.teams_ns,
                u64::try_from(teams_start.elapsed().as_nanos()).unwrap_or(0),
            );

            let plo = &state.config.playerlist_objective;
            let precomputed_plo: Option<Vec<(String, i32, String)>> = if plo.enabled {
                Some(
                    snapshots
                        .iter()
                        .map(|other| {
                            let other_perm = |node: &str| self.has_perm_cached(other.uuid, node);
                            let other_env = ResolveEnv {
                                state,
                                animations: anims,
                                player: other,
                                now_ms,
                                date_str: &date_str,
                                time_str: &time_str,
                                external_resolver: &resolve_host_placeholders,
                                perm_checker: &other_perm,
                            };
                            let val_str = other_env.resolve_text(&plo.value);
                            let score_val = val_str.trim().parse::<i32>().unwrap_or(0);
                            let fancy_json = render_json(&other_env.resolve_text(&plo.fancy_value), mm);
                            (other.name.clone(), score_val, fancy_json)
                        })
                        .collect(),
                )
            } else {
                None
            };

            let fresh = Arc::new(TeamBatchSnapshot {
                computed_teams,
                rank_by_uuid,
                team_rev,
                precomputed_plo,
                snapshots,
                date_str,
                time_str,
                last_build_ms: now_ms,
            });
            *self.last_team_batch.write() = Some(Arc::clone(&fresh));
            fresh
        };

        let snapshots = &batch.snapshots;
        let computed_teams = &batch.computed_teams;
        let rank_by_uuid = &batch.rank_by_uuid;
        let team_rev = batch.team_rev;
        let precomputed_plo = &batch.precomputed_plo;
        let date_str = &batch.date_str;
        let time_str = &batch.time_str;

        // 3. Per-player updates (staggered across `slices` ticks to eliminate frame spikes).
        let (start_idx, end_idx) = if slices == 1 || snapshots.len() <= 8 {
            (0, snapshots.len())
        } else {
            let batch_size = snapshots.len().div_ceil(slices);
            let start = (slot * batch_size).min(snapshots.len());
            let end = (start + batch_size).min(snapshots.len());
            (start, end)
        };
        for snap in &snapshots[start_idx..end_idx] {
            let player = Player::new(snap.uuid);
            let perm_fn = |node: &str| self.has_perm_cached(snap.uuid, node);
            let env = ResolveEnv {
                state,
                animations: anims,
                player: snap,
                now_ms,
                date_str,
                time_str,
                external_resolver: &resolve_host_placeholders,
                perm_checker: &perm_fn,
            };

            // 3a. Header & Footer
            let hf_start = Instant::now();
            self.update_header_footer(&player, snap, &env, mm);
            CpuMetrics::add(
                &self.metrics.header_footer_ns,
                u64::try_from(hf_start.elapsed().as_nanos()).unwrap_or(0),
            );

            // 3b. Tablist player display name & list_order
            let name_start = Instant::now();
            let list_order = rank_by_uuid.get(&snap.uuid.to_u128()).copied().unwrap_or(0);
            self.update_tablist_name(&player, snap, &env, list_order, mm);
            CpuMetrics::add(
                &self.metrics.tablist_names_ns,
                u64::try_from(name_start.elapsed().as_nanos()).unwrap_or(0),
            );

            // 3c. Scoreboard sidebar (+ mirrored teams on personal Board)
            let sb_start = Instant::now();
            self.update_scoreboard(
                snap,
                &env,
                computed_teams,
                team_rev,
                precomputed_plo.as_deref(),
                mm,
            );
            CpuMetrics::add(
                &self.metrics.scoreboard_ns,
                u64::try_from(sb_start.elapsed().as_nanos()).unwrap_or(0),
            );

            // 3d. Bossbars
            let bb_start = Instant::now();
            self.update_bossbars(snap, &env, mm);
            CpuMetrics::add(
                &self.metrics.bossbar_ns,
                u64::try_from(bb_start.elapsed().as_nanos()).unwrap_or(0),
            );
        }

        self.metrics.ticks.fetch_add(1, Ordering::Relaxed);
        CpuMetrics::add(
            &self.metrics.total_ns,
            u64::try_from(tick_start.elapsed().as_nanos()).unwrap_or(0),
        );
    }

    fn update_header_footer(
        &self,
        player: &Player,
        snap: &PlayerSnapshot,
        env: &ResolveEnv<'_>,
        mm: bool,
    ) {
        let hf = &env.state.config.header_footer;
        if !hf.enabled || evaluate_disable_condition(hf.disable_condition.as_deref(), env) {
            return;
        }

        // Check per-user/per-group `header`/`footer` override first; else pick first matching design.
        let design = hf
            .designs
            .iter()
            .find(|(_, d)| evaluate_display_condition(d.display_condition.as_deref(), env))
            .map(|(_, d)| d);

        let raw_header = env
            .state
            .resolve_property(&snap.uuid_str, &snap.name, &snap.group, &snap.world, "header")
            .map(str::to_owned)
            .or_else(|| design.map(|d| d.header.join("\n")))
            .unwrap_or_default();

        let raw_footer = env
            .state
            .resolve_property(&snap.uuid_str, &snap.name, &snap.group, &snap.world, "footer")
            .map(str::to_owned)
            .or_else(|| design.map(|d| d.footer.join("\n")))
            .unwrap_or_default();

        let resolved_header = env.resolve_text(&raw_header);
        let resolved_footer = env.resolve_text(&raw_footer);
        let mut cache = self.caches.entry(snap.uuid.to_u128()).or_default();
        if cache.header_raw.as_deref() == Some(resolved_header.as_str())
            && cache.footer_raw.as_deref() == Some(resolved_footer.as_str())
        {
            self.metrics.cache_hits.fetch_add(1, Ordering::Relaxed);
            return;
        }
        cache.header_raw = Some(resolved_header.clone());
        cache.footer_raw = Some(resolved_footer.clone());
        let header_text = render_text(&resolved_header, mm);
        let footer_text = render_text(&resolved_footer, mm);

        if cache.diff_header_footer(header_text.as_str(), footer_text.as_str()) {
            let _ = player.tab_list(&header_text, &footer_text);
            self.metrics.packets_sent.fetch_add(1, Ordering::Relaxed);
        } else {
            self.metrics.cache_hits.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn update_tablist_name(
        &self,
        player: &Player,
        snap: &PlayerSnapshot,
        env: &ResolveEnv<'_>,
        list_order: i32,
        mm: bool,
    ) {
        let tnf = &env.state.config.tablist_name_formatting;
        if !tnf.enabled || evaluate_disable_condition(tnf.disable_condition.as_deref(), env) {
            return;
        }

        let raw_prefix = env
            .state
            .resolve_property(
                &snap.uuid_str,
                &snap.name,
                &snap.group,
                &snap.world,
                "tabprefix",
            )
            .unwrap_or("");
        let raw_name = env
            .state
            .resolve_property(
                &snap.uuid_str,
                &snap.name,
                &snap.group,
                &snap.world,
                "customtabname",
            )
            .unwrap_or("%player%");
        let raw_suffix = env
            .state
            .resolve_property(
                &snap.uuid_str,
                &snap.name,
                &snap.group,
                &snap.world,
                "tabsuffix",
            )
            .unwrap_or("");

        // Sanitize stray literal `\n` escapes (present in some legacy groups.yml entries).
        let clean_name = raw_name.replace("\\n", "");
        let combined = format!(
            "{}{}{}",
            env.resolve_text(raw_prefix),
            env.resolve_text(&clean_name),
            env.resolve_text(raw_suffix)
        );
        let mut cache = self.caches.entry(snap.uuid.to_u128()).or_default();
        if cache.list_name_raw.as_deref() != Some(combined.as_str()) {
            cache.list_name_raw = Some(combined.clone());
            let rendered = render_text(&combined, mm);
            if cache.diff_list_name(rendered.as_str()) {
                let _ = player.set_list_name(&rendered);
                self.metrics.packets_sent.fetch_add(1, Ordering::Relaxed);
            } else {
                self.metrics.cache_hits.fetch_add(1, Ordering::Relaxed);
            }
        } else {
            self.metrics.cache_hits.fetch_add(1, Ordering::Relaxed);
        }

        if env.state.config.scoreboard_teams.enabled && cache.diff_list_order(list_order) {
            let _ = player.set_list_order(list_order);
            self.metrics.packets_sent.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn update_scoreboard(
        &self,
        snap: &PlayerSnapshot,
        env: &ResolveEnv<'_>,
        computed_teams: &[(Uuid, String, String, Option<CachedTeamState>)],
        team_rev: u64,
        precomputed_plo: Option<&[(String, i32, String)]>,
        mm: bool,
    ) {
        let key = snap.uuid.to_u128();
        let sb_cfg = &env.state.config.scoreboard;
        if !sb_cfg.enabled {
            if self.player_boards.remove(&key).is_some() {
                let _ = Board::show_main(snap.uuid);
            }
            return;
        }

        // Respect `delay-on-join-milliseconds`.
        if sb_cfg.delay_on_join_ms > 0
            && let Some(joined_at) = self.join_times_ms.get(&key)
            && env.now_ms.saturating_sub(*joined_at) < sb_cfg.delay_on_join_ms
        {
            return;
        }

        let (visible, forced) = {
            let pd = self.playerdata.read();
            (
                pd.is_scoreboard_visible(&snap.uuid_str, sb_cfg.hidden_by_default),
                pd.forced_scoreboard.get(&snap.uuid_str).cloned(),
            )
        };

        let selected: Option<(&str, &ScoreboardDef)> = if !visible {
            None
        } else if let Some(ref forced_name) = forced {
            sb_cfg
                .scoreboards
                .iter()
                .find(|(n, _)| n == forced_name)
                .map(|(n, d)| (n.as_str(), d))
        } else {
            sb_cfg
                .scoreboards
                .iter()
                .find(|(_, d)| evaluate_display_condition(d.display_condition.as_deref(), env))
                .map(|(n, d)| (n.as_str(), d))
        };

        let Some((sb_name, sb_def)) = selected else {
            if self.player_boards.remove(&key).is_some() {
                let _ = Board::show_main(snap.uuid);
            }
            if let Some(mut cache) = self.caches.get_mut(&key) {
                cache.scoreboard = CachedScoreboardState::default();
                cache.board_teams.clear();
            }
            return;
        };

        let title_resolved = env.resolve_text(&sb_def.title);
        let mut raw_lines: Vec<String> = Vec::with_capacity(sb_def.lines.len().min(15));
        for raw_line in sb_def.lines.iter().take(15) {
            raw_lines.push(env.resolve_text(raw_line));
        }

        // Fast-path: if raw resolved title & lines are unchanged and board exists, skip JSON rendering.
        let needs_sb_render = self
            .caches
            .get(&key)
            .is_none_or(|c| {
                c.scoreboard.active_name.as_deref() != Some(sb_name)
                    || c.scoreboard_title_raw.as_deref() != Some(title_resolved.as_str())
                    || c.scoreboard_lines_raw != raw_lines
            });
        let next_state = if needs_sb_render || !self.player_boards.contains_key(&key) {
            let title_text = render_text(&title_resolved, mm);
            let mut rendered_lines: Vec<(String, Option<String>)> =
                Vec::with_capacity(raw_lines.len());
            for resolved in &raw_lines {
                if let Some((left, right)) = resolved.split_once("||") {
                    rendered_lines.push((render_json(left, mm), Some(render_json(right, mm))));
                } else {
                    rendered_lines.push((render_json(resolved, mm), None));
                }
            }
            Some(CachedScoreboardState {
                active_name: Some(sb_name.to_owned()),
                title_json: title_text.as_str().to_owned(),
                lines: rendered_lines,
            })
        } else {
            None
        };

        // Ensure per-player `Board` exists and is shown to this player.
        let mut created_board = false;
        let board = if let Some(existing) = self.player_boards.get(&key) {
            Arc::clone(existing.value())
        } else {
            let Ok(new_board) = Board::new() else {
                return;
            };
            let arc = Arc::new(new_board);
            let _ = arc.show(snap.uuid);
            self.player_boards.insert(key, Arc::clone(&arc));
            created_board = true;
            arc
        };

        let mut cache = self.caches.entry(key).or_default();

        // Sync sidebar objective + lines ONLY if changed.
        if let Some(next_state) = next_state {
            cache.scoreboard_title_raw = Some(title_resolved);
            cache.scoreboard_lines_raw = raw_lines;
            let prev_line_count = cache.scoreboard.lines.len();
            if created_board || cache.diff_scoreboard(&next_state) {
                let _ = board.objective_with(
                    SIDEBAR_OBJECTIVE,
                    Text::json(next_state.title_json.clone()),
                    RenderType::Integer,
                    &NumberFormat::Blank,
                );
                let _ = board.display(SIDEBAR_OBJECTIVE, DisplaySlot::Sidebar);

                let count = next_state.lines.len();
                for (idx, (left_json, right_opt)) in next_state.lines.iter().enumerate() {
                    let holder = sidebar_holder(idx);
                    let score = i32::try_from(count.saturating_sub(idx)).unwrap_or(0);
                    let display = if is_empty_json_component(left_json) {
                        Text::plain(" ")
                    } else {
                        Text::json(left_json.clone())
                    };
                    let fmt = match right_opt {
                        Some(right_json) => NumberFormat::Fixed(Text::json(right_json.clone())),
                        None => NumberFormat::Blank,
                    };
                    let _ = board.set_score_with(
                        SIDEBAR_OBJECTIVE,
                        holder,
                        score,
                        Some(&display),
                        &fmt,
                    );
                }
                for idx in count..prev_line_count {
                    let holder = sidebar_holder(idx);
                    let _ = board.reset_score(Some(SIDEBAR_OBJECTIVE), holder);
                }
                self.metrics.packets_sent.fetch_add(1, Ordering::Relaxed);
            } else {
                self.metrics.cache_hits.fetch_add(1, Ordering::Relaxed);
            }
        } else {
            self.metrics.cache_hits.fetch_add(1, Ordering::Relaxed);
        }

        // Mirror scoreboard teams onto this player's personal `Board` only when a team changed
        // or the board was just created (`team_rev` revision check).
        if created_board || cache.board_teams_rev != team_rev {
            let mut live_team_names: HashSet<&str> = HashSet::with_capacity(computed_teams.len());
            for (_, player_name, _, team_opt) in computed_teams {
                if let Some(team_state) = team_opt {
                    live_team_names.insert(team_state.team_name.as_str());
                    let needs_update =
                        cache.board_teams.get(&team_state.team_name) != Some(team_state);
                    if needs_update {
                        let opts = team_state_to_options(team_state);
                        let _ = board.team(&team_state.team_name, &opts);
                        let _ = board.join_team(&team_state.team_name, &[player_name.as_str()]);
                        cache
                            .board_teams
                            .insert(team_state.team_name.clone(), team_state.clone());
                    }
                }
            }
            // Remove stale teams no longer active on this board.
            let stale: Vec<String> = cache
                .board_teams
                .keys()
                .filter(|k| !live_team_names.contains(k.as_str()))
                .cloned()
                .collect();
            for old in stale {
                let _ = board.remove_team(&old);
                cache.board_teams.remove(&old);
            }
            cache.board_teams_rev = team_rev;
        }

        // Optional `playerlist-objective` on the player's personal board (using hoisted scores).
        let plo = &env.state.config.playerlist_objective;
        if let Some(scores) = precomputed_plo
            && !evaluate_disable_condition(plo.disable_condition.as_deref(), env)
        {
            if !cache.list_objective_active {
                let render_type = if plo.render_type.eq_ignore_ascii_case("HEARTS") {
                    RenderType::Hearts
                } else {
                    RenderType::Integer
                };
                let title = render_text(&env.resolve_text(&plo.title), mm);
                let _ = board.objective_with(
                    PLAYERLIST_OBJECTIVE,
                    title,
                    render_type,
                    &NumberFormat::Default,
                );
                let _ = board.display(PLAYERLIST_OBJECTIVE, DisplaySlot::List);
                cache.list_objective_active = true;
            }
            for (other_name, score_val, fancy_json) in scores {
                let unchanged = cache
                    .list_objective_scores
                    .get(other_name.as_str())
                    .is_some_and(|(s, fj)| *s == *score_val && fj == fancy_json);
                if !unchanged {
                    let fmt = if fancy_json.is_empty() {
                        NumberFormat::Default
                    } else {
                        NumberFormat::Fixed(Text::json(fancy_json.clone()))
                    };
                    let _ = board.set_score_with(
                        PLAYERLIST_OBJECTIVE,
                        other_name,
                        *score_val,
                        None,
                        &fmt,
                    );
                    cache
                        .list_objective_scores
                        .insert(other_name.clone(), (*score_val, fancy_json.clone()));
                }
            }
        }
    }

    fn update_bossbars(&self, snap: &PlayerSnapshot, env: &ResolveEnv<'_>, mm: bool) {
        let key = snap.uuid.to_u128();
        let bb_cfg = &env.state.config.bossbar;
        if !bb_cfg.enabled || bb_cfg.bars.is_empty() {
            self.player_bars.remove(&key);
            return;
        }

        let user_visible = self
            .playerdata
            .read()
            .is_bossbar_visible(&snap.uuid_str, bb_cfg.hidden_by_default);

        let mut cache = self.caches.entry(key).or_default();

        for (bar_name, def) in &bb_cfg.bars {
            if def.announcement_bar {
                continue;
            }
            let cond_ok = user_visible
                && evaluate_display_condition(def.display_condition.as_deref(), env);
            let next_state = compute_bossbar_state(def, env, cond_ok, mm);

            if !cache.diff_bossbar(bar_name, &next_state) {
                self.metrics.cache_hits.fetch_add(1, Ordering::Relaxed);
                continue;
            }

            let mut bars_map = self.player_bars.entry(key).or_default();
            if !next_state.visible {
                if let Some(bar_lock) = bars_map.get(bar_name) {
                    let _ = bar_lock.lock().hide(&[snap.uuid]);
                }
                self.metrics.packets_sent.fetch_add(1, Ordering::Relaxed);
                continue;
            }

            let progress = f32::from_bits(next_state.progress_bits);
            let name_text = Text::json(next_state.text_json.clone());
            if let Some(bar_lock) = bars_map.get(bar_name) {
                let mut bar = bar_lock.lock();
                let _ = bar.set_name(name_text);
                let _ = bar.set_progress(progress);
                let _ = bar.set_color(next_state.color);
                let _ = bar.set_style(next_state.style);
                let _ = bar.show(&[snap.uuid]);
            } else if let Ok(bar) = BossBar::new(name_text, progress, next_state.color, next_state.style)
            {
                let _ = bar.show(&[snap.uuid]);
                bars_map.insert(bar_name.clone(), Mutex::new(bar));
            }
            self.metrics.packets_sent.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Returns `true` if a serialized JSON text component is empty or represents `""`.
fn is_empty_json_component(json: &str) -> bool {
    let trimmed = json.trim();
    trimmed.is_empty()
        || trimmed == r#"{"text":""}"#
        || trimmed == r#""""#
        || trimmed == "null"
}

/// Toggle mode for `/tab scoreboard` and `/tab bossbar`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToggleMode {
    Toggle,
    On,
    Off,
}

struct ResetFlag<'a>(&'a AtomicBool);
impl Drop for ResetFlag<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn compute_bossbar_state(
    def: &BossBarDef,
    env: &ResolveEnv<'_>,
    visible: bool,
    mm: bool,
) -> CachedBossBarState {
    if !visible {
        return CachedBossBarState {
            text_json: String::new(),
            progress_bits: 0.0f32.to_bits(),
            color: BarColor::Purple,
            style: BarStyle::Progress,
            visible: false,
        };
    }
    let text_json = render_json(&env.resolve_text(&def.text), mm);
    let progress_raw = env.resolve_text(&def.progress);
    let pct = progress_raw.trim().parse::<f32>().unwrap_or(100.0);
    let progress = (pct / 100.0).clamp(0.0, 1.0);
    let color = parse_bar_color(&env.resolve_text(&def.color));
    let style = parse_bar_style(&env.resolve_text(&def.style));

    CachedBossBarState {
        text_json,
        progress_bits: progress.to_bits(),
        color,
        style,
        visible: true,
    }
}

/// Parses a TAB bossbar color name into [`BarColor`].
pub fn parse_bar_color(raw: &str) -> BarColor {
    match raw.trim().to_ascii_uppercase().as_str() {
        "PINK" => BarColor::Pink,
        "BLUE" => BarColor::Blue,
        "RED" => BarColor::Red,
        "GREEN" => BarColor::Green,
        "YELLOW" => BarColor::Yellow,
        "WHITE" => BarColor::White,
        _ => BarColor::Purple,
    }
}

/// Parses a TAB bossbar style name into [`BarStyle`].
pub fn parse_bar_style(raw: &str) -> BarStyle {
    match raw.trim().to_ascii_uppercase().as_str() {
        "NOTCHED_6" | "SEGMENTED_6" => BarStyle::Notched6,
        "NOTCHED_10" | "SEGMENTED_10" => BarStyle::Notched10,
        "NOTCHED_12" | "SEGMENTED_12" => BarStyle::Notched12,
        "NOTCHED_20" | "SEGMENTED_20" => BarStyle::Notched20,
        _ => BarStyle::Progress,
    }
}

fn team_state_to_options(ts: &CachedTeamState) -> TeamOptions {
    TeamOptions {
        display: None,
        prefix: Some(Text::json(ts.prefix_json.clone())),
        suffix: Some(Text::json(ts.suffix_json.clone())),
        color: ts.color,
        friendly_fire: true,
        see_friendly_invisibles: ts.see_invisibles,
        nametag_visibility: ts.visibility,
        death_message_visibility: Visibility::Always,
        collision_rule: ts.collision,
    }
}

fn apply_main_team(ts: &CachedTeamState, holder: &str) {
    let team = match Team::add(&ts.team_name) {
        Ok(t) => t,
        Err(_) => Team::of(&ts.team_name),
    };
    let _ = team.set_prefix(&Text::json(ts.prefix_json.clone()));
    let _ = team.set_suffix(&Text::json(ts.suffix_json.clone()));
    let _ = team.set_color(ts.color);
    let _ = team.set_collision_rule(ts.collision);
    let _ = team.set_nametag_visibility(ts.visibility);
    let _ = team.set_see_friendly_invisibles(ts.see_invisibles);
    let _ = team.join(holder);
}

impl TabEngine {
    fn collect_snapshots(&self, players: &[Player], state: &TabState) -> Vec<PlayerSnapshot> {
        let stats = server::stats().ok();
        let tps = stats.as_ref().map_or(20.0, |s| s.tps);
        let tps_1s = soulshale_plugin::raw::server::tick_window(20, 95.0)
            .map_or(tps, |w| w.tps);
        let tps_5s = soulshale_plugin::raw::server::tick_window(100, 95.0)
            .map_or(tps, |w| w.tps);
        let tps_1m = soulshale_plugin::raw::server::tick_window(1200, 95.0)
            .map_or(tps, |w| w.tps);
        let tps_5m = soulshale_plugin::raw::server::tick_window(6000, 95.0)
            .map_or(tps, |w| w.tps);
        let tps_15m = soulshale_plugin::raw::server::tick_window(18000, 95.0)
            .map_or(tps, |w| w.tps);
        let mspt = stats.as_ref().map_or(0.0, |s| s.mspt);
        let max_players = stats.as_ref().map_or(100, |s| s.max_players);
        let (mem_used, mem_max, mem_free) = system_memory_mb();

        let mut world_counts: HashMap<String, usize> = HashMap::new();
        let mut staff_online = 0usize;

        let mut snaps = Vec::with_capacity(players.len());
        for p in players {
            let uuid = p.uuid();
            let uuid_key = uuid.to_u128();
            let uuid_str = uuid_to_dashed(uuid);
            let name = p.name().unwrap_or_else(|_| uuid_str.clone());
            let info = p.info().ok();
            let ping = info.as_ref().map_or(0, |i| i.ping);
            let op_level = info.as_ref().map_or(0, |i| i.op_level);

            let world = info
                .as_ref()
                .map(|i| {
                    let key = (i.world.index, i.world.generation);
                    self.world_name_cache
                        .entry(key)
                        .or_insert_with(|| resolve_world_name(i.world))
                        .clone()
                })
                .unwrap_or_else(|| "world".to_owned());
            *world_counts.entry(world.clone()).or_insert(0) += 1;

            let meta = if let Some(cached) = self
                .player_meta_cache
                .get(&uuid_key)
                .filter(|m| m.world == world)
            {
                cached.clone()
            } else {
                let (group, groups, prefix, suffix) = resolve_player_group_info(p, &world, state);
                let is_staff =
                    p.has_permission("tablistpro.staff").unwrap_or(false) || op_level >= 2;
                let fresh = CachedPlayerMeta {
                    world: world.clone(),
                    group,
                    groups,
                    prefix,
                    suffix,
                    is_staff,
                };
                self.player_meta_cache.insert(uuid_key, fresh.clone());
                fresh
            };
            if meta.is_staff {
                staff_online += 1;
            }

            let mut protocol = 769i32;
            let mut bedrock = false;
            let _ = p.client(|ci| {
                protocol = ci.protocol;
                bedrock = ci.edition == client_edition::BEDROCK;
            });

            snaps.push(PlayerSnapshot {
                uuid,
                uuid_str,
                name,
                world,
                ping,
                group: meta.group,
                groups: meta.groups,
                prefix: meta.prefix,
                suffix: meta.suffix,
                online: players.len(),
                max_players,
                world_online: 0,
                staff_online: 0,
                tps,
                tps_1s,
                tps_5s,
                tps_1m,
                tps_5m,
                tps_15m,
                mspt,
                memory_used_mb: mem_used,
                memory_max_mb: mem_max,
                memory_free_mb: mem_free,
                protocol,
                bedrock,
                health: 20.0,
                max_health: 20.0,
                is_staff: meta.is_staff,
                op_level,
            });
        }

        for snap in &mut snaps {
            snap.world_online = world_counts.get(&snap.world).copied().unwrap_or(1);
            snap.staff_online = staff_online;
        }

        snaps
    }
}

fn resolve_player_group_info(
    player: &Player,
    world: &str,
    state: &TabState,
) -> (String, Vec<String>, String, String) {
    let uuid = player.uuid();
    let groups = Groups::of(uuid, world).unwrap_or_default();
    let mut primary = Groups::primary(uuid).ok().flatten();

    if state.config.assign_groups_by_permissions || primary.is_none() {
        for candidate in &state.config.primary_group_finding_list {
            let lc = candidate.to_ascii_lowercase();
            let has_tab_perm = player
                .has_permission(&format!("tablistpro.group.{lc}"))
                .unwrap_or(false);
            let has_lp_perm = player
                .has_permission(&format!("group.{lc}"))
                .unwrap_or(false);
            let in_list = groups.iter().any(|g| g.eq_ignore_ascii_case(candidate));
            if has_tab_perm || has_lp_perm || in_list {
                primary = Some(candidate.clone());
                break;
            }
        }
    }

    let group = primary
        .or_else(|| groups.first().cloned())
        .unwrap_or_else(|| "default".to_owned());

    let prefix = Groups::prefix(uuid).ok().flatten().unwrap_or_default();
    let suffix = Groups::suffix(uuid).ok().flatten().unwrap_or_default();

    let all_groups = if groups.is_empty() {
        vec![group.clone()]
    } else {
        groups
    };

    (group, all_groups, prefix, suffix)
}

fn resolve_world_name(handle: WorldHandle) -> String {
    let mut resolved = String::new();
    let _ = World(handle).info(|wi| {
        // SAFETY: `wi.folder` and `wi.dimension` are valid ABI strings for the duration of
        // `World::info`'s synchronous callback.
        let folder = unsafe { wi.folder.to_str() }.unwrap_or("world");
        // SAFETY: same as above.
        let dim = unsafe { wi.dimension.to_str() }.unwrap_or("");
        if wi.flags & world_flag::EXTRA != 0 {
            resolved = folder.to_owned();
        } else if dim == "minecraft:the_nether" {
            resolved = format!("{folder}_nether");
        } else if dim == "minecraft:the_end" {
            resolved = format!("{folder}_the_end");
        } else {
            resolved = folder.to_owned();
        }
    });
    if resolved.is_empty() {
        "world".to_owned()
    } else {
        resolved
    }
}

/// Formats a Soulshale [`Uuid`] into standard lowercase dashed UUID format (`8-4-4-4-12`).
pub fn uuid_to_dashed(u: Uuid) -> String {
    uuid::Uuid::from_u128(u.to_u128()).hyphenated().to_string()
}

fn save_text_atomic(dir: &Path, filename: &str, content: &str) -> Result<()> {
    fs::create_dir_all(dir).map_err(|e| Error::msg(format!("failed to create dir: {e}")))?;
    let target = dir.join(filename);
    let tmp = dir.join(format!("{filename}.tmp"));
    fs::write(&tmp, content).map_err(|e| Error::msg(format!("failed to write {filename}: {e}")))?;
    fs::rename(&tmp, &target)
        .map_err(|e| Error::msg(format!("failed to save {filename}: {e}")))?;
    Ok(())
}

/// Registers the `tab` placeholder namespace in `soulshale.services` so other plugins can
/// consume `%tab_tabprefix%`, `%tab_scoreboard_visible%`, etc.
pub fn register_tab_placeholders(engine: Arc<TabEngine>) -> Result<()> {
    services::register_placeholders("tab", services::ServicePriority::Normal, move |player, params| {
        engine.resolve_tab_expansion(player, params)
    })
}
