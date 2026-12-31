//! Core stat allocation, hybrid passive scaling, anti-exploit milestone engine,
//! and attribute bonus calculation.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use dashmap::DashMap;
use parking_lot::RwLock;
use soulshale_plugin::abi::Uuid;

use crate::config::{ALL_SKILLS, ALL_STATS, LoadedBundle, normalize_skill_id, normalize_stat_id};
use crate::service::{HostRpgSkillsProvider, RpgSkillsProvider};
use crate::storage::{PlayerRecord, StatsStore, uuid_to_dashed};

/// Current epoch timestamp in milliseconds.
#[must_use]
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// Outcome of attempting to allocate points to a stat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AllocateResult {
    /// Successfully allocated `allocated` points.
    Ok {
        /// Canonical stat ID.
        stat_id: String,
        /// Points actually added (may be less than requested due to cap or available points).
        allocated: i32,
        /// New total allocated points for this stat.
        new_stat_points: i32,
        /// Remaining unspent points.
        available_remaining: i32,
    },
    /// Stat ID unknown or disabled.
    UnknownStat,
    /// Player has zero available points.
    NotEnoughPoints,
    /// Requested stat is already at its configured `max-points-cap`.
    CapReached {
        /// Canonical stat ID.
        stat_id: String,
        /// Configured cap.
        cap: i32,
    },
    /// Requested amount must be positive.
    InvalidAmount,
}

/// Newly claimed milestone award record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaimedMilestone {
    /// Uppercase skill name.
    pub skill: String,
    /// Milestone level reached.
    pub level: i32,
    /// Stat points granted.
    pub points: i32,
}

/// Computed stat breakdown for a single player and stat.
#[derive(Clone, Debug)]
pub struct StatBreakdown {
    /// Canonical uppercase stat ID.
    pub stat_id: String,
    /// Points allocated manually by the player.
    pub allocated_points: i32,
    /// Maximum allocatable points.
    pub max_cap: i32,
    /// Bonus from allocated points.
    pub allocated_bonus: f64,
    /// Passive bonus from `hybrid.yml` skill scaling.
    pub auto_bonus: f64,
    /// Clamped combined total bonus.
    pub total_bonus: f64,
}

/// Thread-safe core engine for `mcmmo-stats`.
#[derive(Debug)]
pub struct StatsEngine {
    data_dir: std::path::PathBuf,
    bundle: RwLock<Arc<LoadedBundle>>,
    store: Arc<StatsStore>,
    skills: Arc<dyn RpgSkillsProvider>,
    cache: DashMap<String, PlayerRecord>,
    /// Serializes per-player mutations (`allocate`, `reset`, `give`, `take`, `set`, `claim`, `sync`).
    mutate_lock: parking_lot::Mutex<()>,
}

impl StatsEngine {
    /// Initializes engine using live `data_dir` and `HostRpgSkillsProvider`.
    pub fn new(data_dir: std::path::PathBuf) -> Result<Self, String> {
        let config_dir = LoadedBundle::resolve_config_dir(&data_dir);
        let bundle = Arc::new(LoadedBundle::load_from_dir(&config_dir));
        let store = Arc::new(
            StatsStore::open(&bundle.db_path)
                .map_err(|e| format!("failed to open {}: {e}", bundle.db_path.display()))?,
        );
        Ok(Self {
            data_dir,
            bundle: RwLock::new(bundle),
            store,
            skills: Arc::new(HostRpgSkillsProvider),
            cache: DashMap::new(),
            mutate_lock: parking_lot::Mutex::new(()),
        })
    }

    /// Creates an engine with an explicit config dir, DB path, and custom `RpgSkillsProvider`.
    /// Ideal for isolated unit tests.
    pub fn with_components(
        config_dir: &Path,
        db_path: &Path,
        skills: Arc<dyn RpgSkillsProvider>,
    ) -> Result<Self, String> {
        let bundle = Arc::new(LoadedBundle::load_from_dir(config_dir));
        let store = Arc::new(
            StatsStore::open(db_path)
                .map_err(|e| format!("failed to open {}: {e}", db_path.display()))?,
        );
        Ok(Self {
            data_dir: config_dir.to_path_buf(),
            bundle: RwLock::new(bundle),
            store,
            skills,
            cache: DashMap::new(),
            mutate_lock: parking_lot::Mutex::new(()),
        })
    }

    /// Current config bundle snapshot.
    #[must_use]
    pub fn bundle(&self) -> Arc<LoadedBundle> {
        Arc::clone(&self.bundle.read())
    }

    /// Backing SQLite store handle.
    #[must_use]
    pub fn store(&self) -> &Arc<StatsStore> {
        &self.store
    }

    /// Active `RpgSkillsProvider` handle.
    #[must_use]
    pub fn skills(&self) -> &Arc<dyn RpgSkillsProvider> {
        &self.skills
    }

    /// Reloads all YAML configuration files from disk.
    pub fn reload(&self) -> Arc<LoadedBundle> {
        let config_dir = LoadedBundle::resolve_config_dir(&self.data_dir);
        let fresh = Arc::new(LoadedBundle::load_from_dir(&config_dir));
        *self.bundle.write() = Arc::clone(&fresh);
        fresh
    }

    /// Loads or initializes a player's record (checking memory cache, then SQLite).
    pub fn get_or_create_player(&self, uuid: Uuid, player_name: Option<&str>) -> PlayerRecord {
        let key = uuid_to_dashed(uuid);
        if let Some(mut entry) = self.cache.get_mut(&key) {
            if let Some(name) = player_name
                && !name.is_empty()
                && entry.player_name != name
            {
                entry.player_name = name.to_owned();
            }
            return entry.clone();
        }

        let mut rec = self
            .store
            .load_player(&key)
            .ok()
            .flatten()
            .unwrap_or_else(|| {
                let mut allocated = BTreeMap::new();
                for s in ALL_STATS {
                    allocated.insert((*s).to_owned(), 0);
                }
                PlayerRecord {
                    uuid: key.clone(),
                    player_name: player_name.unwrap_or("Unknown").to_owned(),
                    available_points: 0,
                    total_earned_points: 0,
                    last_updated: now_ms(),
                    allocated,
                    claimed_milestones: std::collections::BTreeSet::new(),
                }
            });

        if let Some(name) = player_name
            && !name.is_empty()
        {
            rec.player_name = name.to_owned();
        }
        for s in ALL_STATS {
            rec.allocated.entry((*s).to_owned()).or_insert(0);
        }
        self.cache.insert(key, rec.clone());
        rec
    }

    /// Flushes a single player record from cache to SQLite.
    pub fn flush_player(&self, uuid: Uuid) -> Result<(), String> {
        let key = uuid_to_dashed(uuid);
        if let Some(rec) = self.cache.get(&key).map(|e| e.clone()) {
            self.store
                .save_player(&rec)
                .map_err(|e| format!("failed to save player {key}: {e}"))?;
        }
        Ok(())
    }

    /// Flushes all cached players to SQLite, logging any persistence errors.
    pub fn flush_all(&self) {
        for entry in self.cache.iter() {
            if let Err(err) = self.store.save_player(entry.value()) {
                soulshale_plugin::warn!(
                    "mcmmo-stats: failed to flush player {}: {err}",
                    entry.key()
                );
            }
        }
    }

    /// Removes a player from the live cache only after persisting them successfully.
    pub fn unload_player(&self, uuid: Uuid) {
        let key = uuid_to_dashed(uuid);
        let rec_opt = self.cache.get(&key).map(|e| e.clone());
        if let Some(rec) = rec_opt {
            match self.store.save_player(&rec) {
                Ok(()) => {
                    self.cache.remove(&key);
                }
                Err(err) => {
                    soulshale_plugin::warn!(
                        "mcmmo-stats: failed to save player {key} on leave (kept in cache): {err}"
                    );
                }
            }
        }
    }

    /// Reads all 19 skill levels from `rpgskills.v1` (gracefully returning 0 when unavailable).
    #[must_use]
    pub fn read_skill_levels(&self, uuid: Uuid) -> BTreeMap<String, i32> {
        let mut map = BTreeMap::new();
        if !self.skills.is_available() {
            return map;
        }
        for skill in ALL_SKILLS {
            let lvl = self.skills.get_skill_level(uuid, skill).max(0);
            if lvl > 0 {
                map.insert((*skill).to_owned(), lvl);
            }
        }
        map
    }

    /// Player's total power level from `rpgskills.v1` (0 if unavailable).
    #[must_use]
    pub fn power_level(&self, uuid: Uuid) -> i32 {
        if !self.skills.is_available() {
            return 0;
        }
        self.skills.get_power_level(uuid).max(0)
    }

    /// Available unspent stat points for `uuid`.
    #[must_use]
    pub fn get_available_points(&self, uuid: Uuid) -> i32 {
        self.get_or_create_player(uuid, None).available_points
    }

    /// Lifetime earned stat points for `uuid`.
    #[must_use]
    pub fn get_total_points(&self, uuid: Uuid) -> i32 {
        self.get_or_create_player(uuid, None).total_earned_points
    }

    /// Allocated points for a single stat.
    #[must_use]
    pub fn get_allocated_stat(&self, uuid: Uuid, stat_id: &str) -> i32 {
        let key = normalize_stat_id(stat_id);
        self.get_or_create_player(uuid, None)
            .allocated
            .get(&key)
            .copied()
            .unwrap_or(0)
    }

    /// Computes full breakdown (allocated, passive auto, clamped total) for `stat_id`.
    #[must_use]
    pub fn stat_breakdown(
        &self,
        uuid: Uuid,
        stat_id: &str,
        skill_levels: &BTreeMap<String, i32>,
    ) -> Option<StatBreakdown> {
        let bundle = self.bundle();
        let def = bundle.stat(stat_id)?;
        let allocated_points = self.get_allocated_stat(uuid, &def.id);
        let allocated_bonus = def.allocated_bonus(allocated_points);
        let auto_bonus = bundle.hybrid.auto_bonus_for_stat(&def.id, skill_levels);
        let total_bonus = (allocated_bonus + auto_bonus).min(def.max_total_bonus.max(0.0));
        Some(StatBreakdown {
            stat_id: def.id.clone(),
            allocated_points,
            max_cap: def.max_points_cap,
            allocated_bonus,
            auto_bonus,
            total_bonus,
        })
    }

    /// Total effective bonus (allocated + passive) for `stat_id`.
    #[must_use]
    pub fn get_total_bonus(&self, uuid: Uuid, stat_id: &str) -> f64 {
        let skills = self.read_skill_levels(uuid);
        self.stat_breakdown(uuid, stat_id, &skills)
            .map_or(0.0, |b| b.total_bonus)
    }

    /// Computes all stat breakdowns for a player.
    #[must_use]
    pub fn all_breakdowns(&self, uuid: Uuid) -> Vec<StatBreakdown> {
        let bundle = self.bundle();
        let skills = self.read_skill_levels(uuid);
        bundle
            .stats
            .iter()
            .filter(|s| s.enabled)
            .filter_map(|s| self.stat_breakdown(uuid, &s.id, &skills))
            .collect()
    }

    /// Grants bonus points directly (admin `/mcmmostats give` or C-ABI service).
    pub fn give_points(
        &self,
        uuid: Uuid,
        player_name: Option<&str>,
        points: i32,
    ) -> Result<PlayerRecord, String> {
        if points <= 0 {
            return Err("points must be positive".to_owned());
        }
        let _mu = self.mutate_lock.lock();
        let mut rec = self.get_or_create_player(uuid, player_name);
        rec.available_points = rec.available_points.saturating_add(points);
        rec.total_earned_points = rec.total_earned_points.saturating_add(points);
        rec.last_updated = now_ms();
        let key = rec.uuid.clone();
        self.store
            .save_player(&rec)
            .map_err(|e| format!("failed to persist points: {e}"))?;
        self.cache.insert(key, rec.clone());
        Ok(rec)
    }

    /// Deducts up to `points` from a player's available points (clamped at 0).
    pub fn take_points(
        &self,
        uuid: Uuid,
        player_name: Option<&str>,
        points: i32,
    ) -> Result<(PlayerRecord, i32), String> {
        if points <= 0 {
            return Err("points must be positive".to_owned());
        }
        let _mu = self.mutate_lock.lock();
        let mut rec = self.get_or_create_player(uuid, player_name);
        let taken = points.min(rec.available_points.max(0));
        rec.available_points = (rec.available_points - taken).max(0);
        rec.last_updated = now_ms();
        let key = rec.uuid.clone();
        self.store
            .save_player(&rec)
            .map_err(|e| format!("failed to persist points: {e}"))?;
        self.cache.insert(key, rec.clone());
        Ok((rec, taken))
    }

    /// Sets a player's available points to `points` (`>= 0`).
    pub fn set_points(
        &self,
        uuid: Uuid,
        player_name: Option<&str>,
        points: i32,
    ) -> Result<PlayerRecord, String> {
        if points < 0 {
            return Err("points must be non-negative".to_owned());
        }
        let _mu = self.mutate_lock.lock();
        let mut rec = self.get_or_create_player(uuid, player_name);
        rec.available_points = points;
        rec.last_updated = now_ms();
        let key = rec.uuid.clone();
        self.store
            .save_player(&rec)
            .map_err(|e| format!("failed to persist points: {e}"))?;
        self.cache.insert(key, rec.clone());
        Ok(rec)
    }

    /// Synchronizes a player's mcMMO milestones and formula-expected points, returning total points awarded.
    pub fn sync_player(&self, uuid: Uuid, player_name: Option<&str>) -> Result<(i32, PlayerRecord), String> {
        if !self.skills.is_available() {
            return Err("rpgskills.v1 unavailable".to_owned());
        }
        let claimed = self.claim_milestones(uuid, player_name)?;
        let milestone_pts: i32 = claimed.iter().map(|c| c.points).sum();
        let expected = self.expected_formula_points(uuid);
        let mut rec = self.get_or_create_player(uuid, player_name);
        let formula_delta = (expected - rec.total_earned_points).max(0);
        if formula_delta > 0 {
            rec.available_points = rec.available_points.saturating_add(formula_delta);
            rec.total_earned_points = rec.total_earned_points.saturating_add(formula_delta);
            rec.last_updated = now_ms();
            let key = rec.uuid.clone();
            self.store
                .save_player(&rec)
                .map_err(|e| format!("failed to persist sync: {e}"))?;
            self.cache.insert(key, rec.clone());
        }
        Ok((milestone_pts + formula_delta, rec))
    }

    /// Lists all currently cached online player UUIDs and names for `/mcmmostats syncall`.
    #[must_use]
    pub fn cached_players(&self) -> Vec<(Uuid, String)> {
        self.cache
            .iter()
            .filter_map(|e| {
                let uuid = crate::storage::parse_uuid(&e.uuid)?;
                Some((uuid, e.player_name.clone()))
            })
            .collect()
    }

    /// Allocates up to `requested` points into `stat_id` (clamped by available points and cap).
    pub fn allocate(
        &self,
        uuid: Uuid,
        player_name: Option<&str>,
        stat_id: &str,
        requested: i32,
    ) -> Result<AllocateResult, String> {
        if requested <= 0 {
            return Ok(AllocateResult::InvalidAmount);
        }
        let bundle = self.bundle();
        let normalized = normalize_stat_id(stat_id);
        let Some(def) = bundle.stat(&normalized).filter(|s| s.enabled) else {
            return Ok(AllocateResult::UnknownStat);
        };

        let _mu = self.mutate_lock.lock();
        let mut rec = self.get_or_create_player(uuid, player_name);
        if rec.available_points <= 0 {
            return Ok(AllocateResult::NotEnoughPoints);
        }
        let current = rec.allocated.get(&def.id).copied().unwrap_or(0);
        if current >= def.max_points_cap {
            return Ok(AllocateResult::CapReached {
                stat_id: def.id.clone(),
                cap: def.max_points_cap,
            });
        }
        let room = (def.max_points_cap - current).max(0);
        let add = requested.min(rec.available_points).min(room);
        if add <= 0 {
            return Ok(AllocateResult::CapReached {
                stat_id: def.id.clone(),
                cap: def.max_points_cap,
            });
        }

        let new_pts = current + add;
        rec.allocated.insert(def.id.clone(), new_pts);
        rec.available_points -= add;
        rec.last_updated = now_ms();

        let key = rec.uuid.clone();
        self.store
            .save_player(&rec)
            .map_err(|e| format!("failed to persist allocation: {e}"))?;
        self.cache.insert(key, rec.clone());

        Ok(AllocateResult::Ok {
            stat_id: def.id.clone(),
            allocated: add,
            new_stat_points: new_pts,
            available_remaining: rec.available_points,
        })
    }

    /// Resets all allocated points back into `available_points`. Returns points refunded.
    pub fn reset_stats(&self, uuid: Uuid, player_name: Option<&str>) -> Result<i32, String> {
        let _mu = self.mutate_lock.lock();
        let mut rec = self.get_or_create_player(uuid, player_name);
        let refunded = rec.used_points();
        for pts in rec.allocated.values_mut() {
            *pts = 0;
        }
        rec.available_points = rec.available_points.saturating_add(refunded);
        rec.last_updated = now_ms();
        let key = rec.uuid.clone();
        self.store
            .save_player(&rec)
            .map_err(|e| format!("failed to persist reset: {e}"))?;
        self.cache.insert(key, rec);
        Ok(refunded)
    }

    /// Evaluates unclaimed `hybrid.yml` milestones against `rpgskills.v1` skill levels,
    /// atomically records newly claimed milestones in `mcmmostats_milestones`, and grants points.
    pub fn claim_milestones(
        &self,
        uuid: Uuid,
        player_name: Option<&str>,
    ) -> Result<Vec<ClaimedMilestone>, String> {
        let bundle = self.bundle();
        if !bundle.hybrid.milestones_enabled || !self.skills.is_available() {
            return Ok(Vec::new());
        }
        let skill_levels = self.read_skill_levels(uuid);
        let _mu = self.mutate_lock.lock();
        let mut rec = self.get_or_create_player(uuid, player_name);
        let mut candidates: Vec<(String, i32, i32)> = Vec::new();

        for (raw_skill, &skill_level) in &skill_levels {
            let skill = normalize_skill_id(raw_skill);
            for (&milestone_level, &reward_pts) in &bundle.hybrid.milestone_rewards {
                if skill_level < milestone_level || reward_pts <= 0 {
                    continue;
                }
                if rec.claimed_milestones.contains(&(skill.clone(), milestone_level)) {
                    continue;
                }
                candidates.push((skill.clone(), milestone_level, reward_pts));
            }
        }

        if candidates.is_empty() {
            return Ok(Vec::new());
        }

        rec.last_updated = now_ms();
        let awarded = self
            .store
            .claim_milestones_and_save(&rec, &candidates)
            .map_err(|e| format!("failed to claim milestones: {e}"))?;

        let mut total_points_awarded = 0i32;
        let mut claimed_now = Vec::with_capacity(awarded.len());
        for (skill, level, points) in awarded {
            rec.claimed_milestones.insert((skill.clone(), level));
            total_points_awarded = total_points_awarded.saturating_add(points);
            claimed_now.push(ClaimedMilestone {
                skill,
                level,
                points,
            });
        }

        if total_points_awarded > 0 {
            rec.available_points = rec.available_points.saturating_add(total_points_awarded);
            rec.total_earned_points = rec.total_earned_points.saturating_add(total_points_awarded);
            self.cache.insert(rec.uuid.clone(), rec);
        }

        Ok(claimed_now)
    }

    /// Computes expected skill-formula earned points from `config.yml -> mcmmo.formula`.
    #[must_use]
    pub fn expected_formula_points(&self, uuid: Uuid) -> i32 {
        let bundle = self.bundle();
        if !self.skills.is_available() {
            return 0;
        }
        if bundle.main.formula.use_power_level_only {
            let power = self.power_level(uuid);
            bundle.main.formula.points_for_skill_level(power)
        } else {
            self.read_skill_levels(uuid)
                .values()
                .map(|&lvl| bundle.main.formula.points_for_skill_level(lvl))
                .sum()
        }
    }

    /// Serializes a compact JSON summary of a player's stats for `mcmmostats.v1`.
    #[must_use]
    pub fn snapshot_json(&self, uuid: Uuid) -> String {
        let rec = self.get_or_create_player(uuid, None);
        let skills = self.read_skill_levels(uuid);
        let mut stats_obj = serde_json::Map::new();
        for s in ALL_STATS {
            let bd = self.stat_breakdown(uuid, s, &skills);
            let pts = rec.allocated.get(*s).copied().unwrap_or(0);
            let total = bd.map_or(0.0, |b| b.total_bonus);
            stats_obj.insert(
                (*s).to_owned(),
                serde_json::json!({ "points": pts, "total_bonus": total }),
            );
        }
        serde_json::json!({
            "uuid": rec.uuid,
            "player_name": rec.player_name,
            "available_points": rec.available_points,
            "used_points": rec.used_points(),
            "total_earned_points": rec.total_earned_points,
            "power_level": self.power_level(uuid),
            "stats": stats_obj,
        })
        .to_string()
    }
}
