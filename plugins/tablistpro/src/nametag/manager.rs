//! Native Soulshale multi-line `minecraft:text_display` nametag manager.
//!
//! Zero `packetevents` dependency — uses Soulshale's native:
//! - `packets::{add_entity, entity_data, remove_entities}` + `OutPacket("minecraft:set_passengers")`
//! - `Player::positions()` + `PlayerTrackEntity` / `PlayerUntrackEntity` for viewer tracking
//! - `WorldMut::raytrace` for `throughWallMode` (`OBSCURED` / `HIDE`) line-of-sight checks
//! - `services::{resolve_placeholders, Groups}` + `corelib-api` color rendering
//!
//! Vanilla nameplate hiding (`Visibility::Never`) is delegated to `crate::engine::TabEngine`
//! so only one scoreboard team owns each player.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};

use abi_support::i18n::I18n;
use dashmap::DashMap;
use parking_lot::RwLock;
use soulshale_abi::players::{PlayerPosition, position_flag};
use soulshale_abi::worlds::{ray_hit, raytrace_flag};
use soulshale_abi::{Uuid, Vec3, WorldHandle, game_mode};
use soulshale_plugin::nbt::Compound;
use soulshale_plugin::packets::{self, OutPacket};
use soulshale_plugin::prelude::*;
use soulshale_plugin::services::{self, Groups};

use super::config::{Billboard, NameTagProfile, NameTagSettings, ThroughWallMode};
use super::render::{PlayerPlaceholderContext, RenderedGroup, render_display_group};
use super::visibility::{
    ViewerVisibility, ViewerVisibilityInput, compute_effective_opacity, compute_refresh_interval,
    compute_text_display_flags, distance_3d, evaluate_viewer_visibility, is_viewer_looking_at,
    select_nametag_profile,
};

/// `(speaker_net_id, Vec<(viewer_uuid, passengers_including_nametags)>)`.
pub type BubblePassengers = (i32, Vec<(Uuid, Vec<i32>)>);

/// Synthetic clientbound entity ID range base (well above normal server entity IDs).
const SYNTHETIC_ENTITY_ID_BASE: i32 = 1_900_000_000;
const SYNTHETIC_ENTITY_ID_WRAP: i32 = 2_050_000_000;

/// Permission nodes matching `UnlimitedNameTags 2.0.1`.
pub const PERM_SHOW_NAMETAGS: &str = "tablistpro.nametags.shownametags";
pub const PERM_SHOW_OWN_NAMETAG: &str = "tablistpro.nametags.showownnametag";

/// Snapshot of metadata sent to a viewer for a single `minecraft:text_display` entity.
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayPacketState {
    pub text: Text,
    pub translation: [f32; 3],
    pub scale: [f32; 3],
    pub billboard: Billboard,
    pub view_range: f32,
    pub background_argb: i32,
    pub opacity: u8,
    pub flags: u8,
    pub line_width: i32,
}

/// Active clientbound `minecraft:text_display` entity spawned for one `(owner, viewer)` pair.
#[derive(Clone, Debug)]
struct SpawnedDisplay {
    entity_id: i32,
    last_state: DisplayPacketState,
}

/// Per-owner runtime state tracked by [`NameTagManager`].
#[derive(Clone, Debug)]
pub struct OwnerState {
    pub uuid: Uuid,
    pub name: String,
    pub network_id: i32,
    pub world: WorldHandle,
    pub world_name: String,
    pub dimension: String,
    pub sneaking: bool,
    pub invisible: bool,
    pub spectator: bool,
    pub dead: bool,
    pub health: f64,
    pub max_health: f64,
    pub ping: i32,
    pub game_mode_name: String,
    pub hidden_by_api: bool,
    pub hidden_by_cmd: bool,
    pub show_own_override: Option<bool>,
    pub selected_profile_id: String,
    pub last_preview: Vec<String>,
    pub real_passenger_ids: Vec<i32>,
    pub last_refresh_tick: u64,
    pub last_anim_tick: u64,
    pub last_los_tick: u64,
    pub last_live_sync_tick: u64,
    pub has_anim: bool,
    pub dirty: bool,
    /// Viewers whose client currently tracks this owner (populated from `PlayerTrackEntity`).
    tracked_viewers: HashSet<u128>,
    /// Line-of-sight blocked cache per viewer (`viewer_u128 -> blocked`).
    los_blocked: HashMap<u128, bool>,
    /// Active spawned text displays per viewer (`viewer_u128 -> Vec<SpawnedDisplay>`).
    viewer_displays: HashMap<u128, Vec<SpawnedDisplay>>,
    /// Active floating Chat Bubble entity ID mounted alongside nametags (preserved across remounts).
    active_bubble_id: Option<i32>,
}

impl OwnerState {
    fn new(uuid: Uuid, name: String) -> Self {
        Self {
            uuid,
            name,
            network_id: 0,
            world: WorldHandle::NONE,
            world_name: String::new(),
            dimension: String::new(),
            sneaking: false,
            invisible: false,
            spectator: false,
            dead: false,
            health: 20.0,
            max_health: 20.0,
            ping: 0,
            game_mode_name: "SURVIVAL".to_owned(),
            hidden_by_api: false,
            hidden_by_cmd: false,
            show_own_override: None,
            selected_profile_id: String::new(),
            last_preview: Vec::new(),
            real_passenger_ids: Vec::new(),
            last_refresh_tick: 0,
            last_anim_tick: 0,
            last_los_tick: 0,
            last_live_sync_tick: 0,
            has_anim: false,
            dirty: true,
            tracked_viewers: HashSet::new(),
            los_blocked: HashMap::new(),
            viewer_displays: HashMap::new(),
            active_bubble_id: None,
        }
    }

    /// Returns `true` if hidden either via `nametagdisplay.v1` API or `/unt hide`.
    #[must_use]
    pub const fn is_hidden(&self) -> bool {
        self.hidden_by_api || self.hidden_by_cmd
    }

    /// Total number of clientbound display entities spawned across all viewers for this owner.
    #[must_use]
    pub fn spawned_display_count(&self) -> usize {
        self.viewer_displays.values().map(Vec::len).sum()
    }
}

/// Summary stats for `/unt info` and `/unt debug`.
#[derive(Clone, Debug, Default)]
pub struct ManagerStats {
    pub tracked_owners: usize,
    pub hidden_owners: usize,
    pub active_viewer_links: usize,
    pub spawned_displays: usize,
    pub tick: u64,
}

const EN_YML: &str = include_str!("../../lang/en.yml");
const VI_YML: &str = include_str!("../../lang/vi.yml");

/// Thread-safe native nametag display manager.
#[derive(Debug)]
pub struct NameTagManager {
    data_dir: PathBuf,
    pub i18n: Arc<I18n>,
    settings: RwLock<Arc<NameTagSettings>>,
    owners: DashMap<u128, OwnerState>,
    world_name_cache: DashMap<(u32, u32), (String, String)>,
    next_entity_id: AtomicI32,
    tick: AtomicU64,
}

impl NameTagManager {
    /// Creates a new manager loading `settings.yml` from `../UnlimitedNameTags/settings.yml`
    /// or `data_dir/settings.yml`.
    #[must_use]
    pub fn new(data_dir: PathBuf) -> Self {
        let initial = Arc::new(NameTagSettings::load_from_disk(&data_dir));
        let i18n = Arc::new(I18n::load(
            &data_dir,
            "vi",
            &[("en", EN_YML), ("vi", VI_YML)],
        ));
        Self {
            data_dir,
            i18n,
            settings: RwLock::new(initial),
            owners: DashMap::new(),
            world_name_cache: DashMap::new(),
            next_entity_id: AtomicI32::new(SYNTHETIC_ENTITY_ID_BASE),
            tick: AtomicU64::new(0),
        }
    }

    /// Creates a manager with an explicit in-memory [`NameTagSettings`] (for tests).
    #[must_use]
    pub fn with_settings(data_dir: PathBuf, settings: NameTagSettings) -> Self {
        let i18n = Arc::new(I18n::load(
            &data_dir,
            "vi",
            &[("en", EN_YML), ("vi", VI_YML)],
        ));
        Self {
            data_dir,
            i18n,
            settings: RwLock::new(Arc::new(settings)),
            owners: DashMap::new(),
            world_name_cache: DashMap::new(),
            next_entity_id: AtomicI32::new(SYNTHETIC_ENTITY_ID_BASE),
            tick: AtomicU64::new(0),
        }
    }

    /// Returns a cheap `Arc` snapshot of the current settings.
    #[must_use]
    pub fn settings(&self) -> Arc<NameTagSettings> {
        Arc::clone(&*self.settings.read())
    }

    /// Returns the current internal tick counter.
    #[must_use]
    pub fn current_tick(&self) -> u64 {
        self.tick.load(Ordering::Relaxed)
    }

    /// Records or clears the active floating Chat Bubble entity ID for `owner` so nametag
    /// remounts ALWAYS preserve it (zero passenger clobbering!).
    pub fn set_active_bubble_id(&self, owner: Uuid, bubble_id: Option<i32>) {
        if let Some(mut entry) = self.owners.get_mut(&owner.to_u128()) {
            entry.active_bubble_id = bubble_id;
        }
    }

    /// Clears `active_bubble_id` for every owner (used when `/ntd bubbles off` shuts down bubbles).
    pub fn clear_all_active_bubble_ids(&self) {
        for mut entry in self.owners.iter_mut() {
            entry.active_bubble_id = None;
        }
    }

    /// Returns `(speaker_net_id, Vec<(viewer_uuid, passengers_including_nametags)>)` filtered
    /// by `max_distance` so Chat Bubbles never spam distant clients or overwrite nametags!
    #[must_use]
    pub fn bubble_context_for(
        &self,
        speaker: Uuid,
        max_distance: f64,
    ) -> Option<BubblePassengers> {
        let entry = self.owners.get(&speaker.to_u128())?;
        let positions = Player::positions().ok();
        let speaker_pos = positions
            .as_ref()
            .and_then(|list| list.iter().find(|p| p.player == speaker))
            .map(|p| p.pos);
        let max_d = max_distance.max(0.0);

        let mut per_viewer = Vec::with_capacity(entry.tracked_viewers.len());
        for &v_u128 in &entry.tracked_viewers {
            let v_uuid = Uuid::from_u128(v_u128);
            if let (Some(sp), Some(list)) = (speaker_pos, positions.as_ref())
                && let Some(vp) = list.iter().find(|p| p.player == v_uuid)
                && distance_3d(sp, vp.pos) > max_d
            {
                continue;
            }
            let mut pass = entry.real_passenger_ids.clone();
            if let Some(displays) = entry.viewer_displays.get(&v_u128) {
                pass.extend(displays.iter().map(|d| d.entity_id));
            }
            per_viewer.push((v_uuid, pass));
        }
        Some((entry.network_id, per_viewer))
    }

    /// Returns per-owner `(net_id, viewer_id -> full_passengers_without_bubble)` for clean expiry.
    #[must_use]
    pub fn passenger_snapshot(&self) -> HashMap<u128, (i32, HashMap<u128, Vec<i32>>)> {
        self.owners
            .iter()
            .map(|e| {
                let mut by_viewer = HashMap::with_capacity(e.viewer_displays.len());
                for (&v_u128, displays) in &e.viewer_displays {
                    let mut pass = e.real_passenger_ids.clone();
                    pass.extend(displays.iter().map(|d| d.entity_id));
                    by_viewer.insert(v_u128, pass);
                }
                (*e.key(), (e.network_id, by_viewer))
            })
            .collect()
    }

    /// Returns `true` when `TabEngine` should hide vanilla scoreboard-team nametags because
    /// `text_display` nametags are active.
    #[must_use]
    pub fn should_hide_vanilla_nametag(&self) -> bool {
        let cfg = self.settings();
        cfg.behavior.disable_default_nametag && !cfg.name_tags.is_empty()
    }

    /// Reloads `nametags.yml` / `settings.yml` and locale files atomically and marks all tracked
    /// owners dirty.
    pub fn reload(&self) -> Arc<NameTagSettings> {
        self.i18n.reload();
        let fresh = Arc::new(NameTagSettings::load_from_disk(&self.data_dir));
        *self.settings.write() = Arc::clone(&fresh);
        for mut entry in self.owners.iter_mut() {
            entry.dirty = true;
        }
        fresh
    }

    /// Allocates a fresh non-colliding clientbound entity ID for a `minecraft:text_display`.
    /// Uses CAS (`try_update`) so concurrent calls near the wrap boundary cannot collide.
    pub fn alloc_entity_id(&self) -> i32 {
        self.next_entity_id
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
                Some(if cur >= SYNTHETIC_ENTITY_ID_WRAP - 1 {
                    SYNTHETIC_ENTITY_ID_BASE
                } else {
                    cur + 1
                })
            })
            .unwrap_or(SYNTHETIC_ENTITY_ID_BASE)
    }

    /// Runs one nametag scheduler tick (driven by `tablistpro`'s unified scheduler).
    pub fn tick(self: &Arc<Self>) {
        self.on_global_tick();
    }

    /// Bootstraps any already-online players on plugin `enable`.
    pub fn bootstrap_online_players(self: &Arc<Self>) {
        let Ok(players) = Player::online() else {
            return;
        };
        for p in players {
            let uuid = p.uuid();
            let name = p.name().unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            self.ensure_owner_registered(uuid, &name, WorldHandle::NONE);
            let mgr = Arc::clone(self);
            let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |ctx| {
                mgr.sync_owner_entity_snapshot(ctx, uuid);
                Ok(())
            });
        }
    }

    /// Despawns all clientbound nametag displays and clears tracked owners.
    pub fn shutdown(&self) {
        for mut entry in self.owners.iter_mut() {
            let owner = entry.value_mut();
            let viewer_ids: Vec<u128> = owner.viewer_displays.keys().copied().collect();
            for v_id in viewer_ids {
                despawn_displays_for_viewer(owner, Uuid::from_u128(v_id));
            }
        }
        self.owners.clear();
    }

    /// Registers or refreshes an owner entry on join.
    pub fn on_player_join(&self, ctx: &Ctx<'_>, player: Uuid, name: &str, world: WorldHandle) {
        self.ensure_owner_registered(player, name, world);
        self.sync_owner_entity_snapshot(ctx, player);
    }

    /// Cleans up all displays owned by or shown to a leaving player.
    pub fn on_player_leave(&self, player: Uuid) {
        let key = player.to_u128();
        if let Some((_, mut owner)) = self.owners.remove(&key) {
            let viewers: Vec<u128> = owner.viewer_displays.keys().copied().collect();
            for v in viewers {
                despawn_displays_for_viewer(&mut owner, Uuid::from_u128(v));
            }
        }
        // Remove leaving player from every other owner's viewer maps
        for mut entry in self.owners.iter_mut() {
            let owner = entry.value_mut();
            owner.tracked_viewers.remove(&key);
            owner.los_blocked.remove(&key);
            owner.viewer_displays.remove(&key);
        }
    }

    /// Updates sneak flag immediately for crisp sneak-opacity transitions.
    pub fn on_toggle_sneak(&self, player: Uuid, sneaking: bool) {
        if let Some(mut entry) = self.owners.get_mut(&player.to_u128()) {
            entry.sneaking = sneaking;
            entry.dirty = true;
        }
    }

    /// Marks owner dead and clears displays on death.
    pub fn on_player_death(&self, player: Uuid) {
        if let Some(mut entry) = self.owners.get_mut(&player.to_u128()) {
            entry.dead = true;
            entry.dirty = true;
            let viewers: Vec<u128> = entry.viewer_displays.keys().copied().collect();
            for v in viewers {
                despawn_displays_for_viewer(&mut entry, Uuid::from_u128(v));
            }
        }
    }

    /// Re-syncs owner entity state after respawn or world change.
    pub fn on_player_world_or_respawn(
        &self,
        ctx: &Ctx<'_>,
        player: Uuid,
        new_world: WorldHandle,
    ) {
        if let Some(mut entry) = self.owners.get_mut(&player.to_u128()) {
            let viewers: Vec<u128> = entry.viewer_displays.keys().copied().collect();
            for v in viewers {
                despawn_displays_for_viewer(&mut entry, Uuid::from_u128(v));
            }
            entry.tracked_viewers.clear();
            entry.los_blocked.clear();
            entry.active_bubble_id = None;
            entry.world = new_world;
            entry.dead = false;
            entry.dirty = true;
        }
        self.sync_owner_entity_snapshot(ctx, player);
    }

    /// Marks owner dirty on game mode switch (e.g. entering/leaving spectator mode).
    pub fn on_gamemode_change(&self, player: Uuid) {
        if let Some(mut entry) = self.owners.get_mut(&player.to_u128()) {
            entry.dirty = true;
        }
    }

    /// Records when `viewer` starts tracking another player entity (`entity`).
    pub fn on_track_entity(&self, viewer: Uuid, entity: Uuid, network_id: i32) {
        if let Some(mut owner) = self.owners.get_mut(&entity.to_u128()) {
            let net_changed = owner.network_id != network_id;
            owner.network_id = network_id;
            if owner.tracked_viewers.insert(viewer.to_u128()) || net_changed {
                owner.dirty = true;
            }
        }
    }

    /// Despawns displays when `viewer` stops tracking `entity`.
    pub fn on_untrack_entity(&self, viewer: Uuid, entity: Uuid) {
        if let Some(mut owner) = self.owners.get_mut(&entity.to_u128()) {
            let v_key = viewer.to_u128();
            owner.tracked_viewers.remove(&v_key);
            owner.los_blocked.remove(&v_key);
            despawn_displays_for_viewer(&mut owner, viewer);
        }
    }

    /// Sets API-controlled hidden state (invoked by `nametagdisplay.v1::set_hidden`, e.g. from
    /// `stealthfilter` when vanishing a player).
    pub fn set_hidden_api(&self, player: Uuid, hidden: bool) {
        let key = player.to_u128();
        let mut entry = self
            .owners
            .entry(key)
            .or_insert_with(|| OwnerState::new(player, String::new()));
        entry.hidden_by_api = hidden;
        entry.dirty = true;
        if hidden {
            let viewers: Vec<u128> = entry.viewer_displays.keys().copied().collect();
            for v in viewers {
                despawn_displays_for_viewer(&mut entry, Uuid::from_u128(v));
            }
        }
    }

    /// Sets command-controlled hidden state (`/unt hide` / `/unt show`).
    pub fn set_hidden_cmd(&self, player: Uuid, hidden: bool) {
        let key = player.to_u128();
        let mut entry = self
            .owners
            .entry(key)
            .or_insert_with(|| OwnerState::new(player, String::new()));
        entry.hidden_by_cmd = hidden;
        entry.dirty = true;
        if hidden {
            let viewers: Vec<u128> = entry.viewer_displays.keys().copied().collect();
            for v in viewers {
                despawn_displays_for_viewer(&mut entry, Uuid::from_u128(v));
            }
        }
    }

    /// Returns whether `player` is currently hidden (by API or command).
    #[must_use]
    pub fn is_hidden(&self, player: Uuid) -> bool {
        self.owners
            .get(&player.to_u128())
            .is_some_and(|o| o.is_hidden())
    }

    /// Sets or toggles a player's per-player own-nametag override.
    pub fn set_show_own(&self, player: Uuid, show_own: bool) {
        let key = player.to_u128();
        let mut entry = self
            .owners
            .entry(key)
            .or_insert_with(|| OwnerState::new(player, String::new()));
        entry.show_own_override = Some(show_own);
        entry.dirty = true;
    }

    /// Toggles `show_own_override` for `player` and returns the new effective preference.
    pub fn toggle_show_own(&self, player: Uuid) -> bool {
        let cfg = self.settings();
        let key = player.to_u128();
        let mut entry = self
            .owners
            .entry(key)
            .or_insert_with(|| OwnerState::new(player, String::new()));
        let current = entry
            .show_own_override
            .unwrap_or(cfg.visibility.show_own_nametag);
        let next = !current;
        entry.show_own_override = Some(next);
        entry.dirty = true;
        next
    }

    /// Marks one player dirty for immediate refresh on the next tick.
    pub fn mark_refresh_player(&self, player: Uuid) {
        if let Some(mut entry) = self.owners.get_mut(&player.to_u128()) {
            entry.dirty = true;
        }
    }

    /// Marks all tracked players dirty for immediate refresh.
    pub fn mark_refresh_all(&self) {
        for mut entry in self.owners.iter_mut() {
            entry.dirty = true;
        }
    }

    /// Returns a cloned snapshot of an owner's state for `/unt debug` or placeholders.
    #[must_use]
    pub fn owner_snapshot(&self, player: Uuid) -> Option<OwnerState> {
        self.owners.get(&player.to_u128()).map(|r| r.clone())
    }

    /// Aggregates live statistics for `/unt info` and `/unt debug`.
    #[must_use]
    pub fn stats(&self) -> ManagerStats {
        let mut stats = ManagerStats {
            tick: self.tick.load(Ordering::Relaxed),
            ..ManagerStats::default()
        };
        for entry in self.owners.iter() {
            stats.tracked_owners += 1;
            if entry.is_hidden() {
                stats.hidden_owners += 1;
            }
            stats.active_viewer_links += entry.viewer_displays.len();
            stats.spawned_displays += entry.spawned_display_count();
        }
        stats
    }

    fn cached_world_names(&self, world: WorldHandle) -> (String, String) {
        let key = (world.index, world.generation);
        if let Some(cached) = self.world_name_cache.get(&key) {
            return cached.clone();
        }
        let pair = read_world_names(world);
        self.world_name_cache.insert(key, pair.clone());
        pair
    }

    fn ensure_owner_registered(&self, uuid: Uuid, name: &str, world: WorldHandle) {
        let mut entry = self
            .owners
            .entry(uuid.to_u128())
            .or_insert_with(|| OwnerState::new(uuid, name.to_owned()));
        if !name.is_empty() {
            entry.name = name.to_owned();
        }
        if world.index != WorldHandle::NONE.index {
            entry.world = world;
            let (w_name, dim) = self.cached_world_names(world);
            entry.world_name = w_name;
            entry.dimension = dim;
        }
        entry.dirty = true;
    }

    /// Reads world-owned entity fields (`network_id`, `health`, `max_health`, `invisible`,
    /// `sneaking`, real passenger network IDs) while running on `Owner::of_entity(uuid)`.
    pub fn sync_owner_entity_snapshot(&self, ctx: &Ctx<'_>, uuid: Uuid) {
        let p_mut = ctx.player(uuid);
        let net_id = p_mut.network_id().ok().and_then(|v| i32::try_from(v).ok());
        let health = p_mut.health().unwrap_or(20.0);
        let max_health = p_mut.max_health().unwrap_or(20.0);
        let invisible = p_mut.invisible().unwrap_or(false);
        let sneaking = p_mut.sneaking().unwrap_or(false);

        let real_passengers: Vec<i32> = p_mut
            .passengers()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|p_uuid| {
                ctx.entity(p_uuid)
                    .network_id()
                    .ok()
                    .and_then(|id| i32::try_from(id).ok())
            })
            .collect();

        if let Some(mut owner) = self.owners.get_mut(&uuid.to_u128()) {
            if let Some(id) = net_id {
                owner.network_id = id;
            }
            owner.health = health;
            owner.max_health = max_health;
            owner.invisible = invisible;
            owner.sneaking = sneaking;
            owner.real_passenger_ids = real_passengers;
            if let Ok(info) = Player::new(uuid).info() {
                owner.world = info.world;
                owner.ping = info.ping;
                owner.spectator = info.game_mode == game_mode::SPECTATOR;
                owner.game_mode_name = game_mode_label(info.game_mode).to_owned();
                let (w_name, dim) = self.cached_world_names(info.world);
                owner.world_name = w_name;
                owner.dimension = dim;
            }
            owner.dirty = true;
        }
    }

    /// Runs once per server tick on `Owner::Global`.
    fn on_global_tick(self: &Arc<Self>) {
        let now = self.tick.fetch_add(1, Ordering::Relaxed) + 1;
        let settings = self.settings();

        let positions = match Player::positions() {
            Ok(pos) => pos,
            Err(_) => return,
        };
        if positions.is_empty() {
            return;
        }

        let hidden_by_default: HashSet<u128> = PlayerView::hidden_by_default()
            .unwrap_or_default()
            .into_iter()
            .map(Uuid::to_u128)
            .collect();

        let pos_map: HashMap<u128, PlayerPosition> = positions
            .iter()
            .copied()
            .map(|p| (p.player.to_u128(), p))
            .collect();

        let base_interval = settings.behavior.task_interval.max(1);
        let anim_interval = settings.behavior.effective_animation_interval();
        let max_view_blocks = f64::from((settings.behavior.effective_view_range() * 64.0).max(8.0));
        let needs_los = settings.visibility.through_wall_mode != ThroughWallMode::SeeThrough;
        let los_interval = settings
            .visibility
            .through_wall_settings
            .check_interval
            .max(1);

        let owner_keys: Vec<u128> = self.owners.iter().map(|e| *e.key()).collect();
        // Group viewers by world once per tick (O(N) instead of O(N²) world scans + Vec allocs).
        let mut viewers_by_world: HashMap<(u32, u32), Vec<PlayerPosition>> = HashMap::new();
        for vp in &positions {
            viewers_by_world
                .entry((vp.world.index, vp.world.generation))
                .or_default()
                .push(*vp);
        }
        // Lazily populated once per tick (O(N) instead of O(N²) permission checks).
        let mut viewer_perms: HashMap<u128, (bool, bool, bool)> = HashMap::new();
        for owner_key in owner_keys {
            let Some(owner_pos) = pos_map.get(&owner_key).copied() else {
                continue;
            };
            let world_key = (owner_pos.world.index, owner_pos.world.generation);
            let same_world_viewers = viewers_by_world
                .get(&world_key)
                .map_or(&[][..], Vec::as_slice);

            // Determine nearest viewer distance in same world
            let mut nearest_dist: Option<f64> = None;
            for vp in same_world_viewers {
                if vp.player.to_u128() != owner_key {
                    let d = distance_3d(owner_pos.pos, vp.pos);
                    nearest_dist = Some(nearest_dist.map_or(d, |cur| cur.min(d)));
                }
            }

            let effective_interval = compute_refresh_interval(
                nearest_dist,
                base_interval,
                &settings.performance.distance_refresh_culling,
            );

            let (should_refresh, should_los_check, should_live_sync, owner_uuid, world_handle) = {
                let Some(mut owner) = self.owners.get_mut(&owner_key) else {
                    continue;
                };
                owner.dead = (owner_pos.flags & position_flag::ALIVE) == 0;
                owner.spectator = (owner_pos.flags & position_flag::SPECTATOR) != 0;
                if owner.world.index != owner_pos.world.index
                    || owner.world.generation != owner_pos.world.generation
                {
                    owner.world = owner_pos.world;
                    let (w_name, dim) = self.cached_world_names(owner_pos.world);
                    owner.world_name = w_name;
                    owner.dimension = dim;
                    owner.dirty = true;
                }

                // Skip rendering when nobody tracks this owner, own nametag is off, and no displays exist.
                let show_own = owner
                    .show_own_override
                    .unwrap_or(settings.visibility.show_own_nametag);
                let has_potential_viewer =
                    !owner.tracked_viewers.is_empty() || show_own || !owner.viewer_displays.is_empty();
                let due_refresh = has_potential_viewer
                    && (owner.dirty
                        || now.saturating_sub(owner.last_refresh_tick) >= effective_interval);
                let due_anim = has_potential_viewer
                    && owner.has_anim
                    && now.saturating_sub(owner.last_anim_tick) >= anim_interval;
                let due_los = needs_los
                    && !owner.tracked_viewers.is_empty()
                    && now.saturating_sub(owner.last_los_tick) >= los_interval;
                let due_live_sync = (due_refresh || due_anim)
                    && (owner.last_live_sync_tick == 0
                        || now.saturating_sub(owner.last_live_sync_tick) >= 20);
                if due_live_sync {
                    owner.last_live_sync_tick = now;
                }
                (
                    due_refresh || due_anim,
                    due_los,
                    due_live_sync,
                    owner.uuid,
                    owner.world,
                )
            };

            if should_los_check {
                self.schedule_los_raytraces(
                    owner_uuid,
                    world_handle,
                    owner_pos,
                    same_world_viewers,
                    settings.visibility.through_wall_settings.max_distance,
                    now,
                );
            }

            if !should_refresh {
                continue;
            }

            // Throttle entity-owner live snapshot sync to once per second (events update sneak/death/world immediately).
            if should_live_sync {
                let mgr_sync = Arc::clone(self);
                let _ = scheduler::run_on(Owner::of_entity(owner_uuid), 0, move |ctx| {
                    mgr_sync.refresh_owner_live_fields(ctx, owner_uuid);
                    Ok(())
                });
            }

            self.render_and_dispatch_owner(
                owner_key,
                owner_pos,
                same_world_viewers,
                &hidden_by_default,
                &mut viewer_perms,
                max_view_blocks,
                &settings,
                now,
            );
        }
    }

    fn refresh_owner_live_fields(&self, ctx: &Ctx<'_>, uuid: Uuid) {
        let p_mut = ctx.player(uuid);
        let net_id = p_mut.network_id().ok().and_then(|v| i32::try_from(v).ok());
        let health = p_mut.health().unwrap_or(20.0);
        let max_health = p_mut.max_health().unwrap_or(20.0);
        let invisible = p_mut.invisible().unwrap_or(false);
        let sneaking = p_mut.sneaking().unwrap_or(false);
        let real_passengers: Vec<i32> = p_mut
            .passengers()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|p_uuid| {
                ctx.entity(p_uuid)
                    .network_id()
                    .ok()
                    .and_then(|id| i32::try_from(id).ok())
            })
            .collect();

        if let Some(mut owner) = self.owners.get_mut(&uuid.to_u128()) {
            if let Some(id) = net_id {
                owner.network_id = id;
            }
            if (owner.health - health).abs() > 1e-4
                || (owner.max_health - max_health).abs() > 1e-4
                || owner.invisible != invisible
                || owner.sneaking != sneaking
                || owner.real_passenger_ids != real_passengers
            {
                owner.health = health;
                owner.max_health = max_health;
                owner.invisible = invisible;
                owner.sneaking = sneaking;
                owner.real_passenger_ids = real_passengers;
                owner.dirty = true;
            }
        }
    }

    fn schedule_los_raytraces(
        self: &Arc<Self>,
        owner_uuid: Uuid,
        world: WorldHandle,
        owner_pos: PlayerPosition,
        viewers: &[PlayerPosition],
        max_dist: f64,
        now: u64,
    ) {
        if let Some(mut owner) = self.owners.get_mut(&owner_uuid.to_u128()) {
            owner.last_los_tick = now;
        }
        let pairs: Vec<(Uuid, Vec3)> = viewers
            .iter()
            .filter(|vp| {
                vp.player.to_u128() != owner_uuid.to_u128()
                    && distance_3d(owner_pos.eye, vp.eye) <= max_dist
            })
            .map(|vp| (vp.player, vp.eye))
            .collect();
        if pairs.is_empty() {
            return;
        }

        let target_eye = owner_pos.eye;
        let mgr = Arc::clone(self);
        let _ = scheduler::run_on(Owner::World(world), 0, move |ctx| {
            let w_mut = ctx.world(world);
            let mut results: Vec<(u128, bool)> = Vec::with_capacity(pairs.len());
            for (v_uuid, v_eye) in pairs {
                let blocked = w_mut
                    .raytrace(v_eye, target_eye, raytrace_flag::BLOCKS, v_uuid)
                    .is_ok_and(|hit| hit.kind == ray_hit::BLOCK);
                results.push((v_uuid.to_u128(), blocked));
            }
            if let Some(mut owner) = mgr.owners.get_mut(&owner_uuid.to_u128()) {
                for (vk, blocked) in results {
                    let prev = owner.los_blocked.insert(vk, blocked);
                    if prev != Some(blocked) {
                        owner.dirty = true;
                    }
                }
            }
            Ok(())
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn render_and_dispatch_owner(
        &self,
        owner_key: u128,
        owner_pos: PlayerPosition,
        same_world_viewers: &[PlayerPosition],
        hidden_by_default: &HashSet<u128>,
        viewer_perms: &mut HashMap<u128, (bool, bool, bool)>,
        max_view_blocks: f64,
        settings: &NameTagSettings,
        now: u64,
    ) {
        let Some(mut owner) = self.owners.get_mut(&owner_key) else {
            return;
        };
        owner.last_refresh_tick = now;
        owner.last_anim_tick = now;
        owner.dirty = false;

        if owner.network_id == 0 {
            return;
        }

        let owner_player = Player::new(owner.uuid);
        let Some(profile) = select_nametag_profile(settings, |perm| {
            owner_player.has_permission(perm).unwrap_or(false)
        }) else {
            return;
        };
        owner.selected_profile_id = profile.id.clone();
        owner.has_anim = has_active_animation(settings, &owner.selected_profile_id);

        let ph_ctx = build_placeholder_context(&owner);
        let rendered_groups = render_profile_groups(profile, settings, &ph_ctx, owner.uuid, now);
        owner.last_preview = rendered_groups
            .iter()
            .map(|(_, rg)| rg.plain_preview.clone())
            .collect();

        let owner_disabled_world = settings
            .behavior
            .is_world_disabled(&owner.world_name, &owner.dimension);
        let owner_hidden_default = hidden_by_default.contains(&owner_key);
        let owner_disguised = settings.visibility.hide_when_disguised
            && super::nameplates::is_player_disguised(owner.uuid);

        // Compute desired packet states at most twice per owner (normal / obscured), not per viewer.
        let mut desired_normal: Option<Vec<DisplayPacketState>> = None;
        let mut desired_obscured: Option<Vec<DisplayPacketState>> = None;

        let mut active_viewer_keys: HashSet<u128> = HashSet::with_capacity(same_world_viewers.len());
        for vp in same_world_viewers {
            let v_key = vp.player.to_u128();
            let is_self = v_key == owner_key;

            // Only show to viewers that either track this owner (or are within view distance)
            let dist = distance_3d(owner_pos.pos, vp.pos);
            let within_dist = is_self
                || (dist <= max_view_blocks && owner.tracked_viewers.contains(&v_key));

            let (viewer_has_show, viewer_has_own, viewer_has_seethrough) =
                *viewer_perms.entry(v_key).or_insert_with(|| {
                    let viewer_player = Player::new(vp.player);
                    let st_perm = &settings.visibility.disguise_seethrough_permission;
                    (
                        viewer_player
                            .has_permission(PERM_SHOW_NAMETAGS)
                            .unwrap_or(true),
                        viewer_player
                            .has_permission(PERM_SHOW_OWN_NAMETAG)
                            .unwrap_or(false),
                        !st_perm.is_empty()
                            && viewer_player.has_permission(st_perm).unwrap_or(false),
                    )
                });

            let looking_at = if !is_self && settings.visibility.show_while_looking {
                is_viewer_looking_at(vp.eye, vp.yaw, vp.pitch, owner_pos.pos, max_view_blocks)
            } else {
                true
            };

            let los_blocked = owner.los_blocked.get(&v_key).copied().unwrap_or(false);

            let vis = evaluate_viewer_visibility(
                &settings.visibility,
                ViewerVisibilityInput {
                    is_self,
                    owner_hidden_by_api: owner.hidden_by_api,
                    owner_hidden_by_cmd: owner.hidden_by_cmd,
                    owner_hidden_by_default: owner_hidden_default,
                    owner_in_disabled_world: owner_disabled_world,
                    owner_spectator: owner.spectator,
                    owner_dead: owner.dead,
                    owner_invisible: owner.invisible,
                    viewer_has_show_perm: viewer_has_show,
                    viewer_has_own_perm: is_self && viewer_has_own,
                    owner_show_own_override: owner.show_own_override,
                    within_view_distance: within_dist,
                    looking_at_owner: looking_at,
                    line_of_sight_blocked: los_blocked,
                    owner_disguised,
                    viewer_has_disguise_seethrough: viewer_has_seethrough,
                },
            );

            if vis == ViewerVisibility::Hidden || rendered_groups.is_empty() {
                despawn_displays_for_viewer(&mut owner, vp.player);
                continue;
            }

            active_viewer_keys.insert(v_key);
            let desired = if vis == ViewerVisibility::Obscured {
                desired_obscured.get_or_insert_with(|| {
                    build_desired_packet_states(
                        profile,
                        &rendered_groups,
                        settings,
                        owner.sneaking,
                        true,
                    )
                })
            } else {
                desired_normal.get_or_insert_with(|| {
                    build_desired_packet_states(
                        profile,
                        &rendered_groups,
                        settings,
                        owner.sneaking,
                        false,
                    )
                })
            };
            sync_viewer_displays(self, &mut owner, vp.player, owner_pos.pos, desired);
        }

        // Despawn from any viewers no longer in the same world
        let stale_viewers: Vec<u128> = owner
            .viewer_displays
            .keys()
            .copied()
            .filter(|vk| !active_viewer_keys.contains(vk))
            .collect();
        for vk in stale_viewers {
            despawn_displays_for_viewer(&mut owner, Uuid::from_u128(vk));
        }
    }
}

fn has_active_animation(settings: &NameTagSettings, profile_id: &str) -> bool {
    if settings.glow_animations.is_empty() {
        return false;
    }
    let Some(profile) = settings.name_tags.iter().find(|p| p.id == profile_id) else {
        return false;
    };
    profile
        .display_groups
        .iter()
        .any(|g| g.glow.is_some() || g.lines.iter().any(|l| l.glow.is_some()))
}

fn build_placeholder_context(owner: &OwnerState) -> PlayerPlaceholderContext {
    let prefix = Groups::prefix(owner.uuid).ok().flatten().unwrap_or_default();
    let suffix = Groups::suffix(owner.uuid).ok().flatten().unwrap_or_default();
    PlayerPlaceholderContext {
        name: owner.name.clone(),
        world_name: owner.world_name.clone(),
        health: owner.health,
        max_health: owner.max_health,
        ping: owner.ping,
        game_mode: owner.game_mode_name.clone(),
        sneaking: owner.sneaking,
        prefix,
        suffix,
    }
}

fn render_profile_groups(
    profile: &NameTagProfile,
    settings: &NameTagSettings,
    ph_ctx: &PlayerPlaceholderContext,
    owner_uuid: Uuid,
    tick: u64,
) -> Vec<(usize, RenderedGroup)> {
    let mut out = Vec::new();
    for (idx, group) in profile.display_groups.iter().enumerate() {
        if let Some(rendered) = render_display_group(group, settings, ph_ctx, tick, |raw| {
            services::resolve_placeholders(Some(owner_uuid), raw).ok()
        }) {
            out.push((idx, rendered));
        }
    }
    out
}

/// Builds the list of [`DisplayPacketState`]s for each rendered display group, applying
/// `compactDisplayGroupStack`, `yOffset`, `translation`, `scale`, `billboard`, `viewRange`,
/// `sneakOpacity`, and `throughWallSettings`.
#[must_use]
pub fn build_desired_packet_states(
    profile: &NameTagProfile,
    rendered_groups: &[(usize, RenderedGroup)],
    settings: &NameTagSettings,
    sneaking: bool,
    obscured: bool,
) -> Vec<DisplayPacketState> {
    let mut states = Vec::with_capacity(rendered_groups.len());
    let mut compact_y = settings.behavior.y_offset;

    for (group_idx, rendered) in rendered_groups {
        let Some(group) = profile.display_groups.get(*group_idx) else {
            continue;
        };

        let y_pos = if settings.behavior.compact_display_group_stack {
            let y = compact_y;
            compact_y +=
                rendered.line_count as f32 * settings.behavior.display_group_line_height_blocks;
            y
        } else {
            settings.behavior.y_offset + group.y_offset
        };

        let translation = [
            group.translation[0],
            group.translation[1] + y_pos,
            group.translation[2],
        ];
        let billboard = group.billboard.unwrap_or(settings.behavior.default_billboard);
        let view_range = group
            .view_range
            .unwrap_or_else(|| settings.behavior.effective_view_range());
        let opacity = compute_effective_opacity(
            group.text_opacity,
            sneaking,
            settings.visibility.sneak_opacity,
            obscured,
            settings.visibility.through_wall_settings.opacity,
        );
        let flags = compute_text_display_flags(
            group.background.shadowed,
            group.background.see_through,
            group.background.default_background,
            group.alignment,
            sneaking,
            settings.visibility.through_wall_mode,
        );

        states.push(DisplayPacketState {
            text: rendered.text.clone(),
            translation,
            scale: group.scale,
            billboard,
            view_range,
            background_argb: group.background.to_argb(),
            opacity,
            flags,
            line_width: group.line_width,
        });
    }

    states
}

fn sync_viewer_displays(
    mgr: &NameTagManager,
    owner: &mut OwnerState,
    viewer: Uuid,
    spawn_pos: Vec3,
    desired: &[DisplayPacketState],
) {
    let v_key = viewer.to_u128();
    let mut need_remount = false;

    let current = owner.viewer_displays.entry(v_key).or_default();

    // Remove excess entities if fewer groups are active now
    if current.len() > desired.len() {
        let removed_ids: Vec<i32> = current.drain(desired.len()..).map(|d| d.entity_id).collect();
        if !removed_ids.is_empty() {
            let _ = packets::remove_entities(&removed_ids).send(viewer);
            need_remount = true;
        }
    }

    // Spawn missing entities if more groups became active
    while current.len() < desired.len() {
        let idx = current.len();
        let entity_id = mgr.alloc_entity_id();
        let entity_uuid = abi_support::ffi::uuid_from_bytes(*uuid::Uuid::new_v4().as_bytes());
        let add_pkt = packets::add_entity(entity_id, entity_uuid, "minecraft:text_display", spawn_pos)
            .build();
        if add_pkt.send(viewer).is_err() {
            break;
        }
        if let Ok(data_pkt) = build_display_data_packet(entity_id, &desired[idx]) {
            let _ = data_pkt.send(viewer);
        }
        current.push(SpawnedDisplay {
            entity_id,
            last_state: desired[idx].clone(),
        });
        need_remount = true;
    }

    // Send delta metadata packets only for groups whose rendered state actually changed
    for (spawned, target) in current.iter_mut().zip(desired.iter()) {
        if spawned.last_state != *target {
            if let Ok(data_pkt) = build_display_data_packet(spawned.entity_id, target) {
                let _ = data_pkt.send(viewer);
            }
            spawned.last_state = target.clone();
        }
    }

    if need_remount {
        let mut passengers: Vec<i32> = owner.real_passenger_ids.clone();
        passengers.extend(current.iter().map(|d| d.entity_id));
        if let Some(bid) = owner.active_bubble_id {
            passengers.push(bid);
        }
        let _ = set_passengers_packet(owner.network_id, &passengers).send(viewer);
    }
}

fn despawn_displays_for_viewer(owner: &mut OwnerState, viewer: Uuid) {
    let Some(removed) = owner.viewer_displays.remove(&viewer.to_u128()) else {
        return;
    };
    if removed.is_empty() {
        return;
    }
    let ids: Vec<i32> = removed.into_iter().map(|d| d.entity_id).collect();
    let _ = packets::remove_entities(&ids).send(viewer);
    if owner.network_id != 0 {
        let mut keep = owner.real_passenger_ids.clone();
        if let Some(bid) = owner.active_bubble_id {
            keep.push(bid);
        }
        let _ = set_passengers_packet(owner.network_id, &keep).send(viewer);
    }
}

/// Builds a `minecraft:set_entity_data` packet for a `minecraft:text_display` entity.
pub fn build_display_data_packet(
    entity_id: i32,
    state: &DisplayPacketState,
) -> Result<OutPacket> {
    Ok(packets::entity_data(entity_id)
        .display_interpolation_delay(0)
        .display_interpolation_duration(0)
        .display_teleport_duration(2)
        .display_translation(state.translation)
        .display_scale(state.scale)
        .display_billboard(state.billboard.to_protocol_byte())
        .display_view_range(state.view_range)
        .display_text(&state.text)?
        .display_line_width(state.line_width)
        .display_background(state.background_argb)
        .display_text_opacity(state.opacity)
        .display_text_flags(state.flags)
        .build())
}

/// Builds a `minecraft:set_passengers` packet mounting `passengers` onto `vehicle_id`.
#[must_use]
pub fn set_passengers_packet(vehicle_id: i32, passengers: &[i32]) -> OutPacket {
    OutPacket::new(
        "minecraft:set_passengers",
        Compound::new()
            .with("vehicle", vehicle_id)
            .with("passengers", passengers.to_vec()),
    )
}

fn read_world_names(world: WorldHandle) -> (String, String) {
    let mut folder = String::new();
    let mut dimension = String::new();
    let _ = World(world).info(|wi| {
        // SAFETY: Soulshale host guarantees `wi.folder` and `wi.dimension` are valid UTF-8 for the callback.
        folder = unsafe { abi_support::ffi::read_str(wi.folder) }
            .unwrap_or("")
            .to_owned();
        // SAFETY: Same host lifetime guarantee for `wi.dimension`.
        dimension = unsafe { abi_support::ffi::read_str(wi.dimension) }
            .unwrap_or("")
            .to_owned();
    });
    (folder, dimension)
}

fn game_mode_label(mode: u32) -> &'static str {
    match mode {
        game_mode::CREATIVE => "CREATIVE",
        game_mode::ADVENTURE => "ADVENTURE",
        game_mode::SPECTATOR => "SPECTATOR",
        _ => "SURVIVAL",
    }
}
