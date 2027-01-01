//! Core thread-safe RPG skills engine: XP grants, level-ups, leaderboards, abilities,
//! bonus drops, and party management.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use dashmap::DashMap;
use parking_lot::RwLock;
use serde::Serialize;
use soulshale_plugin::abi::Uuid;

use crate::config::{RpgConfig, XpCurve, load_from_dir, resolve_config_dir};
use crate::skills::SkillType;
use crate::storage::{
    PartyData, PlayerProfile, load_parties_file, load_users_file, save_parties_file,
    save_users_file, uuid_to_dashed,
};

/// Advances `(level, xp)` using exact O(log N) integer binary search for integral linear
/// curves and a bounded loop for fractional/exponential curves.
fn advance_level_and_xp(cfg: &RpgConfig, start_level: i32, start_xp: i64, cap: Option<i32>) -> (i32, i64) {
    let mut level = start_level;
    let mut xp = start_xp.max(0);
    let max_level = cap.unwrap_or(i32::MAX);

    if level >= max_level {
        return (level, 0);
    }

    // Fast exact O(log N) path for integral non-negative Linear XP curves when level >= 0.
    if level >= 0
        && cfg.xp_curve == XpCurve::Linear
        && cfg.linear_base.is_finite()
        && cfg.linear_multiplier.is_finite()
        && cfg.linear_base >= 1.0
        && cfg.linear_multiplier >= 0.0
        && cfg.linear_base <= 1e12
        && cfg.linear_multiplier <= 1e12
        && cfg.linear_base.fract() == 0.0
        && cfg.linear_multiplier.fract() == 0.0
    {
        let base = cfg.linear_base as i128;
        let mult = cfg.linear_multiplier as i128;
        let l0 = i128::from(level);
        let budget = i128::from(xp);
        let max_k = i128::from(max_level) - l0;

        let total_for = |k: i128| -> Option<i128> {
            let term1 = k.checked_mul(base.checked_add(l0.checked_mul(mult)?)?)?;
            let term2 = mult.checked_mul(k.checked_mul(k - 1)? / 2)?;
            term1.checked_add(term2)
        };

        let mut lo: i128 = 0;
        let mut hi: i128 = max_k;
        while lo < hi {
            let mid = lo + (hi - lo + 1) / 2;
            match total_for(mid) {
                Some(cost) if cost <= budget => lo = mid,
                _ => hi = mid - 1,
            }
        }

        let new_level = level.saturating_add(lo as i32);
        if new_level >= max_level {
            return (max_level, 0);
        }
        let spent = total_for(lo).unwrap_or(0);
        let rem = (budget - spent).max(0) as i64;
        return (new_level, rem);
    }

    const MAX_LEVEL_STEPS_PER_CALL: u32 = 100_000;
    let mut steps = 0u32;
    loop {
        if level >= max_level {
            return (level, 0);
        }
        let needed = cfg.xp_to_next_level(level).max(1);
        if xp < needed {
            return (level, xp);
        }
        if steps >= MAX_LEVEL_STEPS_PER_CALL {
            return (level, 0);
        }
        xp -= needed;
        level = level.saturating_add(1);
        steps += 1;
    }
}

/// Current Unix timestamp in milliseconds.
#[must_use]
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Result of granting XP to a player's skill.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XpGainOutcome {
    /// Skill that received XP.
    pub skill: SkillType,
    /// Actual XP added after multipliers.
    pub xp_added: i64,
    /// Level before XP gain.
    pub old_level: i32,
    /// Level after XP gain.
    pub new_level: i32,
    /// Remaining XP within the new level.
    pub current_xp: i64,
    /// XP required for the next level.
    pub xp_needed: i64,
    /// Power level after XP gain.
    pub power_level: i32,
}

impl XpGainOutcome {
    /// Returns `true` when the player gained at least one level.
    #[must_use]
    pub const fn leveled_up(&self) -> bool {
        self.new_level > self.old_level
    }
}

/// Serializable leaderboard row matching the `rpgskills.v1` `get_top_json` contract.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct LeaderboardEntry {
    /// Player UUID (dashed lowercase).
    pub uuid: String,
    /// Player username.
    pub name: String,
    /// Skill level or power level.
    pub level: i32,
    /// Current XP (or total XP for power level leaderboard).
    pub xp: i64,
}

/// Active super ability state for a player.
#[derive(Clone, Debug)]
pub struct AbilityState {
    /// Skill whose ability is active.
    pub skill: SkillType,
    /// Timestamp (ms) when active ability expires.
    pub expires_at_ms: i64,
    /// Timestamp (ms) when cooldown expires.
    pub cooldown_until_ms: i64,
}

/// Outcome of party operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PartyError {
    /// Party system is disabled in `party.yml`.
    Disabled,
    /// Player is already in a party.
    AlreadyInParty,
    /// Player is not in a party.
    NotInParty,
    /// Party name already exists.
    NameTaken,
    /// Target party does not exist.
    NotFound,
    /// Player is not the party leader.
    NotLeader,
    /// Party has reached configured max size.
    PartyFull,
    /// Player was not invited to the party.
    NotInvited,
    /// Invalid party name.
    InvalidName,
}

/// Thread-safe runtime engine backing commands, events, placeholders, and `rpgskills.v1`.
#[derive(Debug)]
pub struct RpgEngine {
    /// Resolved mcMMO/rpgskills config directory.
    config_dir: PathBuf,
    /// Active parsed configuration snapshot.
    config: RwLock<RpgConfig>,
    /// Preserved header comments from `flatfile/mcmmo.users`.
    user_comments: RwLock<Vec<String>>,
    /// All player profiles keyed by lowercase dashed UUID.
    profiles: DashMap<String, PlayerProfile>,
    /// Case-insensitive username -> UUID cache.
    name_index: DashMap<String, String>,
    /// All parties keyed by lowercase party name.
    parties: RwLock<HashMap<String, PartyData>>,
    /// Member UUID (lowercase dashed) -> lowercase party name index.
    player_party: DashMap<String, String>,
    /// Pending party invites: target UUID -> lowercase party name.
    invites: DashMap<String, String>,
    /// Active/cooldown super abilities keyed by `(uuid_str, skill)`.
    abilities: DashMap<(String, SkillType), AbilityState>,
    /// Readied tool skill awaiting a block break or combat hit: `(uuid_str) -> (skill, ready_until_ms)`.
    readied_abilities: DashMap<String, (SkillType, i64)>,
    /// Players with `/party chat` mode toggled on.
    party_chat_toggled: DashMap<String, ()>,
    /// Whether in-memory state has unsaved changes (generation counter).
    dirty_gen: parking_lot::Mutex<u64>,
    /// Last generation successfully flushed to disk.
    saved_gen: parking_lot::Mutex<u64>,
    /// Serializes flatfile write+rename.
    save_lock: parking_lot::Mutex<()>,
    /// Whether existing flatfile(s) failed to load cleanly (disables destructive overwrites).
    load_failed: std::sync::atomic::AtomicBool,
}

impl RpgEngine {
    /// Initializes engine using sibling `../mcMMO/` when present, else `data_dir`.
    #[must_use]
    pub fn new(data_dir: PathBuf) -> Self {
        let config_dir = resolve_config_dir(&data_dir);
        let cfg = load_from_dir(&config_dir);
        let flatfile_dir = config_dir.join("flatfile");
        let users_path = flatfile_dir.join("rpgskills.users");
        let parties_path = flatfile_dir.join("parties.yml");

        let mut load_failed = false;
        let loaded_users = match load_users_file(&users_path) {
            Ok(u) => u,
            Err(err) => {
                soulshale_plugin::warn!(
                    "rpgskills: failed to load {}: {err}; persistence paused to avoid wiping data",
                    users_path.display()
                );
                load_failed = true;
                Default::default()
            }
        };
        let loaded_parties = match load_parties_file(&parties_path) {
            Ok(p) => p,
            Err(err) => {
                soulshale_plugin::warn!(
                    "rpgskills: failed to load {}: {err}; persistence paused to avoid wiping data",
                    parties_path.display()
                );
                load_failed = true;
                Default::default()
            }
        };

        let engine = Self::from_parts(
            config_dir,
            cfg,
            loaded_users.comments,
            loaded_users.profiles,
            loaded_parties,
        );
        engine
            .load_failed
            .store(load_failed, std::sync::atomic::Ordering::Release);
        engine
    }

    /// Constructs an engine directly from in-memory parts (used by unit tests).
    #[must_use]
    pub fn from_parts(
        config_dir: PathBuf,
        cfg: RpgConfig,
        comments: Vec<String>,
        initial_profiles: HashMap<String, PlayerProfile>,
        initial_parties: HashMap<String, PartyData>,
    ) -> Self {
        let profiles = DashMap::new();
        let name_index = DashMap::new();
        for (k, p) in initial_profiles {
            name_index.insert(p.username.to_ascii_lowercase(), k.clone());
            profiles.insert(k, p);
        }

        let player_party = DashMap::new();
        let mut normalized_parties = HashMap::new();
        for (k, party) in initial_parties {
            let lower = k.to_ascii_lowercase();
            for member in &party.members {
                player_party.insert(member.to_ascii_lowercase(), lower.clone());
            }
            normalized_parties.insert(lower, party);
        }

        Self {
            config_dir,
            config: RwLock::new(cfg),
            user_comments: RwLock::new(comments),
            profiles,
            name_index,
            parties: RwLock::new(normalized_parties),
            player_party,
            invites: DashMap::new(),
            abilities: DashMap::new(),
            readied_abilities: DashMap::new(),
            party_chat_toggled: DashMap::new(),
            dirty_gen: parking_lot::Mutex::new(0),
            saved_gen: parking_lot::Mutex::new(0),
            save_lock: parking_lot::Mutex::new(()),
            load_failed: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Active config directory.
    #[must_use]
    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    /// Clones current configuration snapshot.
    #[must_use]
    pub fn config(&self) -> RpgConfig {
        self.config.read().clone()
    }

    /// Reloads YAML configuration files from disk.
    pub fn reload_config(&self) -> RpgConfig {
        let fresh = load_from_dir(&self.config_dir);
        *self.config.write() = fresh.clone();
        fresh
    }

    /// Number of loaded player profiles.
    #[must_use]
    pub fn user_count(&self) -> usize {
        self.profiles.len()
    }

    /// Number of active parties.
    #[must_use]
    pub fn party_count(&self) -> usize {
        self.parties.read().len()
    }

    /// Persists `rpgskills.users` and `parties.yml` to `flatfile/`.
    pub fn save_all(&self) -> Result<(), String> {
        if self.load_failed.load(std::sync::atomic::Ordering::Acquire) {
            return Err("refusing to overwrite flatfile after initial load failure".to_owned());
        }
        let _io = self.save_lock.lock();
        let snap_gen = *self.dirty_gen.lock();
        let flatfile_dir = self.config_dir.join("flatfile");
        let users_path = flatfile_dir.join("rpgskills.users");
        let parties_path = flatfile_dir.join("parties.yml");

        let comments = self.user_comments.read().clone();
        let profiles: Vec<PlayerProfile> = self.profiles.iter().map(|e| e.value().clone()).collect();
        save_users_file(&users_path, &comments, &profiles)?;

        let parties = self.parties.read().clone();
        save_parties_file(&parties_path, &parties)?;

        let mut saved = self.saved_gen.lock();
        if *saved < snap_gen {
            *saved = snap_gen;
        }
        Ok(())
    }

    /// Saves only if state has been mutated since last save.
    pub fn save_if_dirty(&self) -> Result<bool, String> {
        if *self.dirty_gen.lock() == *self.saved_gen.lock() {
            return Ok(false);
        }
        self.save_all()?;
        Ok(true)
    }

    /// Cleans up transient per-player state when a player disconnects.
    pub fn on_player_leave(&self, uuid: Uuid) {
        let uid_str = uuid_to_dashed(uuid);
        self.readied_abilities.remove(&uid_str);
        self.invites.remove(&uid_str);
        self.party_chat_toggled.remove(&uid_str);
        let now = now_ms();
        self.abilities
            .retain(|(u, _), st| u != &uid_str || st.cooldown_until_ms > now || st.expires_at_ms > now);
    }

    fn mark_dirty(&self) {
        let mut g = self.dirty_gen.lock();
        *g = g.wrapping_add(1);
    }

    /// Ensures a profile exists for a joining player and updates username / last_login_ms.
    pub fn on_player_join(&self, uuid: Uuid, username: &str, now_ms: i64) -> PlayerProfile {
        let key = uuid_to_dashed(uuid);
        let mut entry = self
            .profiles
            .entry(key.clone())
            .or_insert_with(|| PlayerProfile::new(uuid, username, now_ms));
        if entry.username != username {
            self.name_index.remove(&entry.username.to_ascii_lowercase());
            entry.username = username.to_owned();
        }
        entry.last_login_ms = now_ms;
        self.name_index.insert(username.to_ascii_lowercase(), key);
        self.mark_dirty();
        entry.clone()
    }

    /// Fetches a cloned player profile by UUID.
    #[must_use]
    pub fn get_profile(&self, uuid: Uuid) -> Option<PlayerProfile> {
        let key = uuid_to_dashed(uuid);
        self.profiles.get(&key).map(|e| e.value().clone())
    }

    /// Fetches a cloned player profile by username (case-insensitive).
    #[must_use]
    pub fn find_by_name(&self, name: &str) -> Option<PlayerProfile> {
        let key = self.name_index.get(&name.trim().to_ascii_lowercase())?;
        self.profiles.get(key.value()).map(|e| e.value().clone())
    }

    /// Gets the level of a single skill for `uuid`.
    #[must_use]
    pub fn get_skill_level(&self, uuid: Uuid, skill: SkillType) -> i32 {
        let key = uuid_to_dashed(uuid);
        self.profiles
            .get(&key)
            .map_or(0, |p| p.levels[skill.index()])
    }

    /// Gets the current XP of a single skill for `uuid`.
    #[must_use]
    pub fn get_skill_xp(&self, uuid: Uuid, skill: SkillType) -> i64 {
        let key = uuid_to_dashed(uuid);
        self.profiles.get(&key).map_or(0, |p| p.xp[skill.index()])
    }

    /// Gets the player's total power level.
    #[must_use]
    pub fn get_power_level(&self, uuid: Uuid) -> i32 {
        let key = uuid_to_dashed(uuid);
        self.profiles.get(&key).map_or(0, |p| p.power_level())
    }

    /// Adds XP directly to a player's skill (applying level-ups and optional caps).
    /// Creates a minimal profile if the UUID isn't registered yet.
    pub fn add_skill_xp(
        &self,
        uuid: Uuid,
        skill: SkillType,
        raw_xp: i64,
        apply_multipliers: bool,
        is_pvp: bool,
    ) -> Option<XpGainOutcome> {
        if raw_xp <= 0 {
            return None;
        }
        let cfg = self.config.read().clone();
        let xp_added = if apply_multipliers {
            cfg.apply_xp_multipliers(skill, raw_xp, is_pvp)
        } else {
            raw_xp
        };
        if xp_added <= 0 {
            return None;
        }

        let key = uuid_to_dashed(uuid);
        let mut entry = self
            .profiles
            .entry(key.clone())
            .or_insert_with(|| PlayerProfile::new(uuid, "Unknown", now_ms()));

        let idx = skill.index();
        let old_level = entry.levels[idx];
        let cap = cfg.level_cap_for(skill);
        let (level, xp) = advance_level_and_xp(&cfg, old_level, entry.xp[idx].saturating_add(xp_added), cap);

        entry.levels[idx] = level;
        entry.xp[idx] = xp;
        let power_level = entry.power_level();
        let xp_needed = cfg.xp_to_next_level(level);
        drop(entry);
        self.mark_dirty();

        Some(XpGainOutcome {
            skill,
            xp_added,
            old_level,
            new_level: level,
            current_xp: xp,
            xp_needed,
            power_level,
        })
    }

    /// Sets a player's skill level directly (resets XP to 0 and clamps to non-negative/cap).
    pub fn set_skill_level(&self, uuid: Uuid, skill: SkillType, level: i32) -> i32 {
        let cfg = self.config.read().clone();
        let clamped = match cfg.level_cap_for(skill) {
            Some(cap) => level.clamp(0, cap),
            None => level.max(0),
        };
        let key = uuid_to_dashed(uuid);
        let mut entry = self
            .profiles
            .entry(key)
            .or_insert_with(|| PlayerProfile::new(uuid, "Unknown", now_ms()));
        entry.levels[skill.index()] = clamped;
        entry.xp[skill.index()] = 0;
        drop(entry);
        self.mark_dirty();
        clamped
    }

    /// Adds `delta` levels to a player's skill.
    pub fn add_skill_levels(&self, uuid: Uuid, skill: SkillType, delta: i32) -> i32 {
        let current = self.get_skill_level(uuid, skill);
        self.set_skill_level(uuid, skill, current.saturating_add(delta))
    }

    /// Computes leaderboard entries for `skill` (`None` = Power Level).
    #[must_use]
    pub fn leaderboard(&self, skill: Option<SkillType>, limit: usize) -> Vec<LeaderboardEntry> {
        let mut rows: Vec<LeaderboardEntry> = self
            .profiles
            .iter()
            .map(|e| {
                let p = e.value();
                let (level, xp) = match skill {
                    Some(s) => (p.levels[s.index()], p.xp[s.index()]),
                    None => (p.power_level(), p.total_xp()),
                };
                LeaderboardEntry {
                    uuid: p.uuid_str.clone(),
                    name: p.username.clone(),
                    level,
                    xp,
                }
            })
            .collect();
        rows.sort_by(|a, b| {
            b.level
                .cmp(&a.level)
                .then_with(|| b.xp.cmp(&a.xp))
                .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
        });
        if limit > 0 && rows.len() > limit {
            rows.truncate(limit);
        }
        rows
    }

    /// Computes 1-based rank of `uuid` for `skill` (`None` = Power Level).
    #[must_use]
    pub fn player_rank(&self, uuid: Uuid, skill: Option<SkillType>) -> Option<usize> {
        let key = uuid_to_dashed(uuid);
        let board = self.leaderboard(skill, 0);
        board.iter().position(|e| e.uuid == key).map(|idx| idx + 1)
    }

    /// Activates a super ability if off cooldown and enabled.
    /// Returns `Ok(duration_secs)` on activation, or `Err(remaining_cooldown_secs)`.
    pub fn try_activate_ability(&self, uuid: Uuid, skill: SkillType, now_ms: i64) -> Result<u64, u64> {
        let cfg = self.config.read().clone();
        if !cfg.abilities_enabled || skill.ability_name().is_none() {
            return Err(0);
        }
        let key = (uuid_to_dashed(uuid), skill);
        if let Some(existing) = self.abilities.get(&key)
            && existing.cooldown_until_ms > now_ms
        {
            let rem = ((existing.cooldown_until_ms - now_ms) + 999) / 1000;
            return Err(rem.max(1) as u64);
        }
        let level = self.get_skill_level(uuid, skill);
        let dur_secs = cfg.ability_duration_secs(level);
        let cd_secs = cfg.ability_cooldown_secs(skill);
        self.abilities.insert(
            key,
            AbilityState {
                skill,
                expires_at_ms: now_ms.saturating_add((dur_secs as i64) * 1000),
                cooldown_until_ms: now_ms.saturating_add((cd_secs as i64) * 1000),
            },
        );
        Ok(dur_secs)
    }

    /// Returns whether a player's super ability is currently active.
    #[must_use]
    pub fn is_ability_active(&self, uuid: Uuid, skill: SkillType, now_ms: i64) -> bool {
        let key = (uuid_to_dashed(uuid), skill);
        self.abilities
            .get(&key)
            .is_some_and(|st| st.expires_at_ms > now_ms)
    }

    /// Clears all active ability cooldowns for `uuid` (`/mcrefresh`).
    pub fn refresh_cooldowns(&self, uuid: Uuid) {
        let uid_str = uuid_to_dashed(uuid);
        self.abilities.retain(|(u, _), _| u != &uid_str);
        self.readied_abilities.remove(&uid_str);
    }

    /// Maps a held item key to the mcMMO skill whose active super-ability it readies.
    #[must_use]
    pub fn skill_for_tool(item_id: &str) -> Option<SkillType> {
        let name = item_id
            .trim()
            .strip_prefix("minecraft:")
            .unwrap_or(item_id.trim())
            .to_ascii_lowercase();
        if name.ends_with("_pickaxe") {
            Some(SkillType::Mining)
        } else if name.ends_with("_shovel") {
            Some(SkillType::Excavation)
        } else if name.ends_with("_axe") {
            Some(SkillType::Woodcutting)
        } else if name.ends_with("_hoe") {
            Some(SkillType::Herbalism)
        } else if name.ends_with("_sword") {
            Some(SkillType::Swords)
        } else if name.is_empty() || name == "air" {
            Some(SkillType::Unarmed)
        } else {
            None
        }
    }

    /// Marks `skill`'s super-ability readied for `window_ms` (e.g. 4000ms after right-click).
    /// Returns `Ok(true)` if newly readied, `Ok(false)` if already readied, or `Err(cd_secs)`.
    pub fn ready_ability(
        &self,
        uuid: Uuid,
        skill: SkillType,
        now_ms: i64,
        window_ms: i64,
    ) -> Result<bool, u64> {
        let cfg = self.config.read();
        if !cfg.abilities_enabled || skill.ability_name().is_none() {
            return Err(0);
        }
        drop(cfg);
        let uid_str = uuid_to_dashed(uuid);
        if let Some(existing) = self.abilities.get(&(uid_str.clone(), skill)) {
            if existing.expires_at_ms > now_ms {
                return Ok(false);
            }
            if existing.cooldown_until_ms > now_ms {
                let rem = ((existing.cooldown_until_ms - now_ms) + 999) / 1000;
                return Err(rem.max(1) as u64);
            }
        }
        if let Some(cur) = self.readied_abilities.get(&uid_str)
            && cur.0 == skill
            && cur.1 > now_ms
        {
            return Ok(false);
        }
        self.readied_abilities
            .insert(uid_str, (skill, now_ms.saturating_add(window_ms.max(1000))));
        Ok(true)
    }

    /// Consumes a readied ability matching `skill` (or `Woodcutting` -> `Axes` for axe combat)
    /// and activates it if valid. Returns `Ok(Some(duration_secs))` when activated,
    /// `Ok(None)` when nothing was readied, or `Err(remaining_cd_secs)`.
    pub fn consume_and_activate_readied(
        &self,
        uuid: Uuid,
        skill: SkillType,
        now_ms: i64,
    ) -> Result<Option<u64>, u64> {
        let uid_str = uuid_to_dashed(uuid);
        let Some(entry) = self.readied_abilities.get(&uid_str) else {
            return Ok(None);
        };
        let (readied_skill, until) = *entry.value();
        drop(entry);
        if until <= now_ms {
            self.readied_abilities.remove(&uid_str);
            return Ok(None);
        }
        let matches = readied_skill == skill
            || (readied_skill == SkillType::Woodcutting && skill == SkillType::Axes);
        if !matches {
            return Ok(None);
        }
        self.readied_abilities.remove(&uid_str);
        self.try_activate_ability(uuid, skill, now_ms).map(Some)
    }

    /// Lists remaining cooldown seconds for all active/cooling abilities of `uuid`.
    #[must_use]
    pub fn ability_cooldowns(&self, uuid: Uuid, now_ms: i64) -> Vec<(SkillType, u64, bool)> {
        let uid_str = uuid_to_dashed(uuid);
        let mut out = Vec::new();
        for skill in SkillType::ALL {
            if skill.ability_name().is_none() {
                continue;
            }
            if let Some(st) = self.abilities.get(&(uid_str.clone(), skill)) {
                let active = st.expires_at_ms > now_ms;
                let cd_rem = if st.cooldown_until_ms > now_ms {
                    (((st.cooldown_until_ms - now_ms) + 999) / 1000) as u64
                } else {
                    0
                };
                if active || cd_rem > 0 {
                    out.push((skill, cd_rem, active));
                }
            }
        }
        out
    }

    // -------------------------------------------------------------------------
    // Party CRUD & XP Sharing
    // -------------------------------------------------------------------------

    /// Returns the display name of the player's party, if any.
    #[must_use]
    pub fn get_party_name(&self, uuid: Uuid) -> Option<String> {
        let key = uuid_to_dashed(uuid);
        let party_key = self.player_party.get(&key)?;
        self.parties
            .read()
            .get(party_key.value())
            .map(|p| p.name.clone())
    }

    /// Returns cloned party data for a player.
    #[must_use]
    pub fn get_player_party(&self, uuid: Uuid) -> Option<PartyData> {
        let key = uuid_to_dashed(uuid);
        let party_key = self.player_party.get(&key)?;
        self.parties.read().get(party_key.value()).cloned()
    }

    /// Returns whether `uuid` is leader of their party.
    #[must_use]
    pub fn is_party_leader(&self, uuid: Uuid) -> bool {
        let key = uuid_to_dashed(uuid);
        self.get_player_party(uuid)
            .is_some_and(|p| p.leader_uuid == key)
    }

    /// Lists all parties.
    #[must_use]
    pub fn list_parties(&self) -> Vec<PartyData> {
        let mut out: Vec<PartyData> = self.parties.read().values().cloned().collect();
        out.sort_by_key(|a| a.name.to_ascii_lowercase());
        out
    }

    /// Creates a new party with `leader` as founder.
    pub fn party_create(
        &self,
        leader: Uuid,
        leader_name: &str,
        party_name: &str,
    ) -> Result<PartyData, PartyError> {
        if !self.config.read().party_enabled {
            return Err(PartyError::Disabled);
        }
        let clean = party_name.trim();
        if clean.is_empty() || clean.len() > 24 || clean.contains(' ') {
            return Err(PartyError::InvalidName);
        }
        let leader_key = uuid_to_dashed(leader);
        if self.player_party.contains_key(&leader_key) {
            return Err(PartyError::AlreadyInParty);
        }
        let lower = clean.to_ascii_lowercase();
        let mut parties = self.parties.write();
        if parties.contains_key(&lower) {
            return Err(PartyError::NameTaken);
        }
        let mut members = HashSet::new();
        members.insert(leader_key.clone());
        let data = PartyData {
            name: clean.to_owned(),
            leader_uuid: leader_key.clone(),
            leader_name: leader_name.to_owned(),
            members,
            level: 1,
            xp: 0,
            password: None,
            locked: false,
        };
        parties.insert(lower.clone(), data.clone());
        self.player_party.insert(leader_key, lower);
        drop(parties);
        self.mark_dirty();
        Ok(data)
    }

    /// Invites `target` to `inviter`'s party.
    pub fn party_invite(&self, inviter: Uuid, target: Uuid) -> Result<String, PartyError> {
        if !self.config.read().party_enabled {
            return Err(PartyError::Disabled);
        }
        let inviter_key = uuid_to_dashed(inviter);
        let Some(party_key_ref) = self.player_party.get(&inviter_key) else {
            return Err(PartyError::NotInParty);
        };
        let party_key = party_key_ref.value().clone();
        drop(party_key_ref);

        let parties = self.parties.read();
        let Some(party) = parties.get(&party_key) else {
            return Err(PartyError::NotFound);
        };
        let max_size = self.config.read().party_max_size;
        if max_size > 0 && party.members.len() >= max_size as usize {
            return Err(PartyError::PartyFull);
        }
        let name = party.name.clone();
        drop(parties);

        let target_key = uuid_to_dashed(target);
        if self.player_party.contains_key(&target_key) {
            return Err(PartyError::AlreadyInParty);
        }
        self.invites.insert(target_key, party_key);
        Ok(name)
    }

    /// Joins a party by name (if unlocked or invited).
    pub fn party_join(&self, player: Uuid, party_name: &str) -> Result<PartyData, PartyError> {
        if !self.config.read().party_enabled {
            return Err(PartyError::Disabled);
        }
        let player_key = uuid_to_dashed(player);
        if self.player_party.contains_key(&player_key) {
            return Err(PartyError::AlreadyInParty);
        }
        let lower = party_name.trim().to_ascii_lowercase();
        let invited = self
            .invites
            .get(&player_key)
            .is_some_and(|p| *p.value() == lower);
        let mut parties = self.parties.write();
        let Some(party) = parties.get_mut(&lower) else {
            return Err(PartyError::NotFound);
        };
        if party.locked && !invited {
            return Err(PartyError::NotInvited);
        }
        let max_size = self.config.read().party_max_size;
        if max_size > 0 && party.members.len() >= max_size as usize {
            return Err(PartyError::PartyFull);
        }
        party.members.insert(player_key.clone());
        let cloned = party.clone();
        drop(parties);

        self.invites.remove(&player_key);
        self.player_party.insert(player_key, lower);
        self.mark_dirty();
        Ok(cloned)
    }

    /// Leaves the player's current party (disbands if last member, promotes next if leader).
    pub fn party_leave(&self, player: Uuid) -> Result<String, PartyError> {
        let player_key = uuid_to_dashed(player);
        let Some((_, party_key)) = self.player_party.remove(&player_key) else {
            return Err(PartyError::NotInParty);
        };
        self.party_chat_toggled.remove(&player_key);

        let mut parties = self.parties.write();
        let Some(party) = parties.get_mut(&party_key) else {
            return Err(PartyError::NotFound);
        };
        let name = party.name.clone();
        party.members.remove(&player_key);
        if party.members.is_empty() {
            parties.remove(&party_key);
        } else if party.leader_uuid == player_key
            && let Some(next_leader) = party.members.iter().next().cloned()
        {
            party.leader_uuid = next_leader.clone();
            if let Some(p) = self.profiles.get(&next_leader) {
                party.leader_name = p.username.clone();
            }
        }
        drop(parties);
        self.mark_dirty();
        Ok(name)
    }

    /// Kicks `target` from `leader`'s party.
    pub fn party_kick(&self, leader: Uuid, target: Uuid) -> Result<String, PartyError> {
        let leader_key = uuid_to_dashed(leader);
        let target_key = uuid_to_dashed(target);
        let Some(party_key_ref) = self.player_party.get(&leader_key) else {
            return Err(PartyError::NotInParty);
        };
        let party_key = party_key_ref.value().clone();
        drop(party_key_ref);

        let mut parties = self.parties.write();
        let Some(party) = parties.get_mut(&party_key) else {
            return Err(PartyError::NotFound);
        };
        if party.leader_uuid != leader_key {
            return Err(PartyError::NotLeader);
        }
        if !party.members.remove(&target_key) {
            return Err(PartyError::NotFound);
        }
        let name = party.name.clone();
        drop(parties);
        self.player_party.remove(&target_key);
        self.party_chat_toggled.remove(&target_key);
        self.mark_dirty();
        Ok(name)
    }

    /// Toggles `/party chat` mode for a player and returns the new state.
    pub fn toggle_party_chat(&self, player: Uuid) -> bool {
        let key = uuid_to_dashed(player);
        if self.party_chat_toggled.remove(&key).is_some() {
            false
        } else {
            self.party_chat_toggled.insert(key, ());
            true
        }
    }

    /// Returns whether `player` currently has party chat toggled on.
    #[must_use]
    pub fn is_party_chat_enabled(&self, player: Uuid) -> bool {
        self.party_chat_toggled
            .contains_key(&uuid_to_dashed(player))
    }

    /// Calculates party XP share per member using mcMMO's bonus formula.
    #[must_use]
    pub fn party_xp_share_amount(&self, base_xp: i64, member_count: usize) -> i64 {
        if member_count <= 1 || base_xp <= 0 {
            return base_xp.max(0);
        }
        let cfg = self.config.read();
        let bonus = (cfg.party_exp_share_bonus_base
            + (member_count.saturating_sub(2) as f64) * cfg.party_exp_share_bonus_increase)
            .min(cfg.party_exp_share_bonus_cap);
        let shared = ((base_xp as f64) * bonus) / (member_count as f64);
        // Never duplicate tiny XP grants (e.g. 1 XP block across 10 members).
        let max_per_member = base_xp;
        let val = shared.round().max(0.0) as i64;
        if val == 0 && base_xp >= member_count as i64 {
            1
        } else {
            val.min(max_per_member)
        }
    }
}
