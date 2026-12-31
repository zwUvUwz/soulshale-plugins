//! Concurrent PvP combat engine:
//! - Combat tagging (both attacker & victim), countdown, actionbar formatting, expiry notifications
//! - PvP toggle with cooldown & per-world `pvp` / `forcepvp` (`ON` / `OFF` / `NONE`) rules
//! - Newbie protection with persistent `newbie_timeleft` tracking and `/newbie disable`
//! - Kill/death/killstreak tracking, KDR calculation, and sliding-window anti-kill-abuse detection
//! - Combat-log punishment & `combatlogs.log` appending

use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use dashmap::DashMap;
use parking_lot::RwLock;
use soulshale_plugin::abi::Uuid;

use crate::config::{
    LoadedConfig, Messages, PluginHooksConfig, PvpConfig, format_duration_secs, load_from_disk,
};
use crate::storage::{ForcePvp, PvpStore, UserRow, WorldRow, parse_uuid, resolve_db_path, uuid_to_dashed};

/// Current epoch timestamp in milliseconds.
#[must_use]
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// Active combat tag entry for a player.
#[derive(Clone, Debug)]
pub struct CombatTag {
    /// Tagged player's username.
    pub player_name: String,
    /// Opponent player UUID (`Uuid::NIL` if untargeted/admin tag).
    pub opponent: Uuid,
    /// Opponent player username.
    pub opponent_name: String,
    /// Epoch timestamp in milliseconds when the tag expires.
    pub expires_at_ms: i64,
    /// Whether the player had flight enabled before entering combat (for restore).
    pub restore_fly: bool,
}

impl CombatTag {
    /// Remaining combat tag duration in milliseconds (`0` if expired).
    #[must_use]
    pub fn remaining_ms(&self, now_ms: i64) -> i64 {
        (self.expires_at_ms - now_ms).max(0)
    }

    /// Remaining combat tag duration in whole seconds (ceiling while active).
    #[must_use]
    pub fn remaining_secs(&self, now_ms: i64) -> u64 {
        let rem = self.remaining_ms(now_ms);
        if rem <= 0 {
            0
        } else {
            u64::try_from((rem + 999) / 1000).unwrap_or(0)
        }
    }
}

/// Cached per-player PvP profile loaded from `pmr_users`.
#[derive(Clone, Debug)]
pub struct PlayerProfile {
    /// Soulshale UUID.
    pub uuid: Uuid,
    /// Backing `pmr_users` row.
    pub row: UserRow,
    /// Whether the player is currently online.
    pub online: bool,
    /// Active world name.
    pub world_name: String,
    /// Current session killstreak.
    pub killstreak: u32,
    /// Timestamp (ms) when the player joined (used to compute elapsed newbie time).
    pub session_start_ms: i64,
    /// Whether the player currently has `/pvpoverride` enabled.
    pub override_enabled: bool,
    /// Epoch ms until respawn protection expires (`0` = none).
    pub respawn_protected_until_ms: i64,
    /// Epoch ms until teleport protection expires (`0` = none).
    pub teleport_protected_until_ms: i64,
    /// Optional IP string for IP-based kill-abuse checks.
    pub ip: Option<String>,
}

impl PlayerProfile {
    /// Computes the remaining newbie protection time in milliseconds at `now_ms`.
    #[must_use]
    pub fn newbie_remaining_ms(&self, now_ms: i64) -> i64 {
        if !self.row.newbie || self.row.newbie_timeleft <= 0 {
            return 0;
        }
        if !self.online {
            return self.row.newbie_timeleft.max(0);
        }
        let elapsed = (now_ms - self.session_start_ms).max(0);
        (self.row.newbie_timeleft - elapsed).max(0)
    }

    /// Returns `true` if newbie protection is currently active at `now_ms`.
    #[must_use]
    pub fn is_newbie(&self, now_ms: i64) -> bool {
        self.newbie_remaining_ms(now_ms) > 0
    }

    /// Consumes elapsed online time into `row.newbie_timeleft` and resets `session_start_ms`.
    pub fn sync_newbie_timer(&mut self, now_ms: i64) {
        if self.row.newbie && self.online {
            let rem = self.newbie_remaining_ms(now_ms);
            self.row.newbie_timeleft = rem;
            if rem <= 0 {
                self.row.newbie = false;
            }
            self.session_start_ms = now_ms;
        }
    }

    /// Kills-to-deaths ratio (`kills` if `deaths == 0`).
    #[must_use]
    pub fn kdr(&self) -> f64 {
        if self.row.deaths == 0 {
            f64::from(self.row.kills)
        } else {
            f64::from(self.row.kills) / f64::from(self.row.deaths)
        }
    }
}

/// Reason a PvP attack was denied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttackDenyReason {
    /// PvP is disabled globally via `/pvpglobal off`.
    GlobalDisabled,
    /// PvP is disabled globally in this world (`pmr_worlds.pvp = 0` or `forcepvp = OFF`).
    WorldDisabled,
    /// Attacker has newbie protection.
    AttackerNewbie,
    /// Victim has newbie protection.
    VictimNewbie,
    /// Attacker has `/pvp off`.
    AttackerPvpOff,
    /// Victim has `/pvp off`.
    VictimPvpOff,
    /// Victim is under respawn protection.
    VictimRespawnProtected,
    /// Victim is under teleport protection.
    VictimTeleportProtected,
    /// Duel mode blocks third-party interference.
    DuelModeThirdParty,
}

/// Result of attempting to toggle PvP for a player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToggleOutcome {
    /// PvP status was changed to the given state.
    Changed(bool),
    /// Player already had the requested PvP state.
    Already(bool),
    /// Blocked by toggle cooldown (`remaining_secs`).
    Cooldown(u64),
    /// World forces PvP ON (`forcepvp = ON`).
    WorldForceOn,
    /// World forces PvP OFF (`forcepvp = OFF` or `pvp = 0`).
    WorldForceOff,
}

/// Result of recording a kill in the anti-kill-abuse detector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KillAbuseVerdict {
    /// Within allowed limits.
    Clean,
    /// One kill away from triggering punishment (`Warn Before`).
    Warn,
    /// Exceeded `Max Kills` within `Time Limit`.
    Punish,
}

/// Result of recording a PvP kill/death.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KillRecord {
    /// Updated killer kills count.
    pub killer_kills: u32,
    /// Updated killer session killstreak.
    pub killer_streak: u32,
    /// Updated victim deaths count.
    pub victim_deaths: u32,
    /// Anti-kill-abuse verdict for this kill.
    pub abuse: KillAbuseVerdict,
}

/// Result of processing a player logout while potentially combat-tagged.
#[derive(Clone, Debug)]
pub struct CombatLogEvent {
    /// Player UUID.
    pub player: Uuid,
    /// Player username.
    pub player_name: String,
    /// Opponent username at logout.
    pub opponent_name: String,
    /// Remaining tag seconds at logout.
    pub remaining_secs: u64,
    /// Whether the player should be punished/killed on logout.
    pub punish: bool,
}

/// Thread-safe concurrent PvP engine backing commands, events, placeholders, and C-ABI service.
#[derive(Debug)]
pub struct PvpEngine {
    data_dir: PathBuf,
    config_dir: RwLock<PathBuf>,
    config: RwLock<PvpConfig>,
    messages: RwLock<Messages>,
    hooks: RwLock<PluginHooksConfig>,
    store: Arc<PvpStore>,
    profiles: DashMap<u128, PlayerProfile>,
    tags: DashMap<u128, CombatTag>,
    worlds: DashMap<String, WorldRow>,
    kill_history: DashMap<(u128, u128), VecDeque<i64>>,
    ip_kill_history: DashMap<(u128, String), VecDeque<i64>>,
    last_tick_ms: std::sync::atomic::AtomicI64,
    global_pvp: std::sync::atomic::AtomicBool,
    load_warnings: RwLock<Vec<String>>,
}

impl PvpEngine {
    /// Initializes the engine from disk, preferring sibling `../PvPManager/` config and DB.
    pub fn new(data_dir: PathBuf) -> soulshale_plugin::Result<Self> {
        let loaded = load_from_disk(&data_dir);
        let db_path = resolve_db_path(&data_dir);
        let mut warnings = loaded.warnings;
        let store = match PvpStore::open(&db_path) {
            Ok(s) => s,
            Err(err) => {
                warnings.push(format!(
                    "failed to open SQLite WAL {}: {err} (falling back to in-memory)",
                    db_path.display()
                ));
                PvpStore::open_in_memory().map_err(|mem_err| {
                    soulshale_plugin::Error::new(
                        soulshale_plugin::ErrorCode::Other,
                        format!("failed to open pvpcontrol SQLite store: {mem_err}"),
                    )
                })?
            }
        };
        Ok(Self::from_parts(
            data_dir,
            loaded.config_dir,
            loaded.config,
            loaded.messages,
            loaded.hooks,
            store,
            warnings,
        ))
    }

    /// Constructs an engine from explicit parts (ideal for deterministic unit tests).
    #[must_use]
    pub fn from_parts(
        data_dir: PathBuf,
        config_dir: PathBuf,
        config: PvpConfig,
        messages: Messages,
        hooks: PluginHooksConfig,
        store: PvpStore,
        mut warnings: Vec<String>,
    ) -> Self {
        let worlds = DashMap::new();
        match store.list_worlds() {
            Ok(rows) => {
                for row in rows {
                    worlds.insert(row.name.to_ascii_lowercase(), row);
                }
            }
            Err(err) => {
                warnings.push(format!("failed to load pmr_worlds: {err}"));
            }
        }
        let initial_global = config.global_pvp_enabled;
        Self {
            data_dir,
            config_dir: RwLock::new(config_dir),
            config: RwLock::new(config),
            messages: RwLock::new(messages),
            hooks: RwLock::new(hooks),
            store: Arc::new(store),
            profiles: DashMap::new(),
            tags: DashMap::new(),
            worlds,
            kill_history: DashMap::new(),
            ip_kill_history: DashMap::new(),
            last_tick_ms: std::sync::atomic::AtomicI64::new(0),
            global_pvp: std::sync::atomic::AtomicBool::new(initial_global),
            load_warnings: RwLock::new(warnings),
        }
    }

    /// Returns a cloned snapshot of the active [`PvpConfig`].
    #[must_use]
    pub fn config(&self) -> PvpConfig {
        self.config.read().clone()
    }

    /// Returns a cloned snapshot of the active [`Messages`].
    #[must_use]
    pub fn messages(&self) -> Messages {
        self.messages.read().clone()
    }

    /// Returns a cloned snapshot of the active [`PluginHooksConfig`].
    #[must_use]
    pub fn hooks(&self) -> PluginHooksConfig {
        self.hooks.read().clone()
    }

    /// Returns the active configuration directory.
    #[must_use]
    pub fn config_dir(&self) -> PathBuf {
        self.config_dir.read().clone()
    }

    /// Returns non-fatal warnings encountered during load/reload.
    #[must_use]
    pub fn warnings(&self) -> Vec<String> {
        self.load_warnings.read().clone()
    }

    /// Shared reference to the SQLite WAL store.
    #[must_use]
    pub fn store(&self) -> &Arc<PvpStore> {
        &self.store
    }

    /// Hot-reloads `config.yml`, `messages.properties`, `plugin-hooks.yml`, and `pmr_worlds`.
    pub fn reload(&self) -> LoadedConfig {
        let loaded = load_from_disk(&self.data_dir);
        *self.config_dir.write() = loaded.config_dir.clone();
        *self.config.write() = loaded.config.clone();
        *self.messages.write() = loaded.messages.clone();
        *self.hooks.write() = loaded.hooks.clone();
        let mut warnings = loaded.warnings.clone();
        match self.store.list_worlds() {
            Ok(rows) => {
                self.worlds.clear();
                for row in rows {
                    self.worlds.insert(row.name.to_ascii_lowercase(), row);
                }
            }
            Err(err) => warnings.push(format!("failed to reload pmr_worlds: {err}")),
        }
        *self.load_warnings.write() = warnings;
        loaded
    }

    fn persist_user(&self, row: &UserRow) {
        if let Err(err) = self.store.upsert_user(row) {
            soulshale_plugin::warn!(
                "pvpcontrol: failed to persist user {} ({}): {err}",
                row.name,
                row.uuid
            );
        }
    }

    fn persist_world(&self, row: &WorldRow) {
        if let Err(err) = self.store.upsert_world(row) {
            soulshale_plugin::warn!(
                "pvpcontrol: failed to persist world {}: {err}",
                row.name
            );
        }
    }

    /// Handles player join: loads or initializes `pmr_users` row and returns `(is_new_newbie, remaining_ms)`.
    pub fn on_player_join(
        &self,
        uuid: Uuid,
        name: &str,
        world_name: &str,
        now_ms: i64,
    ) -> (bool, i64) {
        let cfg = self.config();
        let uuid_str = uuid_to_dashed(uuid);
        let (row, is_new) = match self.store.get_user(&uuid_str) {
            Ok(Some(mut existing)) => {
                existing.name = name.to_owned();
                existing.displayname = name.to_owned();
                existing.last_seen = now_ms;
                (existing, false)
            }
            _ => {
                let nb_ms = if cfg.newbie_enabled {
                    i64::try_from(cfg.newbie_time_secs.saturating_mul(1000)).unwrap_or(0)
                } else {
                    0
                };
                let created = UserRow::new_player(
                    uuid,
                    name,
                    cfg.default_pvp,
                    cfg.newbie_enabled && nb_ms > 0,
                    nb_ms,
                    now_ms,
                );
                (created, true)
            }
        };
        self.persist_user(&row);
        let rem_ms = if row.newbie {
            row.newbie_timeleft.max(0)
        } else {
            0
        };
        let profile = PlayerProfile {
            uuid,
            row,
            online: true,
            world_name: world_name.to_owned(),
            killstreak: 0,
            session_start_ms: now_ms,
            override_enabled: false,
            respawn_protected_until_ms: 0,
            teleport_protected_until_ms: 0,
            ip: None,
        };
        self.profiles.insert(uuid.to_u128(), profile);
        (is_new && rem_ms > 0, rem_ms)
    }

    /// Handles player leave: persists profile and checks combat-log status.
    pub fn on_player_leave(
        &self,
        uuid: Uuid,
        name: &str,
        now_ms: i64,
        exempt_combatlog: bool,
    ) -> Option<CombatLogEvent> {
        let key = uuid.to_u128();
        if let Some((_, mut profile)) = self.profiles.remove(&key) {
            profile.sync_newbie_timer(now_ms);
            profile.online = false;
            profile.row.last_seen = now_ms;
            self.persist_user(&profile.row);
        }
        // Evict unbounded kill-abuse history entries involving this leaving player.
        self.kill_history.retain(|(k, v), _| *k != key && *v != key);
        self.ip_kill_history.retain(|(k, _), _| *k != key);

        let tag = self.tags.remove(&key).map(|(_, t)| t)?;
        let rem_secs = tag.remaining_secs(now_ms);
        if rem_secs == 0 {
            return None;
        }

        let event = CombatLogEvent {
            player: uuid,
            player_name: if name.is_empty() {
                tag.player_name
            } else {
                name.to_owned()
            },
            opponent_name: tag.opponent_name,
            remaining_secs: rem_secs,
            punish: !exempt_combatlog,
        };
        if event.punish {
            let log_dir = self.config_dir();
            append_combat_log(&log_dir, &event, now_ms);
        }
        Some(event)
    }

    /// Updates the player's tracked world name.
    pub fn set_player_world(&self, uuid: Uuid, world_name: &str) {
        if let Some(mut p) = self.profiles.get_mut(&uuid.to_u128()) {
            p.world_name = world_name.to_owned();
        }
    }

    /// Returns a cloned profile snapshot for `uuid`, if cached.
    #[must_use]
    pub fn get_profile(&self, uuid: Uuid) -> Option<PlayerProfile> {
        self.profiles.get(&uuid.to_u128()).map(|p| p.clone())
    }

    /// Looks up a profile by username (online cache first, then SQLite).
    #[must_use]
    pub fn find_profile_by_name(&self, name: &str) -> Option<PlayerProfile> {
        let lower = name.to_ascii_lowercase();
        for entry in &self.profiles {
            if entry.row.name.to_ascii_lowercase() == lower {
                return Some(entry.clone());
            }
        }
        let row = self.store.get_user_by_name(name).ok().flatten()?;
        let uuid = parse_uuid(&row.uuid)?;
        Some(PlayerProfile {
            uuid,
            row,
            online: false,
            world_name: String::new(),
            killstreak: 0,
            session_start_ms: 0,
            override_enabled: false,
            respawn_protected_until_ms: 0,
            teleport_protected_until_ms: 0,
            ip: None,
        })
    }

    /// Returns a list of all currently online profiles.
    #[must_use]
    pub fn online_profiles(&self) -> Vec<PlayerProfile> {
        self.profiles.iter().map(|e| e.clone()).collect()
    }

    /// Returns world rule row for `world_name`, if configured in `pmr_worlds`.
    #[must_use]
    pub fn get_world_rule(&self, world_name: &str) -> Option<WorldRow> {
        self.worlds
            .get(&world_name.to_ascii_lowercase())
            .map(|r| r.clone())
    }

    /// Updates or inserts a world rule in memory and SQLite `pmr_worlds`.
    pub fn set_world_rule(&self, world_name: &str, force: ForcePvp) -> WorldRow {
        let key = world_name.to_ascii_lowercase();
        let existing_uuid = self
            .worlds
            .get(&key)
            .map(|w| w.uuid.clone())
            .unwrap_or_else(|| "00000000-0000-0000-0000-000000000000".to_owned());
        let pvp = !matches!(force, ForcePvp::Off);
        let row = WorldRow {
            uuid: existing_uuid,
            name: world_name.to_owned(),
            pvp,
            forcepvp: force,
        };
        self.worlds.insert(key, row.clone());
        self.persist_world(&row);
        row
    }

    /// Checks whether PvP is effectively enabled for a player in their current world.
    #[must_use]
    pub fn is_pvp_enabled(&self, uuid: Uuid) -> bool {
        let Some(p) = self.profiles.get(&uuid.to_u128()) else {
            return self.config().default_pvp;
        };
        if let Some(w) = self.worlds.get(&p.world_name.to_ascii_lowercase()) {
            match w.forcepvp {
                ForcePvp::On => return true,
                ForcePvp::Off => return false,
                ForcePvp::None => {
                    if !w.pvp {
                        return false;
                    }
                }
            }
        }
        p.row.pvpstatus
    }

    /// Returns `true` if `uuid` currently has newbie protection.
    #[must_use]
    pub fn is_newbie(&self, uuid: Uuid, now_ms: i64) -> bool {
        self.profiles
            .get(&uuid.to_u128())
            .is_some_and(|p| p.is_newbie(now_ms))
    }

    /// Returns remaining newbie protection seconds (`0` if not a newbie).
    #[must_use]
    pub fn newbie_timeleft_secs(&self, uuid: Uuid, now_ms: i64) -> u64 {
        let Some(p) = self.profiles.get(&uuid.to_u128()) else {
            return 0;
        };
        let ms = p.newbie_remaining_ms(now_ms);
        if ms <= 0 {
            0
        } else {
            u64::try_from((ms + 999) / 1000).unwrap_or(0)
        }
    }

    /// Grants or updates newbie protection duration for a player.
    pub fn set_newbie(&self, uuid: Uuid, duration_secs: u64, now_ms: i64) -> bool {
        let Some(mut p) = self.profiles.get_mut(&uuid.to_u128()) else {
            return false;
        };
        let ms = i64::try_from(duration_secs.saturating_mul(1000)).unwrap_or(0);
        p.row.newbie = ms > 0;
        p.row.newbie_timeleft = ms;
        p.session_start_ms = now_ms;
        self.persist_user(&p.row);
        true
    }

    /// Removes newbie protection from a player.
    pub fn remove_newbie(&self, uuid: Uuid, now_ms: i64) -> bool {
        let Some(mut p) = self.profiles.get_mut(&uuid.to_u128()) else {
            return false;
        };
        let was = p.is_newbie(now_ms);
        p.row.newbie = false;
        p.row.newbie_timeleft = 0;
        p.session_start_ms = now_ms;
        self.persist_user(&p.row);
        was
    }

    /// Toggles `/pvp` status for a player enforcing world `forcepvp` rules and cooldown.
    pub fn toggle_pvp(
        &self,
        uuid: Uuid,
        desired: Option<bool>,
        now_ms: i64,
        bypass_cooldown: bool,
    ) -> ToggleOutcome {
        let cfg = self.config();
        let Some(mut p) = self.profiles.get_mut(&uuid.to_u128()) else {
            return ToggleOutcome::Already(cfg.default_pvp);
        };
        let target = desired.unwrap_or(!p.row.pvpstatus);
        if target == p.row.pvpstatus {
            return ToggleOutcome::Already(target);
        }

        if let Some(w) = self.worlds.get(&p.world_name.to_ascii_lowercase()) {
            if !target && matches!(w.forcepvp, ForcePvp::On) {
                return ToggleOutcome::WorldForceOn;
            }
            if target && (matches!(w.forcepvp, ForcePvp::Off) || !w.pvp) {
                return ToggleOutcome::WorldForceOff;
            }
        }

        if !bypass_cooldown && cfg.pvp_toggle_cooldown_secs > 0 && p.row.toggletime > 0 {
            let cooldown_ms =
                i64::try_from(cfg.pvp_toggle_cooldown_secs.saturating_mul(1000)).unwrap_or(0);
            let elapsed = (now_ms - p.row.toggletime).max(0);
            if elapsed < cooldown_ms {
                let rem_secs = u64::try_from((cooldown_ms - elapsed + 999) / 1000).unwrap_or(1);
                return ToggleOutcome::Cooldown(rem_secs);
            }
        }

        p.row.pvpstatus = target;
        p.row.toggletime = now_ms;
        self.persist_user(&p.row);
        ToggleOutcome::Changed(target)
    }

    /// Toggles `/pvpoverride` for an admin player.
    pub fn toggle_override(&self, uuid: Uuid) -> bool {
        let Some(mut p) = self.profiles.get_mut(&uuid.to_u128()) else {
            return false;
        };
        p.override_enabled = !p.override_enabled;
        p.override_enabled
    }

    /// Returns whether global PvP is enabled (controlled by `/pvpglobal on|off`).
    #[must_use]
    pub fn is_global_pvp_enabled(&self) -> bool {
        self.global_pvp.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Sets global PvP state (controlled by `/pvpglobal on|off`).
    pub fn set_global_pvp_enabled(&self, enabled: bool) {
        self.global_pvp
            .store(enabled, std::sync::atomic::Ordering::Relaxed);
    }

    /// Grants temporary PvP protection (`pvpgrant`) to `uuid` for `minutes`.
    pub fn grant_protection(&self, uuid: Uuid, minutes: u64, now_ms: i64) -> Option<u64> {
        let mut p = self.profiles.get_mut(&uuid.to_u128())?;
        if p.row.pvpgrant_timeleft > 0 {
            return None;
        }
        let secs = minutes.saturating_mul(60);
        let ms = i64::try_from(secs.saturating_mul(1000)).unwrap_or(0);
        p.row.pvpgrant_timeleft = ms;
        p.row.last_seen = now_ms;
        self.persist_user(&p.row);
        Some(secs)
    }

    /// Removes temporary PvP protection (`pvpungrant`) from `uuid`.
    pub fn ungrant_protection(&self, uuid: Uuid, now_ms: i64) -> bool {
        let Some(mut p) = self.profiles.get_mut(&uuid.to_u128()) else {
            return false;
        };
        let had = p.row.pvpgrant_timeleft > 0;
        p.row.pvpgrant_timeleft = 0;
        p.row.last_seen = now_ms;
        self.persist_user(&p.row);
        had
    }

    /// Checks whether a PvP hit from `attacker` to `victim` is permitted.
    pub fn can_attack(
        &self,
        attacker: Uuid,
        victim: Uuid,
        world_name: &str,
        now_ms: i64,
    ) -> Result<(), AttackDenyReason> {
        let cfg = self.config();
        if cfg.is_world_excluded(world_name) {
            return Ok(());
        }
        if attacker.to_u128() == victim.to_u128() {
            return Ok(());
        }

        let attacker_prof = self.profiles.get(&attacker.to_u128());
        if attacker_prof.as_ref().is_some_and(|p| p.override_enabled) {
            return Ok(());
        }

        if !self.is_global_pvp_enabled() {
            return Err(AttackDenyReason::GlobalDisabled);
        }

        if let Some(w) = self.worlds.get(&world_name.to_ascii_lowercase()) {
            match w.forcepvp {
                ForcePvp::Off => return Err(AttackDenyReason::WorldDisabled),
                ForcePvp::On => {}
                ForcePvp::None => {
                    if !w.pvp {
                        return Err(AttackDenyReason::WorldDisabled);
                    }
                }
            }
        }

        let victim_prof = self.profiles.get(&victim.to_u128());
        if let Some(ref vp) = victim_prof {
            if vp.respawn_protected_until_ms > now_ms {
                return Err(AttackDenyReason::VictimRespawnProtected);
            }
            if vp.teleport_protected_until_ms > now_ms {
                return Err(AttackDenyReason::VictimTeleportProtected);
            }
            if vp.is_newbie(now_ms) || vp.row.pvpgrant_timeleft > 0 {
                return Err(AttackDenyReason::VictimNewbie);
            }
        }
        if let Some(ref ap) = attacker_prof
            && (ap.is_newbie(now_ms) || ap.row.pvpgrant_timeleft > 0)
        {
            return Err(AttackDenyReason::AttackerNewbie);
        }

        let force_on = self
            .worlds
            .get(&world_name.to_ascii_lowercase())
            .is_some_and(|w| matches!(w.forcepvp, ForcePvp::On));
        if !force_on {
            if let Some(ref ap) = attacker_prof
                && !ap.row.pvpstatus
            {
                return Err(AttackDenyReason::AttackerPvpOff);
            }
            if let Some(ref vp) = victim_prof
                && !vp.row.pvpstatus
            {
                return Err(AttackDenyReason::VictimPvpOff);
            }
        }

        if cfg.duel_mode
            && let Some(vt) = self.tags.get(&victim.to_u128())
            && vt.expires_at_ms > now_ms
            && !vt.opponent.is_nil()
            && vt.opponent.to_u128() != attacker.to_u128()
        {
            return Err(AttackDenyReason::DuelModeThirdParty);
        }

        Ok(())
    }

    /// Tags both `attacker` and `victim` for `combat_tag_time_secs` (or `custom_secs`).
    /// Returns `(attacker_newly_tagged, victim_newly_tagged)`.
    pub fn tag_combat(
        &self,
        attacker: Uuid,
        attacker_name: &str,
        victim: Uuid,
        victim_name: &str,
        now_ms: i64,
        custom_secs: Option<u64>,
    ) -> (bool, bool) {
        let cfg = self.config();
        if !cfg.combat_tag_enabled {
            return (false, false);
        }
        if attacker.to_u128() == victim.to_u128() && !cfg.self_tag && custom_secs.is_none() {
            return (false, false);
        }
        let secs = custom_secs.unwrap_or(cfg.combat_tag_time_secs);
        if secs == 0 {
            return (false, false);
        }
        let expires_at_ms =
            now_ms.saturating_add(i64::try_from(secs.saturating_mul(1000)).unwrap_or(0));

        let a_new = self.insert_or_renew_tag(attacker, attacker_name, victim, victim_name, now_ms, expires_at_ms);
        let v_new = if attacker.to_u128() != victim.to_u128() {
            self.insert_or_renew_tag(victim, victim_name, attacker, attacker_name, now_ms, expires_at_ms)
        } else {
            false
        };
        (a_new, v_new)
    }

    /// Tags a single player directly (used by `/pvptag [player]`).
    pub fn tag_single(&self, player: Uuid, player_name: &str, now_ms: i64, secs: u64) -> bool {
        if secs == 0 {
            return false;
        }
        let expires_at_ms =
            now_ms.saturating_add(i64::try_from(secs.saturating_mul(1000)).unwrap_or(0));
        self.insert_or_renew_tag(
            player,
            player_name,
            Uuid::NIL,
            "",
            now_ms,
            expires_at_ms,
        )
    }

    fn insert_or_renew_tag(
        &self,
        player: Uuid,
        player_name: &str,
        opponent: Uuid,
        opponent_name: &str,
        now_ms: i64,
        expires_at_ms: i64,
    ) -> bool {
        let key = player.to_u128();
        let was_active = self
            .tags
            .get(&key)
            .is_some_and(|t| t.expires_at_ms > now_ms);
        let restore_fly = self.tags.get(&key).is_some_and(|t| t.restore_fly);
        self.tags.insert(
            key,
            CombatTag {
                player_name: player_name.to_owned(),
                opponent,
                opponent_name: opponent_name.to_owned(),
                expires_at_ms,
                restore_fly,
            },
        );
        !was_active
    }

    /// Marks that flight should be restored to `player` when their combat tag expires.
    pub fn mark_restore_fly(&self, player: Uuid) {
        if let Some(mut t) = self.tags.get_mut(&player.to_u128()) {
            t.restore_fly = true;
        }
    }

    /// Returns active combat tag for `uuid` at `now_ms`, if not expired.
    #[must_use]
    pub fn active_tag(&self, uuid: Uuid, now_ms: i64) -> Option<CombatTag> {
        self.tags
            .get(&uuid.to_u128())
            .filter(|t| t.expires_at_ms > now_ms)
            .map(|t| t.clone())
    }

    /// Returns `true` if `uuid` is currently combat-tagged.
    #[must_use]
    pub fn is_in_combat(&self, uuid: Uuid, now_ms: i64) -> bool {
        self.tags
            .get(&uuid.to_u128())
            .is_some_and(|t| t.expires_at_ms > now_ms)
    }

    /// Untags `uuid` immediately, returning the removed tag if present.
    pub fn untag(&self, uuid: Uuid) -> Option<CombatTag> {
        self.tags.remove(&uuid.to_u128()).map(|(_, t)| t)
    }

    /// Returns all currently active combat tags at `now_ms`.
    #[must_use]
    pub fn active_tags(&self, now_ms: i64) -> Vec<(Uuid, CombatTag)> {
        self.tags
            .iter()
            .filter(|e| e.expires_at_ms > now_ms)
            .map(|e| (Uuid::from_u128(*e.key()), e.value().clone()))
            .collect()
    }

    /// Advances timers: expires finished combat tags and newbie protection timers.
    /// Returns `(expired_tags, expired_newbies)`.
    pub fn tick(&self, now_ms: i64) -> (Vec<(Uuid, CombatTag)>, Vec<Uuid>) {
        let mut expired_tags = Vec::new();
        let tag_keys: Vec<u128> = self
            .tags
            .iter()
            .filter(|e| e.expires_at_ms <= now_ms)
            .map(|e| *e.key())
            .collect();
        for k in tag_keys {
            if let Some((_, tag)) = self.tags.remove(&k) {
                expired_tags.push((Uuid::from_u128(k), tag));
            }
        }

        let prev_tick = self
            .last_tick_ms
            .swap(now_ms, std::sync::atomic::Ordering::Relaxed);
        let elapsed_ms = if prev_tick > 0 && now_ms > prev_tick {
            (now_ms - prev_tick).min(60_000)
        } else {
            0
        };

        let mut expired_newbies = Vec::new();
        for mut entry in self.profiles.iter_mut() {
            if entry.row.newbie && !entry.is_newbie(now_ms) {
                entry.row.newbie = false;
                entry.row.newbie_timeleft = 0;
                entry.session_start_ms = now_ms;
                self.persist_user(&entry.row);
                expired_newbies.push(entry.uuid);
            }
            if entry.row.pvpgrant_timeleft > 0 && elapsed_ms > 0 {
                entry.row.pvpgrant_timeleft = (entry.row.pvpgrant_timeleft - elapsed_ms).max(0);
                if entry.row.pvpgrant_timeleft == 0 {
                    self.persist_user(&entry.row);
                }
            }
        }

        // Prune expired kill-abuse history timestamps so maps stay bounded over long uptimes.
        let window_ms = i64::try_from(
            self.config()
                .anti_kill_abuse
                .time_limit_secs
                .saturating_mul(1000),
        )
        .unwrap_or(0);
        if window_ms > 0 {
            let cutoff = now_ms.saturating_sub(window_ms);
            self.kill_history.retain(|_, q| {
                while let Some(&front) = q.front() {
                    if front < cutoff {
                        q.pop_front();
                    } else {
                        break;
                    }
                }
                !q.is_empty()
            });
            self.ip_kill_history.retain(|_, q| {
                while let Some(&front) = q.front() {
                    if front < cutoff {
                        q.pop_front();
                    } else {
                        break;
                    }
                }
                !q.is_empty()
            });
        }

        (expired_tags, expired_newbies)
    }

    /// Applies respawn protection to `victim`.
    pub fn on_player_respawn(&self, victim: Uuid, now_ms: i64) {
        let secs = self.config().anti_kill_abuse.respawn_protection_secs;
        if secs > 0
            && let Some(mut p) = self.profiles.get_mut(&victim.to_u128())
        {
            p.respawn_protected_until_ms =
                now_ms.saturating_add(i64::try_from(secs.saturating_mul(1000)).unwrap_or(0));
        }
    }

    /// Applies teleport protection to `player`.
    pub fn on_player_teleport(&self, player: Uuid, now_ms: i64) {
        let secs = self.config().anti_kill_abuse.teleport_protection_secs;
        if secs > 0
            && let Some(mut p) = self.profiles.get_mut(&player.to_u128())
        {
            p.teleport_protected_until_ms =
                now_ms.saturating_add(i64::try_from(secs.saturating_mul(1000)).unwrap_or(0));
        }
    }

    /// Records a PvP kill/death, updates `pmr_users`, optionally untags killer, and runs
    /// anti-kill-abuse detection.
    pub fn record_kill(
        &self,
        killer: Uuid,
        victim: Uuid,
        now_ms: i64,
    ) -> KillRecord {
        let cfg = self.config();
        let mut killer_kills = 0;
        let mut killer_streak = 0;
        let mut killer_ip: Option<String> = None;

        if killer.to_u128() != victim.to_u128()
            && let Some(mut kp) = self.profiles.get_mut(&killer.to_u128())
        {
            kp.row.kills = kp.row.kills.saturating_add(1);
            kp.killstreak = kp.killstreak.saturating_add(1);
            kp.row.last_seen = now_ms;
            killer_kills = kp.row.kills;
            killer_streak = kp.killstreak;
            killer_ip = kp.ip.clone();
            self.persist_user(&kp.row);
        }

        let mut victim_deaths = 0;
        let mut victim_ip: Option<String> = None;
        if let Some(mut vp) = self.profiles.get_mut(&victim.to_u128()) {
            vp.row.deaths = vp.row.deaths.saturating_add(1);
            vp.killstreak = 0;
            vp.row.last_seen = now_ms;
            victim_deaths = vp.row.deaths;
            victim_ip = vp.ip.clone();
            self.persist_user(&vp.row);
        }

        // Victim is always untagged on death; killer optionally untagged.
        self.tags.remove(&victim.to_u128());
        if cfg.untag_on_kill && killer.to_u128() != victim.to_u128() {
            self.tags.remove(&killer.to_u128());
        }

        let abuse = if killer.to_u128() != victim.to_u128() && cfg.anti_kill_abuse.enabled {
            self.check_kill_abuse(killer, victim, killer_ip.as_deref(), victim_ip.as_deref(), now_ms)
        } else {
            KillAbuseVerdict::Clean
        };

        KillRecord {
            killer_kills,
            killer_streak,
            victim_deaths,
            abuse,
        }
    }

    fn check_kill_abuse(
        &self,
        killer: Uuid,
        victim: Uuid,
        killer_ip: Option<&str>,
        victim_ip: Option<&str>,
        now_ms: i64,
    ) -> KillAbuseVerdict {
        let aka = self.config().anti_kill_abuse;
        if aka.max_kills == 0 || aka.time_limit_secs == 0 {
            return KillAbuseVerdict::Clean;
        }
        let window_ms = i64::try_from(aka.time_limit_secs.saturating_mul(1000)).unwrap_or(0);
        let cutoff = now_ms.saturating_sub(window_ms);

        let mut pair_count = 0usize;
        {
            let mut q = self
                .kill_history
                .entry((killer.to_u128(), victim.to_u128()))
                .or_default();
            while let Some(&front) = q.front() {
                if front < cutoff {
                    q.pop_front();
                } else {
                    break;
                }
            }
            q.push_back(now_ms);
            pair_count = pair_count.max(q.len());
        }

        // Detect repeated kills sharing the same victim IP (or alt-farming same IP).
        if let Some(vip) = victim_ip
            && !vip.is_empty()
        {
            let mut q = self
                .ip_kill_history
                .entry((killer.to_u128(), vip.to_owned()))
                .or_default();
            while let Some(&front) = q.front() {
                if front < cutoff {
                    q.pop_front();
                } else {
                    break;
                }
            }
            q.push_back(now_ms);
            pair_count = pair_count.max(q.len());
        }

        if killer_ip.is_some() && killer_ip == victim_ip && pair_count >= 2 {
            return KillAbuseVerdict::Punish;
        }

        let max = usize::try_from(aka.max_kills).unwrap_or(usize::MAX);
        if pair_count > max {
            KillAbuseVerdict::Punish
        } else if aka.warn_before && pair_count == max {
            KillAbuseVerdict::Warn
        } else {
            KillAbuseVerdict::Clean
        }
    }

    /// Formats the combat action bar string for `player` at `now_ms`.
    #[must_use]
    pub fn format_actionbar(&self, tag: &CombatTag, now_ms: i64) -> String {
        let cfg = self.config();
        let total_ms =
            f64::from(u32::try_from(cfg.combat_tag_time_secs.max(1).saturating_mul(1000)).unwrap_or(15_000));
        let rem_ms = tag.remaining_ms(now_ms) as f64;
        let ratio = (rem_ms / total_ms).clamp(0.0, 1.0);
        let total_bars = cfg.action_bar.total_bars.max(1);
        let bars_left = (ratio * total_bars as f64).round() as usize;
        let bars_passed = total_bars.saturating_sub(bars_left);
        let sym = &cfg.action_bar.symbol;
        let rem_secs = tag.remaining_secs(now_ms).to_string();

        cfg.action_bar
            .message
            .replace("<time>", &rem_secs)
            .replace("<barsLeft>", &sym.repeat(bars_left))
            .replace("<barsPassed>", &sym.repeat(bars_passed))
            .replace("%pvpmanager_current_enemy%", &tag.opponent_name)
            .replace("%pvpmanager_combat_tag_opponent%", &tag.opponent_name)
            .replace("%pvpmanager_combat_timeleft%", &rem_secs)
            .replace("%pvpmanager_current_enemy_health%", "20")
    }

    /// Flushes all online profiles to SQLite on disable.
    pub fn shutdown(&self, now_ms: i64) {
        for mut entry in self.profiles.iter_mut() {
            entry.sync_newbie_timer(now_ms);
            entry.row.last_seen = now_ms;
            self.persist_user(&entry.row);
        }
    }

    /// Returns `(kill_history_len, ip_kill_history_len)` for diagnostics and testing.
    #[cfg(test)]
    #[must_use]
    pub fn kill_history_counts(&self) -> (usize, usize) {
        (self.kill_history.len(), self.ip_kill_history.len())
    }

    /// Formats remaining seconds with human-readable helper.
    #[must_use]
    pub fn format_time(secs: u64) -> String {
        format_duration_secs(secs)
    }
}

/// Appends a combat-log entry to `<dir>/combatlogs.log`.
pub fn append_combat_log(dir: &Path, event: &CombatLogEvent, now_ms: i64) {
    let _ = fs::create_dir_all(dir);
    let path = dir.join("combatlogs.log");
    let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) else {
        return;
    };
    let line = format!(
        "[{now_ms}] {} ({}) logged out in combat against {} ({}s left)\n",
        event.player_name,
        uuid_to_dashed(event.player),
        if event.opponent_name.is_empty() {
            "unknown"
        } else {
            &event.opponent_name
        },
        event.remaining_secs
    );
    let _ = file.write_all(line.as_bytes());
}
