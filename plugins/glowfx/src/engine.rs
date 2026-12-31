//! Native Soulshale glow engine (ZERO `packetevents`):
//! - Tracks per-player glow mode (`Static`, `Rainbow`, `Flashing`, `FlashingRainbow`, `None`),
//!   rainbow palette index, flashing visibility toggle, world suppression, and team backup.
//! - Uses Soulshale native `EntityMut::set_glowing` + `scoreboard::Team` color.
//! - Runs deterministic tick progression testable offline without a live server.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use abi_support::i18n::I18n;
use dashmap::DashMap;
use parking_lot::RwLock;
use soulshale_plugin::prelude::*;
use soulshale_plugin::scoreboard::{CollisionRule, Team, TeamColor, Visibility};

use crate::color::{GlowColor, GlowMode, SpeedModifier, is_glowfx_team_name};
use crate::config::{GlowConfig, LoadedConfig, load_from_disk, render_text};
use crate::storage::{GlowStore, StoredGlow};

/// Saved non-`glowfx` team metadata so disabling glow cleanly restores `tablistpro` / vanilla teams.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviousTeamBackup {
    /// Name of the external team.
    pub team_name: String,
    /// Original color of that team before `glowfx` patched it.
    pub original_color: Option<TeamColor>,
    /// `true` when we patched an exclusive 1-member team (e.g. `tablistpro`) in place rather than
    /// moving the player to `fg_<color>`.
    pub patched_in_place: bool,
}

/// Active in-memory glow state for a single online player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayerGlowState {
    /// Player's Minecraft username (used as scoreboard holder).
    pub player_name: String,
    /// Current world folder/dimension name.
    pub world_name: String,
    /// Active glow mode.
    pub mode: GlowMode,
    /// Animation speed modifier (Normal / Slow / Fast).
    pub speed: SpeedModifier,
    /// Current index into [`GlowColor::RAINBOW_CYCLE`].
    pub rainbow_index: usize,
    /// Current on/off visibility state for flashing modes.
    pub flash_visible: bool,
    /// `true` while the player is inside a `Disabled_Worlds` world.
    pub suppressed_by_world: bool,
    /// Saved external team info for clean restoration.
    pub previous_team: Option<PreviousTeamBackup>,
}

impl PlayerGlowState {
    /// Returns the effective outline color at this moment, or `None` if inactive/suppressed.
    #[must_use]
    pub fn effective_color(&self) -> Option<GlowColor> {
        if self.suppressed_by_world {
            return None;
        }
        self.mode.effective_color(self.rainbow_index)
    }

    /// Returns whether the entity's `GLOWING` metadata flag should currently be `true`.
    #[must_use]
    pub fn should_entity_glow(&self) -> bool {
        if !self.mode.is_active() || self.suppressed_by_world {
            return false;
        }
        if self.mode.is_flashing() {
            self.flash_visible
        } else {
            true
        }
    }
}

/// Action emitted by a pure tick step for a single player.
#[derive(Clone, Debug)]
pub struct TickUpdate {
    /// Player UUID.
    pub player: Uuid,
    /// Player username.
    pub player_name: String,
    /// Updated color to apply on team, if color changed this tick.
    pub new_color: Option<GlowColor>,
    /// Updated entity glowing boolean, if visibility toggled this tick.
    pub new_glowing: Option<bool>,
}

/// Outcome of requesting a glow mode change for a player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetGlowOutcome {
    /// Glow was enabled or updated to the new mode.
    Updated(GlowMode),
    /// Glow was disabled.
    Disabled,
    /// Player already had this exact mode selected.
    AlreadySelected,
    /// Player was not glowing when disable was requested.
    NotGlowing,
    /// Blocked because `Flash_Rainbow` is disabled in config.
    FlashRainbowDisallowed,
    /// Blocked because the player's current world is in `Disabled_Worlds`.
    WorldDisabled,
}

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

/// Core concurrent glow engine shared across commands, GUI, placeholders, C-ABI, and tick task.
#[derive(Debug)]
pub struct GlowEngine {
    data_dir: PathBuf,
    pub i18n: Arc<I18n>,
    config_dir: RwLock<PathBuf>,
    config: RwLock<GlowConfig>,
    store: Arc<GlowStore>,
    states: DashMap<u128, PlayerGlowState>,
    created_teams: DashMap<GlowColor, ()>,
    tick_counter: AtomicU64,
    load_warnings: RwLock<Vec<String>>,
}

impl GlowEngine {
    /// Creates a new engine loading `../FancyGlow/config.yml` (fallback `data_dir`) and opening
    /// `data_dir/glowfx.db` in SQLite WAL mode.
    pub fn new(data_dir: PathBuf) -> Result<Self> {
        let loaded = load_from_disk(&data_dir);
        let db_path = data_dir.join("glowfx.db");
        let mut warnings = loaded.warnings;
        let store = match GlowStore::open(&db_path) {
            Ok(s) => s,
            Err(err) => {
                warnings.push(format!(
                    "failed to open SQLite WAL {}: {err} (using in-memory fallback)",
                    db_path.display()
                ));
                GlowStore::open_in_memory().map_err(|mem_err| {
                    soulshale_plugin::Error::new(
                        soulshale_plugin::ErrorCode::Other,
                        format!("failed to open glowfx SQLite store: {mem_err}"),
                    )
                })?
            }
        };
        Ok(Self::from_parts(
            data_dir,
            loaded.config_dir,
            loaded.config,
            store,
            warnings,
        ))
    }

    /// Constructs an engine from explicit components (ideal for deterministic unit testing).
    pub fn from_parts(
        data_dir: PathBuf,
        config_dir: PathBuf,
        config: GlowConfig,
        store: GlowStore,
        warnings: Vec<String>,
    ) -> Self {
        let i18n = Arc::new(I18n::load(
            &data_dir,
            "vi",
            &[("en", EN_YML), ("vi", VI_YML)],
        ));
        Self {
            data_dir,
            i18n,
            config_dir: RwLock::new(config_dir),
            config: RwLock::new(config),
            store: Arc::new(store),
            states: DashMap::new(),
            created_teams: DashMap::new(),
            tick_counter: AtomicU64::new(0),
            load_warnings: RwLock::new(warnings),
        }
    }

    /// Returns a cloned snapshot of the active [`GlowConfig`].
    pub fn config(&self) -> GlowConfig {
        self.config.read().clone()
    }

    /// Returns the active configuration directory path.
    pub fn config_dir(&self) -> PathBuf {
        self.config_dir.read().clone()
    }

    /// Returns any non-fatal warnings encountered during the last config load.
    pub fn warnings(&self) -> Vec<String> {
        self.load_warnings.read().clone()
    }

    /// Shared reference to the underlying SQLite WAL store.
    pub fn store(&self) -> &Arc<GlowStore> {
        &self.store
    }

    /// Hot-reloads `config.yml` and locale files from disk and re-evaluates disabled worlds.
    pub fn reload(&self) -> LoadedConfig {
        self.i18n.reload();
        let loaded = load_from_disk(&self.data_dir);
        *self.config_dir.write() = loaded.config_dir.clone();
        *self.config.write() = loaded.config.clone();
        *self.load_warnings.write() = loaded.warnings.clone();

        // Re-check disabled worlds for every currently tracked online player.
        let cfg = loaded.config.clone();
        let keys: Vec<(u128, String)> = self
            .states
            .iter()
            .map(|e| (*e.key(), e.value().world_name.clone()))
            .collect();
        for (raw_uuid, world) in keys {
            let uuid = u128_to_uuid(raw_uuid);
            let disabled = cfg.is_world_disabled(&world);
            let mut needs_sync = false;
            if let Some(mut st) = self.states.get_mut(&raw_uuid)
                && st.suppressed_by_world != disabled
            {
                st.suppressed_by_world = disabled;
                needs_sync = true;
            }
            if needs_sync {
                self.sync_player_visual(None, uuid);
            }
        }
        loaded
    }

    /// Returns the number of currently active glowing players (excluding `GlowMode::None`).
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.states
            .iter()
            .filter(|e| e.value().mode.is_active())
            .count()
    }

    /// Returns the current [`PlayerGlowState`] snapshot for `player`, if tracked.
    #[must_use]
    pub fn get_state(&self, player: Uuid) -> Option<PlayerGlowState> {
        self.states.get(&player.to_u128()).map(|r| r.clone())
    }

    /// Returns the active [`GlowMode`] for `player` (`GlowMode::None` when not glowing).
    #[must_use]
    pub fn get_mode(&self, player: Uuid) -> GlowMode {
        self.states
            .get(&player.to_u128())
            .map_or(GlowMode::None, |r| r.mode)
    }

    /// Returns the effective current [`GlowColor`] for `player` (resolving current rainbow frame).
    #[must_use]
    pub fn get_effective_color(&self, player: Uuid) -> Option<GlowColor> {
        self.states
            .get(&player.to_u128())
            .and_then(|r| r.effective_color())
    }

    /// Returns all currently active glowing `(Uuid, PlayerGlowState)` entries.
    #[must_use]
    pub fn active_players(&self) -> Vec<(Uuid, PlayerGlowState)> {
        self.states
            .iter()
            .filter(|e| e.value().mode.is_active())
            .map(|e| (u128_to_uuid(*e.key()), e.value().clone()))
            .collect()
    }

    /// Registers a player on join and restores persisted glow state if `Persistent_Mode` is true.
    ///
    /// Pure state transition (returns restored mode if active); call [`Self::on_player_join`] on
    /// live server to also apply scoreboard team and entity glowing flag.
    pub fn register_player_join(
        &self,
        player: Uuid,
        player_name: &str,
        world_name: &str,
    ) -> Option<GlowMode> {
        let cfg = self.config();
        let disabled = cfg.is_world_disabled(world_name);
        let stored = if cfg.persistent_mode {
            self.store.get(player).ok().flatten()
        } else {
            None
        };
        let (mode, speed) = match stored {
            Some(StoredGlow { mode, speed }) => (mode, speed),
            None => (GlowMode::None, SpeedModifier::Normal),
        };
        self.states.insert(
            player.to_u128(),
            PlayerGlowState {
                player_name: player_name.to_owned(),
                world_name: world_name.to_owned(),
                mode,
                speed,
                rainbow_index: 0,
                flash_visible: true,
                suppressed_by_world: disabled,
                previous_team: None,
            },
        );
        mode.is_active().then_some(mode)
    }

    /// Handles live `PlayerJoin`: restores persistent glow and applies visuals (or notifies if
    /// world is disabled).
    pub fn on_player_join(
        &self,
        ctx: &Ctx<'_>,
        player: Uuid,
        player_name: &str,
        world_name: &str,
    ) {
        if let Some(_mode) = self.register_player_join(player, player_name, world_name) {
            let suppressed = self
                .states
                .get(&player.to_u128())
                .is_some_and(|s| s.suppressed_by_world);
            if suppressed {
                let msg = self.config().messages.disabled_world_message;
                let _ = Player::new(player).send(render_text(&msg));
            } else {
                self.sync_player_visual(Some(ctx), player);
            }
        }
    }

    /// Handles player world change in memory.
    ///
    /// Returns `(should_sync, notify_disabled_world)`.
    pub fn apply_world_change(&self, player: Uuid, new_world: &str) -> (bool, bool) {
        let cfg = self.config();
        let disabled = cfg.is_world_disabled(new_world);
        if let Some(mut st) = self.states.get_mut(&player.to_u128()) {
            st.world_name = new_world.to_owned();
            let was_suppressed = st.suppressed_by_world;
            st.suppressed_by_world = disabled;
            if st.mode.is_active() && was_suppressed != disabled {
                return (true, disabled);
            }
        }
        (false, false)
    }

    /// Handles live `PlayerChangeWorld`: enforces `Disabled_Worlds` and re-applies glow on exit.
    pub fn on_world_change(&self, ctx: &Ctx<'_>, player: Uuid, new_world: &str) {
        let (should_sync, notify_disabled) = self.apply_world_change(player, new_world);
        if should_sync {
            self.sync_player_visual(Some(ctx), player);
            if notify_disabled {
                let msg = self.config().messages.disabled_world_message;
                let _ = Player::new(player).send(render_text(&msg));
            }
        }
    }

    /// Handles live `PlayerRespawn`: re-applies `GLOWING` entity flag after Minecraft resets it.
    pub fn on_respawn(&self, ctx: &Ctx<'_>, player: Uuid) {
        if self.get_mode(player).is_active() {
            self.sync_player_visual(Some(ctx), player);
        }
    }

    /// Handles live `PlayerLeave`: cleans up visual team membership and in-memory entry; deletes
    /// persisted DB row when `Persistent_Mode` is false.
    pub fn on_player_leave(&self, player: Uuid, player_name: &str) {
        let cfg = self.config();
        if let Some((_, state)) = self.states.remove(&player.to_u128()) {
            if state.mode.is_active() {
                restore_team_for_player(player_name, state.previous_team.as_ref());
            }
        } else {
            leave_glowfx_team_if_member(player_name);
        }
        if !cfg.persistent_mode
            && let Err(err) = self.store.delete(player)
        {
            soulshale_plugin::warn!("glowfx: failed to delete glow state for {player_name}: {err}");
        }
    }

    /// Pure state transition for setting a player's glow mode (updates in-memory state + SQLite).
    ///
    /// Does not invoke live host FFI calls so unit tests can exercise every branch cleanly.
    pub fn set_mode_in_memory(
        &self,
        player: Uuid,
        player_name: &str,
        world_name: &str,
        requested: GlowMode,
        speed: SpeedModifier,
        allow_disabled_world: bool,
    ) -> SetGlowOutcome {
        let cfg = self.config();
        let disabled = cfg.is_world_disabled(world_name);

        if requested == GlowMode::None {
            let was_active = self
                .states
                .get(&player.to_u128())
                .is_some_and(|s| s.mode.is_active());
            if !was_active {
                if let Err(err) = self.store.delete(player) {
                    soulshale_plugin::warn!("glowfx: failed to delete glow state for {player_name}: {err}");
                }
                return SetGlowOutcome::NotGlowing;
            }
            if let Some(mut st) = self.states.get_mut(&player.to_u128()) {
                st.mode = GlowMode::None;
                st.speed = SpeedModifier::Normal;
                st.flash_visible = false;
            }
            if let Err(err) = self.store.delete(player) {
                soulshale_plugin::warn!("glowfx: failed to delete glow state for {player_name}: {err}");
            }
            return SetGlowOutcome::Disabled;
        }

        if disabled && !allow_disabled_world {
            return SetGlowOutcome::WorldDisabled;
        }

        if requested == GlowMode::FlashingRainbow && !cfg.flash_rainbow {
            return SetGlowOutcome::FlashRainbowDisallowed;
        }

        let current = self.get_state(player);
        if let Some(ref st) = current
            && st.mode == requested
            && st.speed == speed
        {
            return SetGlowOutcome::AlreadySelected;
        }

        let prev_team = current.as_ref().and_then(|s| s.previous_team.clone());
        let rainbow_idx = current.as_ref().map_or(0, |s| s.rainbow_index);

        self.states.insert(
            player.to_u128(),
            PlayerGlowState {
                player_name: player_name.to_owned(),
                world_name: world_name.to_owned(),
                mode: requested,
                speed,
                rainbow_index: rainbow_idx,
                flash_visible: true,
                suppressed_by_world: disabled,
                previous_team: prev_team,
            },
        );
        if cfg.persistent_mode
            && let Err(err) = self.store.set(player, requested, speed)
        {
            soulshale_plugin::warn!("glowfx: failed to persist glow state for {player_name}: {err}");
        }
        SetGlowOutcome::Updated(requested)
    }

    /// Toggles `Flashing` relative to the player's current mode (matching FancyGlow behavior):
    /// - If `Flashing(c)` -> switches back to `Static(c)`
    /// - If `FlashingRainbow` -> switches back to `Rainbow`
    /// - If `Rainbow` -> `FlashingRainbow` if `Flash_Rainbow` is true, else `FlashRainbowDisallowed`
    /// - If `Static(c)` -> `Flashing(c)`
    /// - If `None` -> `Flashing(White)`
    pub fn toggle_flashing_in_memory(
        &self,
        player: Uuid,
        player_name: &str,
        world_name: &str,
        speed: SpeedModifier,
    ) -> SetGlowOutcome {
        let cfg = self.config();
        let current = self.get_mode(player);
        let target = match current {
            GlowMode::Flashing(c) => GlowMode::Static(c),
            GlowMode::FlashingRainbow => GlowMode::Rainbow,
            GlowMode::Rainbow => {
                if cfg.flash_rainbow {
                    GlowMode::FlashingRainbow
                } else {
                    return SetGlowOutcome::FlashRainbowDisallowed;
                }
            }
            GlowMode::Static(c) => GlowMode::Flashing(c),
            GlowMode::None => GlowMode::Flashing(GlowColor::White),
        };
        self.set_mode_in_memory(player, player_name, world_name, target, speed, false)
    }

    /// Toggles `Rainbow` relative to the player's current mode:
    /// - If `Rainbow` -> `None`
    /// - If `FlashingRainbow` -> `Flashing(White)`
    /// - If `Flashing(_)` -> `FlashingRainbow` if `Flash_Rainbow` is true, else `Rainbow`
    /// - Otherwise -> `Rainbow`
    pub fn toggle_rainbow_in_memory(
        &self,
        player: Uuid,
        player_name: &str,
        world_name: &str,
        speed: SpeedModifier,
    ) -> SetGlowOutcome {
        let cfg = self.config();
        let current = self.get_mode(player);
        let target = match current {
            GlowMode::Rainbow => GlowMode::None,
            GlowMode::FlashingRainbow => GlowMode::Flashing(GlowColor::White),
            GlowMode::Flashing(_) if cfg.flash_rainbow => GlowMode::FlashingRainbow,
            _ => GlowMode::Rainbow,
        };
        self.set_mode_in_memory(player, player_name, world_name, target, speed, false)
    }

    /// Sets a player's glow mode and synchronizes live visuals (team color + entity glowing flag).
    #[allow(clippy::too_many_arguments)]
    pub fn set_player_glow(
        &self,
        ctx: Option<&Ctx<'_>>,
        player: Uuid,
        player_name: &str,
        world_name: &str,
        requested: GlowMode,
        speed: SpeedModifier,
        allow_disabled_world: bool,
    ) -> SetGlowOutcome {
        let outcome = self.set_mode_in_memory(
            player,
            player_name,
            world_name,
            requested,
            speed,
            allow_disabled_world,
        );
        match outcome {
            SetGlowOutcome::Updated(_) | SetGlowOutcome::Disabled => {
                self.sync_player_visual(ctx, player);
            }
            _ => {}
        }
        outcome
    }

    /// Disables glow for all currently active players and returns the count disabled.
    pub fn disable_all(&self, ctx: Option<&Ctx<'_>>) -> usize {
        let active: Vec<(Uuid, String, String)> = self
            .states
            .iter()
            .filter(|e| e.value().mode.is_active())
            .map(|e| {
                (
                    u128_to_uuid(*e.key()),
                    e.value().player_name.clone(),
                    e.value().world_name.clone(),
                )
            })
            .collect();
        let mut count = 0usize;
        for (uuid, name, world) in active {
            if matches!(
                self.set_player_glow(
                    ctx,
                    uuid,
                    &name,
                    &world,
                    GlowMode::None,
                    SpeedModifier::Normal,
                    true,
                ),
                SetGlowOutcome::Disabled
            ) {
                count += 1;
            }
        }
        count
    }

    /// Advances animated glow modes (`Rainbow`, `Flashing`, `FlashingRainbow`) by one server tick
    /// and returns the list of visual deltas to apply.
    ///
    /// Pure & deterministic for unit testing.
    pub fn advance_tick(&self, tick: u64) -> Vec<TickUpdate> {
        let cfg = self.config();
        let base_rainbow = cfg.rainbow_update_interval.max(1);
        let base_flash = cfg.flashing_update_interval.max(1);

        let mut updates = Vec::new();
        for mut entry in self.states.iter_mut() {
            let raw_uuid = *entry.key();
            let st = entry.value_mut();
            if !st.mode.is_active() || st.suppressed_by_world {
                continue;
            }
            let mut new_color = None;
            let mut new_glowing = None;

            if st.mode.is_rainbow() {
                let interval = st.speed.apply_interval(base_rainbow);
                if tick > 0 && tick.is_multiple_of(interval) {
                    st.rainbow_index = (st.rainbow_index + 1) % GlowColor::RAINBOW_CYCLE.len();
                    new_color = st.mode.effective_color(st.rainbow_index);
                }
            }
            if st.mode.is_flashing() {
                let interval = st.speed.apply_interval(base_flash);
                if tick > 0 && tick.is_multiple_of(interval) {
                    st.flash_visible = !st.flash_visible;
                    new_glowing = Some(st.flash_visible);
                }
            }

            if new_color.is_some() || new_glowing.is_some() {
                updates.push(TickUpdate {
                    player: u128_to_uuid(raw_uuid),
                    player_name: st.player_name.clone(),
                    new_color,
                    new_glowing,
                });
            }
        }
        updates
    }

    /// Executes one live scheduler tick: advances animations and applies any resulting visual
    /// deltas natively via Soulshale scoreboard teams and `EntityMut::set_glowing`.
    pub fn on_server_tick(&self) {
        let tick = self.tick_counter.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        // Fast-path exit when no players exist so idle servers avoid config clones & map scans.
        if self.states.is_empty() {
            return;
        }
        let updates = self.advance_tick(tick);
        for upd in updates {
            if let Some(color) = upd.new_color {
                self.apply_team_color_for_player(upd.player, &upd.player_name, color);
            }
            if let Some(glowing) = upd.new_glowing {
                apply_entity_glowing(None, upd.player, glowing);
            }
        }
    }

    /// Synchronizes a player's live entity glowing flag and scoreboard team color with their
    /// current [`PlayerGlowState`].
    pub fn sync_player_visual(&self, ctx: Option<&Ctx<'_>>, player: Uuid) {
        let Some(snapshot) = self.get_state(player) else {
            return;
        };
        if let Some(color) = snapshot.effective_color() {
            self.apply_team_color_for_player(player, &snapshot.player_name, color);
            apply_entity_glowing(ctx, player, snapshot.should_entity_glow());
        } else {
            apply_entity_glowing(ctx, player, false);
            restore_team_for_player(&snapshot.player_name, snapshot.previous_team.as_ref());
            if let Some(mut st) = self.states.get_mut(&player.to_u128()) {
                st.previous_team = None;
            }
        }
    }

    /// Ensures the dedicated `fg_<color>` team exists on the main scoreboard with `color`.
    fn ensure_color_team(&self, color: GlowColor) -> Team {
        let name = color.team_name();
        let team = Team::of(name);
        if !self.created_teams.contains_key(&color) {
            if team.options().is_err() {
                let _ = Team::add(name);
            }
            let _ = team.set_color(Some(color.team_color()));
            let _ = team.set_friendly_fire(true);
            let _ = team.set_collision_rule(CollisionRule::Always);
            let _ = team.set_nametag_visibility(Visibility::Always);
            self.created_teams.insert(color, ());
        }
        team
    }

    /// Applies `color` to `player_name` on the main scoreboard, preserving exclusive external
    /// teams (such as `tablistpro`'s per-player sorting teams) when present.
    fn apply_team_color_for_player(&self, player: Uuid, player_name: &str, color: GlowColor) {
        if player_name.is_empty() {
            return;
        }
        // Check if we already patched an exclusive external team in place.
        let existing_backup = self
            .states
            .get(&player.to_u128())
            .and_then(|s| s.previous_team.clone());

        if let Some(ref backup) = existing_backup
            && backup.patched_in_place
        {
            let ext_team = Team::of(&backup.team_name);
            if ext_team.set_color(Some(color.team_color())).is_ok() {
                return;
            }
        }

        // Inspect current team membership before joining `fg_<color>`.
        if let Ok(Some(current_team)) = Team::of_holder(player_name) {
            let cur_name = current_team.name().to_owned();
            if !is_glowfx_team_name(&cur_name) {
                let orig_color = current_team.options().ok().and_then(|o| o.color);
                let single_member = current_team
                    .members()
                    .ok()
                    .is_some_and(|m| m.len() <= 1);
                if single_member {
                    // Preserve tablistpro/custom prefix & suffix by recoloring the single-member team.
                    if current_team.set_color(Some(color.team_color())).is_ok() {
                        if let Some(mut st) = self.states.get_mut(&player.to_u128())
                            && st.previous_team.is_none()
                        {
                            st.previous_team = Some(PreviousTeamBackup {
                                team_name: cur_name,
                                original_color: orig_color,
                                patched_in_place: true,
                            });
                        }
                        return;
                    }
                } else if let Some(mut st) = self.states.get_mut(&player.to_u128())
                    && st.previous_team.is_none()
                {
                    st.previous_team = Some(PreviousTeamBackup {
                        team_name: cur_name,
                        original_color: orig_color,
                        patched_in_place: false,
                    });
                }
            }
        }

        let team = self.ensure_color_team(color);
        if team.join(player_name).is_err() {
            // Recreate team if removed externally, then join once more.
            self.created_teams.remove(&color);
            let recreated = self.ensure_color_team(color);
            let _ = recreated.join(player_name);
        }
    }

    /// Cleans up all active glows and managed `fg_*` teams on plugin disable.
    pub fn shutdown(&self) {
        let entries: Vec<(Uuid, PlayerGlowState)> = self
            .states
            .iter()
            .map(|e| (u128_to_uuid(*e.key()), e.value().clone()))
            .collect();
        for (uuid, state) in entries {
            if state.mode.is_active() {
                apply_entity_glowing(None, uuid, false);
                restore_team_for_player(&state.player_name, state.previous_team.as_ref());
            }
        }
        self.states.clear();

        let teams: Vec<GlowColor> = self.created_teams.iter().map(|e| *e.key()).collect();
        self.created_teams.clear();
        for color in teams {
            let _ = Team::of(color.team_name()).remove();
        }
    }
}

/// Applies the native Soulshale entity `GLOWING` metadata flag (`0x40`).
pub(crate) fn apply_entity_glowing(ctx: Option<&Ctx<'_>>, player: Uuid, glowing: bool) {
    if let Some(c) = ctx
        && c.entity(player).set_glowing(glowing).is_ok()
    {
        return;
    }
    let _ = scheduler::run_on(Owner::of_entity(player), 0, move |owner_ctx| {
        let _ = owner_ctx.entity(player).set_glowing(glowing);
        Ok(())
    });
}

fn leave_glowfx_team_if_member(player_name: &str) {
    if player_name.is_empty() {
        return;
    }
    if let Ok(Some(team)) = Team::of_holder(player_name)
        && is_glowfx_team_name(team.name())
    {
        let _ = Team::leave(player_name);
    }
}

fn restore_team_for_player(player_name: &str, backup: Option<&PreviousTeamBackup>) {
    if player_name.is_empty() {
        return;
    }
    if let Some(prev) = backup {
        if prev.patched_in_place {
            let team = Team::of(&prev.team_name);
            // Guard against corrupting a team if other players joined it after we patched it.
            let still_exclusive = team.members().ok().is_some_and(|m| m.len() <= 1);
            if still_exclusive {
                let _ = team.set_color(prev.original_color);
            }
            return;
        }
        leave_glowfx_team_if_member(player_name);
        let _ = Team::of(&prev.team_name).join(player_name);
    } else {
        leave_glowfx_team_if_member(player_name);
    }
}

/// Converts a `u128` back into a Soulshale ABI [`Uuid`].
#[must_use]
pub const fn u128_to_uuid(val: u128) -> Uuid {
    Uuid {
        hi: (val >> 64) as u64,
        lo: val as u64,
    }
}

/// Resolves a loaded `WorldHandle`'s folder name safely (empty string if unavailable).
#[must_use]
pub fn resolve_world_name(handle: soulshale_abi::WorldHandle) -> String {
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
    name
}

/// Resolves an online player's current world folder name (empty string if offline/unavailable).
#[must_use]
pub fn player_world_name(player: Uuid) -> String {
    Player::new(player)
        .info()
        .ok()
        .map(|info| resolve_world_name(info.world))
        .unwrap_or_default()
}
