//! Shared concurrent runtime state (`RadarRuntime`), per-player state, energy tick logic,
//! Vault fuel purchases, and bossbar lifecycle.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use abi_support::menu::OpenMenuTracker;
use dashmap::DashMap;
use parking_lot::{Mutex, RwLock};
use soulshale_plugin::abi::WorldHandle;
use soulshale_plugin::abi::players::sound_source;
use soulshale_plugin::abi::worlds::world_flag;
use soulshale_plugin::bossbar::{BarColor, BarStyle, BossBar};
use soulshale_plugin::services::Economy;
use soulshale_plugin::{Ctx, Player, Text, Uuid, World};

use crate::compass::{
    VeinCluster, bossbar_color_tier, compass_bar_360, direction_icon, energy_percent,
    format_energy_mm_ss, is_radar_item, nether_scaled_pos, relative_yaw, render_hud_line,
};
use crate::config::{DisplayMode, LangConfig, RadarConfig, SoundSpec, resolve_config_dir};
use crate::data::{PlayerDataStore, SavedLocation, UserData, abi_uuid_string};
use crate::permissions::{ResolvedPermissions, resolve_permissions};
use crate::stealth;

/// Permission node to use `/radar` and open GUIs.
pub const PERM_USE: &str = "radarnav.use";
/// Permission node for admin panel and admin commands.
pub const PERM_ADMIN: &str = "radarnav.admin";

/// Active custom waypoint or shared-location target.
#[derive(Clone, Debug, PartialEq)]
pub struct CustomTarget {
    /// Display label shown on the HUD.
    pub label: String,
    /// Target world & coordinates.
    pub location: SavedLocation,
    /// Kind identifier (`waypoint`, `death`, `shared`, `find`, `warp`).
    pub kind: String,
}

/// Result of a single 1-second energy tick.
#[derive(Clone, Debug, PartialEq)]
pub enum EnergyTickEvent {
    /// No chat notification needed.
    None,
    /// Battery just reached zero.
    Depleted,
    /// Battery just reached full capacity.
    Recharged,
    /// Battery is below `low_warning_seconds`.
    LowWarning {
        /// Remaining whole seconds.
        seconds: u64,
    },
}

/// Result of attempting to buy a fuel package via Vault economy.
#[derive(Clone, Debug, PartialEq)]
pub enum PurchaseOutcome {
    /// Purchase succeeded.
    Success {
        /// Package display name.
        package_name: String,
        /// Seconds added (actual delta after capping).
        seconds_added: f64,
        /// Remaining player balance.
        balance: f64,
    },
    /// Shop is disabled in `config.yml`.
    Disabled,
    /// Package index out of range.
    InvalidPackage,
    /// Battery is already full.
    AlreadyFull,
    /// Player cannot afford the package.
    InsufficientFunds {
        /// Required price.
        price: f64,
        /// Current player balance.
        balance: f64,
    },
    /// Economy provider unavailable or returned an error.
    EconomyError(String),
}

/// How long a cached [`ResolvedPermissions`] stays valid without a group-change event.
const PERM_CACHE_TTL: Duration = Duration::from_secs(5);

/// Last rendered HUD payload cached per player to avoid redundant BossBar/ActionBar FFI calls.
#[derive(Clone, Debug, PartialEq, Eq)]
struct HudCache {
    visible: bool,
    mode: DisplayMode,
    text: String,
    progress_bits: u32,
    color: BarColor,
}

/// Runtime state for a single player.
#[derive(Clone, Debug)]
pub struct PlayerRadarState {
    /// Persistent `userdata/<uuid>.yml` record.
    pub data: UserData,
    /// Active custom location target (death, waypoint, shared coord, warp).
    pub custom_target: Option<CustomTarget>,
    /// Active realtime player-finder target UUID.
    pub find_target_uuid: Option<Uuid>,
    /// Cached ore vein clusters from the latest world scan.
    pub cached_veins: Vec<VeinCluster>,
    /// Seconds elapsed since the last low-energy warning chat message.
    pub low_warn_timer: u64,
    /// Latest computed HUD snapshot for `%radar_*%` placeholders.
    pub last_compass_bar: String,
    /// Latest target display name for placeholders.
    pub last_target_name: String,
    /// Latest target distance string for placeholders.
    pub last_target_distance: String,
    /// Latest target Y-diff string for placeholders.
    pub last_target_ydiff: String,
    /// Latest target direction string for placeholders.
    pub last_target_direction: String,
    /// Approved requester UUIDs who may track this player without prompting again.
    pub approved_trackers: HashSet<u128>,
    /// Pending incoming track requests (`requester_uuid -> is_find_mode`).
    pub pending_requests: BTreeMap<u128, bool>,
    /// Cached resolved permissions and timestamp of last refresh.
    cached_perms: Option<(ResolvedPermissions, Instant)>,
    /// Last dispatched HUD state for diffing.
    last_hud: Option<HudCache>,
    /// Whether this player has unsaved userdata changes.
    pub dirty: bool,
}

impl PlayerRadarState {
    /// Wraps a [`UserData`] record in a runtime state container.
    #[must_use]
    pub fn from_data(data: UserData) -> Self {
        Self {
            data,
            custom_target: None,
            find_target_uuid: None,
            cached_veins: Vec::new(),
            low_warn_timer: 0,
            last_compass_bar: compass_bar_360(0.0),
            last_target_name: String::new(),
            last_target_distance: String::new(),
            last_target_ydiff: String::new(),
            last_target_direction: String::new(),
            approved_trackers: HashSet::new(),
            pending_requests: BTreeMap::new(),
            cached_perms: None,
            last_hud: None,
            dirty: false,
        }
    }

    /// Returns `true` if any ore target is enabled.
    #[must_use]
    pub fn has_ore_targets(&self) -> bool {
        !self.data.active_ore_ids.is_empty()
    }

    /// Returns `true` if any player or find target is active.
    #[must_use]
    pub fn has_player_targets(&self) -> bool {
        !self.data.target_player_uuids.is_empty() || self.find_target_uuid.is_some()
    }

    /// Returns `true` if any tracking mode is currently active.
    #[must_use]
    pub fn has_any_targets(&self) -> bool {
        self.has_ore_targets() || self.has_player_targets() || self.custom_target.is_some()
    }

    /// Clears all active ore, player, find, and waypoint targets.
    pub fn clear_all_targets(&mut self) {
        self.data.active_ore_ids.clear();
        self.data.target_player_uuids.clear();
        self.data.focused_target = None;
        self.custom_target = None;
        self.find_target_uuid = None;
        self.cached_veins.clear();
        self.last_target_name.clear();
        self.last_target_distance.clear();
        self.last_target_ydiff.clear();
        self.last_target_direction.clear();
        self.dirty = true;
    }

    /// Effective display mode falling back to global config default.
    #[must_use]
    pub fn effective_display_mode(&self, global_default: DisplayMode) -> DisplayMode {
        if self.data.personal_display_mode.trim().is_empty() {
            global_default
        } else {
            DisplayMode::parse(&self.data.personal_display_mode)
        }
    }

    /// Advances battery energy by 1 second (pure function for unit testing).
    pub fn tick_energy(
        &mut self,
        cfg: &RadarConfig,
        perms: &ResolvedPermissions,
        is_holding_radar: bool,
    ) -> EnergyTickEvent {
        let max_e = perms.max_energy_seconds;
        let draining = !perms.bypass_energy
            && !self.data.depleted
            && is_holding_radar
            && self.has_any_targets();

        if draining {
            let mut drain = 0.0;
            if self.has_ore_targets() {
                drain += cfg.energy.drain.ore_scan;
            }
            if self.has_player_targets() {
                drain += cfg.energy.drain.player_track;
            }
            if drain <= 0.0 && self.custom_target.is_some() {
                drain = cfg.energy.drain.player_track;
            }
            let prev = self.data.energy_seconds;
            self.data.energy_seconds = (prev - drain).max(0.0);
            self.dirty = true;

            if self.data.energy_seconds <= 0.0 {
                self.data.depleted = true;
                self.low_warn_timer = 0;
                return EnergyTickEvent::Depleted;
            }
            if cfg.energy.notify.low_warning_seconds > 0.0
                && self.data.energy_seconds <= cfg.energy.notify.low_warning_seconds
            {
                self.low_warn_timer = self.low_warn_timer.saturating_add(1);
                let interval = cfg.energy.notify.low_warning_interval.max(1);
                if self.low_warn_timer == 1 || self.low_warn_timer >= interval {
                    self.low_warn_timer = 0;
                    return EnergyTickEvent::LowWarning {
                        seconds: self.data.energy_seconds.ceil() as u64,
                    };
                }
            } else {
                self.low_warn_timer = 0;
            }
            return EnergyTickEvent::None;
        }

        if cfg.energy.recharge.enabled
            && (cfg.energy.recharge.recharge_while_holding || !self.has_any_targets())
            && self.data.energy_seconds < max_e
        {
            let was_depleted = self.data.depleted;
            self.data.energy_seconds =
                (self.data.energy_seconds + perms.recharge_rate_per_second).min(max_e);
            self.dirty = true;
            if self.data.energy_seconds >= max_e {
                self.data.depleted = false;
                self.low_warn_timer = 0;
                return EnergyTickEvent::Recharged;
            }
            if was_depleted && self.data.energy_seconds >= (max_e * 0.1).min(30.0) {
                self.data.depleted = false;
            }
        }

        EnergyTickEvent::None
    }
}

/// Active GUI session tracked per viewer in [`OpenMenuTracker`].
#[derive(Clone, Debug)]
pub struct RadarMenuSession {
    /// Menu view currently open.
    pub kind: crate::gui::MenuKind,
    /// Total inventory size (`rows * 9`).
    pub size: u32,
    /// Map of slot index -> click action.
    pub actions: HashMap<u32, crate::gui::SlotAction>,
}

/// Thread-safe shared runtime state for `radarnav`.
#[derive(Debug)]
pub struct RadarRuntime {
    /// Effective config directory (sibling `../RadarNavigator` when present).
    pub config_dir: PathBuf,
    /// Hot-reloadable `config.yml`.
    pub config: RwLock<Arc<RadarConfig>>,
    /// Hot-reloadable `lang.yml`.
    pub lang: RwLock<Arc<LangConfig>>,
    /// Legacy `playerdata.yml` store kept synchronized on save.
    pub playerdata: RwLock<PlayerDataStore>,
    /// Per-player live state keyed by `Uuid::to_u128()`.
    pub states: DashMap<u128, PlayerRadarState>,
    /// Cached world handles `(index, generation) -> Bukkit world name`.
    world_name_cache: DashMap<(u32, u32), String>,
    /// Active BossBar handles keyed by `Uuid::to_u128()`.
    pub bossbars: DashMap<u128, Mutex<BossBar>>,
    /// Active Chest GUI sessions.
    pub menus: OpenMenuTracker<RadarMenuSession>,
}

impl RadarRuntime {
    /// Initializes runtime loading `config.yml`, `lang.yml`, and `playerdata.yml`.
    #[must_use]
    pub fn new(data_dir: PathBuf) -> Self {
        let config_dir = resolve_config_dir(&data_dir);
        let config = Arc::new(RadarConfig::load_from_dir(&config_dir));
        let lang = Arc::new(LangConfig::load_from_dir(&config_dir));
        let playerdata = PlayerDataStore::load_from_dir(&config_dir);
        Self {
            config_dir,
            config: RwLock::new(config),
            lang: RwLock::new(lang),
            playerdata: RwLock::new(playerdata),
            states: DashMap::new(),
            world_name_cache: DashMap::new(),
            bossbars: DashMap::new(),
            menus: OpenMenuTracker::new(),
        }
    }

    /// Snapshot of current config.
    #[must_use]
    pub fn config(&self) -> Arc<RadarConfig> {
        Arc::clone(&self.config.read())
    }

    /// Snapshot of current lang.
    #[must_use]
    pub fn lang(&self) -> Arc<LangConfig> {
        Arc::clone(&self.lang.read())
    }

    /// Reloads `config.yml`, `lang.yml`, and `playerdata.yml` from disk.
    pub fn reload(&self) {
        let cfg = Arc::new(RadarConfig::load_from_dir(&self.config_dir));
        let lang = Arc::new(LangConfig::load_from_dir(&self.config_dir));
        let pd = PlayerDataStore::load_from_dir(&self.config_dir);
        *self.config.write() = cfg;
        *self.lang.write() = lang;
        *self.playerdata.write() = pd;
        self.invalidate_all_perms();
        self.world_name_cache.clear();
    }

    /// Invalidates cached permissions for one player.
    pub fn invalidate_perms(&self, uuid: Uuid) {
        if let Some(mut st) = self.states.get_mut(&uuid.to_u128()) {
            st.cached_perms = None;
        }
    }

    /// Invalidates cached permissions for all loaded players.
    pub fn invalidate_all_perms(&self) {
        for mut entry in self.states.iter_mut() {
            entry.cached_perms = None;
        }
    }

    /// Returns `true` if any online player is actively tracking another player.
    #[must_use]
    pub fn any_player_targets(&self) -> bool {
        self.states.iter().any(|e| e.value().has_player_targets())
    }

    /// Cached Bukkit world name lookup.
    #[must_use]
    pub fn cached_world_name(&self, handle: WorldHandle) -> String {
        let key = (handle.index, handle.generation);
        if let Some(cached) = self.world_name_cache.get(&key) {
            return cached.clone();
        }
        let name = resolve_world_name(handle);
        self.world_name_cache.insert(key, name.clone());
        name
    }

    /// Mutates config atomically and persists to disk.
    pub fn mutate_config(&self, f: impl FnOnce(&mut RadarConfig)) -> std::io::Result<()> {
        let mut next = (*self.config()).clone();
        f(&mut next);
        next.save_to_dir(&self.config_dir)?;
        *self.config.write() = Arc::new(next);
        self.invalidate_all_perms();
        Ok(())
    }

    /// Loads or initializes a player's state from `userdata/<uuid>.yml` / `playerdata.yml`.
    pub fn ensure_player_loaded(&self, uuid: Uuid) {
        let key = uuid.to_u128();
        if self.states.contains_key(&key) {
            return;
        }
        let uuid_str = abi_uuid_string(uuid);
        let cfg = self.config();
        let data = UserData::load_from_dir(&self.config_dir, &uuid_str).unwrap_or_else(|| {
            let mut fresh = UserData {
                energy_seconds: cfg.energy.max_seconds,
                personal_display_mode: cfg.display_mode.clone(),
                ..UserData::default()
            };
            if let Some(legacy_e) = self.playerdata.read().get_energy(&uuid_str) {
                fresh.energy_seconds = legacy_e;
            }
            fresh
        });
        self.states.insert(key, PlayerRadarState::from_data(data));
    }

    /// Saves a single player's `userdata/<uuid>.yml` and updates `playerdata.yml`.
    pub fn save_player(&self, uuid: Uuid) {
        let key = uuid.to_u128();
        let uuid_str = abi_uuid_string(uuid);
        let snapshot = if let Some(mut entry) = self.states.get_mut(&key) {
            entry.dirty = false;
            Some(entry.data.clone())
        } else {
            None
        };
        if let Some(data) = snapshot {
            let _ = data.save_to_dir(&self.config_dir, &uuid_str);
            self.playerdata
                .write()
                .set_energy(uuid_str, data.energy_seconds);
        }
    }

    /// Saves all dirty player records and flushes `playerdata.yml`.
    pub fn save_all_dirty(&self) {
        let mut any = false;
        let dirty_keys: Vec<u128> = self
            .states
            .iter()
            .filter(|e| e.value().dirty)
            .map(|e| *e.key())
            .collect();
        for key in dirty_keys {
            self.save_player(Uuid::from_u128(key));
            any = true;
        }
        if any {
            let _ = self.playerdata.read().save_to_dir(&self.config_dir);
        }
    }

    /// Removes per-player caches and hides their BossBar on disconnect.
    pub fn on_player_leave(&self, uuid: Uuid) {
        let was_dirty = self.states.get(&uuid.to_u128()).is_some_and(|s| s.dirty);
        if was_dirty {
            self.save_player(uuid);
            if let Err(e) = self.playerdata.read().save_to_dir(&self.config_dir) {
                soulshale_plugin::warn!("radarnav: failed to save playerdata.yml on leave: {e}");
            }
        }
        let key = uuid.to_u128();
        self.states.remove(&key);
        self.menus.close(uuid);
        if let Some((_, bar_mutex)) = self.bossbars.remove(&key) {
            let _ = bar_mutex.lock().hide(&[uuid]);
        }
    }

    /// Resolves effective permissions for an online player (TTL-cached and event-invalidated).
    #[must_use]
    pub fn player_perms(&self, player: &Player) -> ResolvedPermissions {
        let key = player.uuid().to_u128();
        let now = Instant::now();
        if let Some(st) = self.states.get(&key)
            && let Some((ref perms, ref at)) = st.cached_perms
            && now.duration_since(*at) < PERM_CACHE_TTL
        {
            return perms.clone();
        }
        let cfg = self.config();
        let is_admin = player.has_permission(PERM_ADMIN).unwrap_or(false);
        let perms = resolve_permissions(&cfg, is_admin, |node| {
            player.has_permission(node).unwrap_or(false)
        });
        if let Some(mut st) = self.states.get_mut(&key) {
            st.cached_perms = Some((perms.clone(), now));
        }
        perms
    }

    /// Checks whether a player is holding a qualifying radar item on the owner context.
    #[must_use]
    pub fn is_holding_radar_ctx(&self, ctx: &Ctx<'_>, uuid: Uuid) -> bool {
        let cfg = self.config();
        if !cfg.item_detection.require_item {
            return true;
        }
        let pm = ctx.player(uuid);
        let check = |item: soulshale_plugin::Result<soulshale_plugin::ItemStack>| -> bool {
            let Ok(it) = item else {
                return false;
            };
            let key = it.kind().ok().and_then(|k| k.name().ok());
            let name = it.component("minecraft:custom_name").ok();
            is_radar_item(
                true,
                key.as_deref(),
                name.as_deref(),
                &cfg.item_detection.name_keywords,
            )
        };
        if check(pm.slot("weapon.mainhand")) {
            return true;
        }
        if cfg.item_detection.check_offhand {
            return check(pm.slot("weapon.offhand"));
        }
        false
    }

    /// Plays a configured sound cue if the player has audio cues enabled.
    pub fn play_sound(&self, player: &Player, spec_str: &str) {
        let enabled = self
            .states
            .get(&player.uuid().to_u128())
            .is_none_or(|s| s.data.sound_enabled);
        if !enabled {
            return;
        }
        if let Some(spec) = SoundSpec::parse(spec_str)
            && let Ok(pos) = player.position()
        {
            let _ = player.sound(
                &spec.key,
                sound_source::PLAYER,
                pos.pos,
                spec.volume,
                spec.pitch,
            );
        }
    }

    /// Sends a legacy-formatted message to a player.
    pub fn send_legacy(&self, player: &Player, msg: &str) {
        let _ = player.send(Text::legacy(msg));
    }

    /// Executes a Vault economy fuel purchase for the given player and package index.
    pub fn purchase_fuel(&self, player: &Player, pkg_index: usize) -> PurchaseOutcome {
        let cfg = self.config();
        if !cfg.energy.shop.enabled {
            return PurchaseOutcome::Disabled;
        }
        let Some(pkg) = cfg.energy.shop.packages.get(pkg_index).cloned() else {
            return PurchaseOutcome::InvalidPackage;
        };
        if !pkg.price.is_finite()
            || pkg.price <= 0.0
            || !pkg.seconds.is_finite()
            || pkg.seconds <= 0.0
        {
            return PurchaseOutcome::InvalidPackage;
        }
        self.ensure_player_loaded(player.uuid());
        let perms = self.player_perms(player);
        let max_e = perms.max_energy_seconds;
        let current = self
            .states
            .get(&player.uuid().to_u128())
            .map_or(0.0, |s| s.data.energy_seconds);
        if current >= max_e - 0.01 {
            return PurchaseOutcome::AlreadyFull;
        }

        let balance = match Economy::balance(player.uuid(), "") {
            Ok(b) => b,
            Err(e) => return PurchaseOutcome::EconomyError(e.to_string()),
        };
        if !balance.is_finite() || balance < pkg.price {
            return PurchaseOutcome::InsufficientFunds {
                price: pkg.price,
                balance,
            };
        }
        match Economy::withdraw(player.uuid(), "", pkg.price) {
            Ok(out) if out.is_done() => {
                let new_balance =
                    Economy::balance(player.uuid(), "").unwrap_or(balance - pkg.price);
                let mut added = 0.0;
                if let Some(mut st) = self.states.get_mut(&player.uuid().to_u128()) {
                    let next = (st.data.energy_seconds + pkg.seconds).min(max_e);
                    added = next - st.data.energy_seconds;
                    st.data.energy_seconds = next;
                    if st.data.energy_seconds > 0.0 {
                        st.data.depleted = false;
                    }
                    st.low_warn_timer = 0;
                    st.dirty = true;
                }
                self.save_player(player.uuid());
                PurchaseOutcome::Success {
                    package_name: pkg.name,
                    seconds_added: added,
                    balance: new_balance,
                }
            }
            Ok(_) => PurchaseOutcome::InsufficientFunds {
                price: pkg.price,
                balance,
            },
            Err(e) => PurchaseOutcome::EconomyError(e.to_string()),
        }
    }

    /// Recharges all online players to 100% capacity.
    pub fn recharge_all_online(&self) -> usize {
        let mut count = 0usize;
        if let Ok(players) = Player::online() {
            for p in players {
                self.ensure_player_loaded(p.uuid());
                let max_e = self.player_perms(&p).max_energy_seconds;
                if let Some(mut st) = self.states.get_mut(&p.uuid().to_u128()) {
                    st.data.energy_seconds = max_e;
                    st.data.depleted = false;
                    st.low_warn_timer = 0;
                    st.dirty = true;
                    count += 1;
                }
                self.save_player(p.uuid());
            }
        }
        count
    }

    /// Records a player's death coordinates into `userdata/<uuid>.yml`.
    pub fn record_death(&self, player: &Player) {
        self.ensure_player_loaded(player.uuid());
        let Ok(pos) = player.position() else {
            return;
        };
        let world_name = resolve_world_name(pos.world);
        let loc = SavedLocation::new(world_name, pos.pos.x, pos.pos.y, pos.pos.z);
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
        if let Some(mut st) = self.states.get_mut(&player.uuid().to_u128()) {
            st.data.last_death_loc = Some(loc.encode());
            st.data.last_death_time = Some(now_ms);
            st.dirty = true;
        }
        self.save_player(player.uuid());

        let lang = self.lang();
        let x = format!("{:.0}", loc.x);
        let y = format!("{:.0}", loc.y);
        let z = format!("{:.0}", loc.z);
        let notice = lang.format(
            "death.saved-notice",
            "&e[Radar] &f💀 Đã ghi nhớ nơi bạn tử vong: &c{x}, {y}, {z}",
            &[("x", &x), ("y", &y), ("z", &z)],
        );
        self.send_legacy(player, &notice);
    }

    /// Updates HUD (BossBar / ActionBar / BOTH) for a single player and refreshes placeholder cache.
    pub fn update_player_hud(
        &self,
        player: &Player,
        online_map: &BTreeMap<String, OnlinePlayerInfo>,
    ) {
        let uuid = player.uuid();
        let key = uuid.to_u128();
        self.ensure_player_loaded(uuid);

        let cfg = self.config();
        // Fast exit for idle players when `require-item` is enabled and no targets are active:
        // avoid `position()`, `resolve_world_name()`, and `player_perms()`.
        let has_targets = self
            .states
            .get(&key)
            .is_some_and(|s| s.has_any_targets());
        if cfg.item_detection.require_item && !has_targets {
            let need_hide = self
                .states
                .get_mut(&key)
                .is_some_and(|mut s| {
                    if s.last_hud.as_ref().is_some_and(|h| h.visible) {
                        s.last_hud = Some(HudCache {
                            visible: false,
                            mode: cfg.parsed_display_mode(),
                            text: String::new(),
                            progress_bits: 0,
                            color: BarColor::Green,
                        });
                        true
                    } else {
                        false
                    }
                });
            if need_hide && let Some(bar_mutex) = self.bossbars.get(&key) {
                let _ = bar_mutex.lock().hide(&[uuid]);
            }
            return;
        }

        let Ok(pos) = player.position() else {
            return;
        };
        let viewer_world = self.cached_world_name(pos.world);
        let lang = self.lang();
        let perms = self.player_perms(player);
        // When on a global tick without owner access, treat item-requirement as satisfied if
        // the player already has active targets or `require-item` is disabled.
        let is_holding = !cfg.item_detection.require_item || has_targets;

        let (mode, hud_text, energy, max_energy, should_show) = {
            let Some(mut st) = self.states.get_mut(&key) else {
                return;
            };
            let mode = st.effective_display_mode(cfg.parsed_display_mode());
            let energy = st.data.energy_seconds;
            let max_energy = perms.max_energy_seconds;
            let (em, es) = format_energy_mm_ss(energy);
            let pct = energy_percent(energy, max_energy);
            let compass = compass_bar_360(f64::from(pos.yaw));
            st.last_compass_bar.clone_from(&compass);

            if !is_holding && !st.has_any_targets() {
                (mode, String::new(), energy, max_energy, false)
            } else if st.data.depleted {
                let line = render_hud_line(
                    &cfg.actionbar.depleted,
                    energy,
                    max_energy,
                    "",
                    0.0,
                    0.0,
                    0.0,
                    perms.scan_radius,
                    &cfg.actionbar.distance_color,
                    &cfg.direction,
                    &lang,
                );
                (mode, line, energy, max_energy, true)
            } else if !st.has_any_targets() {
                if energy < max_energy - 0.1 && is_holding {
                    let line = render_hud_line(
                        &cfg.actionbar.charging,
                        energy,
                        max_energy,
                        "",
                        0.0,
                        0.0,
                        0.0,
                        perms.scan_radius,
                        &cfg.actionbar.distance_color,
                        &cfg.direction,
                        &lang,
                    );
                    (mode, line, energy, max_energy, true)
                } else {
                    (mode, compass, energy, max_energy, is_holding)
                }
            } else {
                let mut chosen: Option<(String, String, SavedLocation, bool, bool)> = None;

                if let Some(custom) = &st.custom_target {
                    chosen = Some((
                        custom.label.clone(),
                        custom.kind.clone(),
                        custom.location.clone(),
                        false,
                        true,
                    ));
                }

                if chosen.is_none()
                    && let Some(find_u) = st.find_target_uuid
                {
                    let fstr = abi_uuid_string(find_u);
                    if let Some(info) = online_map.get(&fstr)
                        && stealth::can_see(uuid, info.uuid)
                    {
                        chosen = Some((
                            info.name.clone(),
                            "player".to_owned(),
                            info.location.clone(),
                            true,
                            true,
                        ));
                    }
                }

                if chosen.is_none() && !st.data.target_player_uuids.is_empty() {
                    let focused = st.data.focused_target.as_deref();
                    let pick = st
                        .data
                        .target_player_uuids
                        .iter()
                        .find(|u| focused == Some(u.as_str()))
                        .or_else(|| st.data.target_player_uuids.first());
                    if let Some(t_uuid_str) = pick
                        && let Some(info) = online_map.get(t_uuid_str)
                        && stealth::can_see(uuid, info.uuid)
                    {
                        chosen = Some((
                            info.name.clone(),
                            "player".to_owned(),
                            info.location.clone(),
                            true,
                            focused == Some(t_uuid_str.as_str()),
                        ));
                    }
                }

                if chosen.is_none() && st.has_ore_targets() {
                    let focused = st.data.focused_target.as_deref();
                    let vein = st
                        .cached_veins
                        .iter()
                        .find(|v| focused == Some(v.ore_id.as_str()))
                        .or_else(|| st.cached_veins.first());
                    if let Some(v) = vein {
                        let name = lang.ore_name(&v.ore_id);
                        chosen = Some((
                            name,
                            "ore".to_owned(),
                            SavedLocation::new(viewer_world.clone(), v.x, v.y, v.z),
                            false,
                            focused == Some(v.ore_id.as_str()),
                        ));
                    }
                }

                if let Some((label, _kind, loc, is_player, is_locked)) = chosen {
                    if loc.world != viewer_world {
                        let scaled = nether_scaled_pos(&loc.world, &viewer_world, loc.x, loc.z);
                        let line = if let Some((sx, sz)) = scaled {
                            let rel = relative_yaw(
                                pos.pos.x,
                                pos.pos.z,
                                f64::from(pos.yaw),
                                sx,
                                sz,
                            );
                            let dist =
                                ((sx - pos.pos.x).powi(2) + (sz - pos.pos.z).powi(2)).sqrt();
                            let base = render_hud_line(
                                &cfg.actionbar.other_world,
                                energy,
                                max_energy,
                                &label,
                                dist,
                                0.0,
                                rel,
                                perms.scan_radius,
                                &cfg.actionbar.distance_color,
                                &cfg.direction,
                                &lang,
                            );
                            let dir = direction_icon(rel, &cfg.direction);
                            format!("{base} &7({sx:.0}, {sz:.0}) [{dir}&7]")
                        } else {
                            render_hud_line(
                                &cfg.actionbar.other_world,
                                energy,
                                max_energy,
                                &label,
                                0.0,
                                0.0,
                                0.0,
                                perms.scan_radius,
                                &cfg.actionbar.distance_color,
                                &cfg.direction,
                                &lang,
                            )
                        };
                        st.last_target_name = label;
                        st.last_target_distance = "?".to_owned();
                        st.last_target_ydiff = loc.world;
                        st.last_target_direction = "—".to_owned();
                        (mode, line, energy, max_energy, true)
                    } else {
                        let dist = loc.distance_to(pos.pos.x, pos.pos.y, pos.pos.z);
                        let dy = loc.y - pos.pos.y;
                        let rel = relative_yaw(
                            pos.pos.x,
                            pos.pos.z,
                            f64::from(pos.yaw),
                            loc.x,
                            loc.z,
                        );
                        let template = if is_player {
                            &cfg.actionbar.player_found
                        } else if is_locked {
                            &cfg.actionbar.ore_locked
                        } else {
                            &cfg.actionbar.ore_found
                        };
                        let mut line = render_hud_line(
                            template,
                            energy,
                            max_energy,
                            &label,
                            dist,
                            dy,
                            rel,
                            perms.scan_radius,
                            &cfg.actionbar.distance_color,
                            &cfg.direction,
                            &lang,
                        );
                        if !st.data.depleted {
                            line.push_str(&format!(" &e⚡ {em}:{es} &7[&e{pct}%&7]"));
                        }
                        st.last_target_name = label;
                        st.last_target_distance = format!("{dist:.1}");
                        st.last_target_ydiff = lang.y_diff(dy);
                        st.last_target_direction = direction_icon(rel, &cfg.direction).to_owned();
                        (mode, line, energy, max_energy, true)
                    }
                } else {
                    let line = render_hud_line(
                        &cfg.actionbar.scanning,
                        energy,
                        max_energy,
                        "",
                        0.0,
                        0.0,
                        0.0,
                        perms.scan_radius,
                        &cfg.actionbar.distance_color,
                        &cfg.direction,
                        &lang,
                    );
                    (mode, line, energy, max_energy, true)
                }
            }
        };

        if !should_show {
            let changed = self.states.get_mut(&key).is_none_or(|mut s| {
                let diff = s.last_hud.as_ref().is_some_and(|h| h.visible);
                if diff {
                    s.last_hud = Some(HudCache {
                        visible: false,
                        mode,
                        text: String::new(),
                        progress_bits: 0,
                        color: BarColor::Green,
                    });
                }
                diff
            });
            if changed && let Some(bar_mutex) = self.bossbars.get(&key) {
                let _ = bar_mutex.lock().hide(&[uuid]);
            }
            return;
        }

        let progress = if max_energy > 0.0 {
            (energy / max_energy).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let color = match bossbar_color_tier(energy, max_energy) {
            "RED" => BarColor::Red,
            "YELLOW" => BarColor::Yellow,
            _ => BarColor::Green,
        };
        let next_cache = HudCache {
            visible: true,
            mode,
            text: hud_text.clone(),
            progress_bits: progress.to_bits(),
            color,
        };
        let changed = self.states.get_mut(&key).is_none_or(|mut s| {
            if s.last_hud.as_ref() == Some(&next_cache) {
                false
            } else {
                s.last_hud = Some(next_cache);
                true
            }
        });
        if !changed {
            return;
        }

        let want_bossbar = matches!(mode, DisplayMode::BossBar | DisplayMode::Both);
        let want_actionbar = matches!(mode, DisplayMode::ActionBar | DisplayMode::Both);

        if want_actionbar {
            let _ = player.action_bar(Text::legacy(&hud_text));
        }

        if want_bossbar {
            let title = Text::legacy(&hud_text);
            if let Some(bar_mutex) = self.bossbars.get(&key) {
                let mut bar = bar_mutex.lock();
                let _ = bar.set_name(title);
                let _ = bar.set_progress(progress);
                let _ = bar.set_color(color);
                let _ = bar.show(&[uuid]);
            } else if let Ok(bar) = BossBar::new(title, progress, color, BarStyle::Progress) {
                let _ = bar.show(&[uuid]);
                self.bossbars.insert(key, Mutex::new(bar));
            }
        } else if let Some(bar_mutex) = self.bossbars.get(&key) {
            let _ = bar_mutex.lock().hide(&[uuid]);
        }
    }

    /// Resolves a `%radar_<key>%` placeholder for the given player UUID.
    #[must_use]
    pub fn resolve_placeholder(&self, player: Uuid, key: &str) -> Option<String> {
        let st = self.states.get(&player.to_u128())?;
        let cfg = self.config();
        let max_e = cfg.energy.max_seconds;
        let (em, es) = format_energy_mm_ss(st.data.energy_seconds);
        let pct = energy_percent(st.data.energy_seconds, max_e);
        match key.to_ascii_lowercase().as_str() {
            "energy_seconds" => Some(format!("{:.0}", st.data.energy_seconds)),
            "energy_formatted" => Some(format!("{em}:{es}")),
            "energy_pct" => Some(format!("{pct}%")),
            "compass_bar" => Some(st.last_compass_bar.clone()),
            "target_name" => Some(st.last_target_name.clone()),
            "target_distance" => Some(st.last_target_distance.clone()),
            "target_ydiff" => Some(st.last_target_ydiff.clone()),
            "target_direction" => Some(st.last_target_direction.clone()),
            _ => None,
        }
    }

    /// Collects the set of all active ore block IDs currently requested by online players.
    #[must_use]
    pub fn all_active_ore_ids(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for entry in self.states.iter() {
            for id in &entry.value().data.active_ore_ids {
                out.insert(id.clone());
            }
        }
        out
    }
}

/// Snapshot of an online player for cross-player tracking & stealth checks.
#[derive(Clone, Debug)]
pub struct OnlinePlayerInfo {
    /// Player UUID.
    pub uuid: Uuid,
    /// Player username.
    pub name: String,
    /// Current world & coordinates.
    pub location: SavedLocation,
}

/// Resolves a Bukkit-compatible world name from a [`WorldHandle`].
#[must_use]
pub fn resolve_world_name(handle: WorldHandle) -> String {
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

/// Collects online players mapped by lowercase hyphenated UUID string (reusing cached world names).
#[must_use]
pub fn collect_online_players(rt: &RadarRuntime) -> BTreeMap<String, OnlinePlayerInfo> {
    let mut map = BTreeMap::new();
    let Ok(players) = Player::online() else {
        return map;
    };
    for p in players {
        let Ok(name) = p.name() else {
            continue;
        };
        let Ok(pos) = p.position() else {
            continue;
        };
        let world_name = rt.cached_world_name(pos.world);
        map.insert(
            abi_uuid_string(p.uuid()),
            OnlinePlayerInfo {
                uuid: p.uuid(),
                name,
                location: SavedLocation::new(world_name, pos.pos.x, pos.pos.y, pos.pos.z),
            },
        );
    }
    map
}
