//! Exact YAML persistence layer matching `PlayTime v3.4.1`:
//! - `data.yml` (root `<uuid>: <seconds>`, plus `names`, `daily`, `daily-date`, `afk`, `joins`, `first-join`)
//! - `daily-playtime.yml` (`dates: { 'YYYY-MM-DD': { '<uuid>': seconds } }`)
//! - `streaks-data.yml` (`players: { '<uuid>': { '<reward_id>': { days_played, last_date, last_claimed_date } } }`)
//! - `achieved-rewards.yml` (`players: { '<uuid>': { '<type>': [id, ...] } }`)
//! - `exclusions.yml` (`excluded: [uuid, ...]`)

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use serde_yaml::{Mapping, Value};
use uuid::Uuid;

use crate::config::RewardType;
use crate::error::PlayTimeError;
use crate::text::{now_ms, today_iso};

/// Live per-player runtime session state (not persisted directly; flushed into totals).
#[derive(Clone, Debug)]
pub struct SessionState {
    /// Player display name.
    pub name: String,
    /// Session start Unix timestamp (seconds).
    pub join_epoch_secs: i64,
    /// Seconds accumulated in the current login session.
    pub session_seconds: u64,
    /// Last activity timestamp (seconds) for AFK detection.
    pub last_active_secs: i64,
    /// Whether the player is currently considered AFK.
    pub is_afk: bool,
    /// Current world folder name.
    pub world: String,
}

/// Persisted progress for a single streak reward definition.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreakProgress {
    /// Number of consecutive days met.
    #[serde(default)]
    pub days_played: u64,
    /// Last ISO date (`YYYY-MM-DD`) that satisfied the daily minutes threshold.
    #[serde(default)]
    pub last_date: String,
    /// Last ISO date (`YYYY-MM-DD`) when this streak reward was claimed.
    #[serde(default)]
    pub last_claimed_date: String,
}

/// Leaderboard entry returned by `top`, `top_day`, `top_month`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopEntry {
    /// Player UUID.
    pub uuid: Uuid,
    /// Display name (falls back to shortened UUID if unknown).
    pub name: String,
    /// Playtime seconds.
    pub seconds: u64,
}

/// Snapshot of a player's playtime data for commands, GUIs, and placeholders.
#[derive(Clone, Debug, Default)]
pub struct PlayerSnapshot {
    /// Player UUID.
    pub uuid: Uuid,
    /// Known player name.
    pub name: String,
    /// Total playtime seconds.
    pub total_seconds: u64,
    /// Total AFK seconds.
    pub afk_seconds: u64,
    /// Today's playtime seconds.
    pub daily_seconds: u64,
    /// Current online session seconds.
    pub session_seconds: u64,
    /// Times joined.
    pub joins: u64,
    /// First join Unix epoch (milliseconds).
    pub first_join_ms: i64,
    /// Whether player is currently online.
    pub online: bool,
    /// Highest current consecutive streak days across all streak rewards.
    pub max_streak_days: u64,
}

impl PlayerSnapshot {
    /// Active (non-AFK) playtime seconds.
    #[must_use]
    pub const fn active_seconds(&self) -> u64 {
        self.total_seconds.saturating_sub(self.afk_seconds)
    }
}

/// Mutable inner store guarded by a `RwLock`.
#[derive(Debug, Default)]
struct StoreInner {
    totals: BTreeMap<Uuid, u64>,
    names: BTreeMap<Uuid, String>,
    daily: BTreeMap<Uuid, u64>,
    daily_dates: BTreeMap<Uuid, String>,
    afk: BTreeMap<Uuid, u64>,
    joins: BTreeMap<Uuid, u64>,
    first_joins: BTreeMap<Uuid, i64>,
    /// `daily-playtime.yml`: date (`YYYY-MM-DD`) -> uuid -> seconds.
    history: BTreeMap<String, BTreeMap<Uuid, u64>>,
    /// `streaks-data.yml`: uuid -> reward_id -> StreakProgress.
    streaks: BTreeMap<Uuid, BTreeMap<String, StreakProgress>>,
    /// `achieved-rewards.yml`: uuid -> RewardType -> set of reward ids.
    achieved: BTreeMap<Uuid, BTreeMap<RewardType, HashSet<String>>>,
    /// Last milestone count awarded for repeatable `Constant` rewards (persisted in `achieved-rewards.yml`).
    constant_counts: HashMap<(Uuid, String), u64>,
    /// `exclusions.yml`: excluded player UUIDs.
    exclusions: HashSet<Uuid>,
    /// Live online sessions.
    sessions: HashMap<Uuid, SessionState>,
    /// Pending clear-all-rewards confirmations: admin UUID -> target UUID.
    pending_clear: HashMap<Uuid, Uuid>,
    /// Monotonic mutation counter incremented on every state change.
    dirty_gen: u64,
    /// Value of `dirty_gen` last flushed to disk successfully.
    saved_gen: u64,
}

impl StoreInner {
    fn mark_dirty(&mut self) {
        self.dirty_gen = self.dirty_gen.wrapping_add(1);
    }

    fn is_dirty(&self) -> bool {
        self.dirty_gen != self.saved_gen
    }
}

/// Thread-safe YAML storage engine for `playtime`.
#[derive(Debug)]
pub struct PlayTimeStorage {
    dir: PathBuf,
    inner: RwLock<StoreInner>,
    save_lock: Mutex<()>,
}

impl PlayTimeStorage {
    /// Opens (or initializes) all 5 YAML data files in `dir`.
    pub fn open(dir: &Path) -> Result<Self, PlayTimeError> {
        let storage = Self {
            dir: dir.to_path_buf(),
            inner: RwLock::new(StoreInner::default()),
            save_lock: Mutex::new(()),
        };
        storage.load_all()?;
        Ok(storage)
    }

    /// Returns the backing directory path.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Reloads all YAML data files from disk.
    pub fn load_all(&self) -> Result<(), PlayTimeError> {
        let mut inner = self.inner.write();
        *inner = StoreInner::default();

        let data_path = self.dir.join("data.yml");
        if data_path.is_file() {
            load_data_yml(&data_path, &mut inner)?;
        }

        let daily_path = self.dir.join("daily-playtime.yml");
        if daily_path.is_file() {
            load_daily_playtime_yml(&daily_path, &mut inner)?;
        }

        let streaks_path = self.dir.join("streaks-data.yml");
        if streaks_path.is_file() {
            load_streaks_yml(&streaks_path, &mut inner)?;
        }

        let achieved_path = self.dir.join("achieved-rewards.yml");
        if achieved_path.is_file() {
            load_achieved_yml(&achieved_path, &mut inner)?;
        }

        let excl_path = self.dir.join("exclusions.yml");
        if excl_path.is_file() {
            load_exclusions_yml(&excl_path, &mut inner)?;
        }

        inner.dirty_gen = 0;
        inner.saved_gen = 0;
        Ok(())
    }

    /// Flushes all YAML data files to disk if modified (atomic write via unique temp file).
    pub fn save_if_dirty(&self) -> Result<(), PlayTimeError> {
        if !self.inner.read().is_dirty() {
            return Ok(());
        }
        self.save_all()
    }

    /// Unconditionally writes all 5 YAML data files to disk under a dedicated save lock.
    /// Aborts without touching disk if any serialization fails.
    pub fn save_all(&self) -> Result<(), PlayTimeError> {
        let _io_guard = self.save_lock.lock();
        fs::create_dir_all(&self.dir).map_err(|source| PlayTimeError::Io {
            path: self.dir.clone(),
            source,
        })?;

        let (snapshot_gen, data_yaml, daily_yaml, streaks_yaml, achieved_yaml, excl_yaml) = {
            let inner = self.inner.read();
            let snap_gen = inner.dirty_gen;
            let d = serialize_data_yml(&inner)?;
            let h = serialize_daily_playtime_yml(&inner)?;
            let s = serialize_streaks_yml(&inner)?;
            let a = serialize_achieved_yml(&inner)?;
            let e = serialize_exclusions_yml(&inner)?;
            (snap_gen, d, h, s, a, e)
        };

        write_atomic(&self.dir.join("data.yml"), &data_yaml)?;
        write_atomic(&self.dir.join("daily-playtime.yml"), &daily_yaml)?;
        write_atomic(&self.dir.join("streaks-data.yml"), &streaks_yaml)?;
        write_atomic(&self.dir.join("achieved-rewards.yml"), &achieved_yaml)?;
        write_atomic(&self.dir.join("exclusions.yml"), &excl_yaml)?;

        // Only mark saved up to the snapshot generation written; concurrent mutations remain dirty.
        let mut inner = self.inner.write();
        if inner.saved_gen < snapshot_gen {
            inner.saved_gen = snapshot_gen;
        }
        Ok(())
    }

    /// Number of tracked players in `data.yml`.
    #[must_use]
    pub fn player_count(&self) -> usize {
        self.inner.read().totals.len()
    }

    /// Number of date buckets loaded from `daily-playtime.yml`.
    #[must_use]
    pub fn daily_date_count(&self) -> usize {
        self.inner.read().history.len()
    }

    /// Number of excluded UUIDs.
    #[must_use]
    pub fn exclusion_count(&self) -> usize {
        self.inner.read().exclusions.len()
    }

    /// Returns `true` if `uuid` is excluded from playtime tracking/leaderboards.
    #[must_use]
    pub fn is_excluded(&self, uuid: Uuid) -> bool {
        self.inner.read().exclusions.contains(&uuid)
    }

    /// Marks a player as joined and initializes their session state.
    pub fn on_join(&self, uuid: Uuid, name: &str, world: &str, now_secs: i64) {
        let mut inner = self.inner.write();
        inner.names.insert(uuid, name.to_owned());
        inner.totals.entry(uuid).or_insert(0);
        let today = today_iso();
        if inner.daily_dates.get(&uuid).map(String::as_str) != Some(&today) {
            inner.daily_dates.insert(uuid, today);
            inner.daily.insert(uuid, 0);
        }
        *inner.joins.entry(uuid).or_insert(0) += 1;
        inner.first_joins.entry(uuid).or_insert_with(now_ms);
        inner.sessions.insert(
            uuid,
            SessionState {
                name: name.to_owned(),
                join_epoch_secs: now_secs,
                session_seconds: 0,
                last_active_secs: now_secs,
                is_afk: false,
                world: world.to_owned(),
            },
        );
        inner.mark_dirty();
    }

    /// Marks a player as left and removes their live session and any pending clear confirmation.
    pub fn on_leave(&self, uuid: Uuid) {
        let mut inner = self.inner.write();
        inner.sessions.remove(&uuid);
        inner.pending_clear.remove(&uuid);
    }

    /// Records player activity (resets AFK timer).
    pub fn mark_active(&self, uuid: Uuid, world: Option<&str>, now_secs: i64) {
        if let Some(s) = self.inner.write().sessions.get_mut(&uuid) {
            s.last_active_secs = now_secs;
            s.is_afk = false;
            if let Some(w) = world
                && s.world != w
            {
                s.world = w.to_owned();
            }
        }
    }

    /// Advances all online players by `delta_secs`, returning UUIDs of online players.
    pub fn tick_online(
        &self,
        delta_secs: u64,
        today: &str,
        now_secs: i64,
        afk_enabled: bool,
        afk_threshold_secs: u64,
        afk_worlds: &[String],
    ) -> Vec<Uuid> {
        let mut inner = self.inner.write();
        let uuids: Vec<Uuid> = inner.sessions.keys().copied().collect();
        for uuid in &uuids {
            if inner.exclusions.contains(uuid) {
                continue;
            }
            let is_afk = if let Some(s) = inner.sessions.get_mut(uuid) {
                s.session_seconds = s.session_seconds.saturating_add(delta_secs);
                let in_afk_world = afk_worlds.iter().any(|w| w.eq_ignore_ascii_case(&s.world));
                let idle_secs = now_secs.saturating_sub(s.last_active_secs).max(0) as u64;
                let afk_now = afk_enabled && (in_afk_world || idle_secs >= afk_threshold_secs);
                s.is_afk = afk_now;
                afk_now
            } else {
                false
            };

            *inner.totals.entry(*uuid).or_insert(0) += delta_secs;
            if is_afk {
                *inner.afk.entry(*uuid).or_insert(0) += delta_secs;
            }
            if inner.daily_dates.get(uuid).map(String::as_str) != Some(today) {
                inner.daily_dates.insert(*uuid, today.to_owned());
                inner.daily.insert(*uuid, 0);
            }
            *inner.daily.entry(*uuid).or_insert(0) += delta_secs;
            *inner
                .history
                .entry(today.to_owned())
                .or_default()
                .entry(*uuid)
                .or_insert(0) += delta_secs;
            inner.mark_dirty();
        }
        uuids
    }

    /// Resolves a player UUID by exact or case-insensitive name.
    #[must_use]
    pub fn find_uuid_by_name(&self, name: &str) -> Option<Uuid> {
        if let Ok(parsed) = Uuid::parse_str(name.trim()) {
            return Some(parsed);
        }
        let target = name.trim();
        let inner = self.inner.read();
        inner
            .names
            .iter()
            .find(|(_, n)| n.eq_ignore_ascii_case(target))
            .map(|(u, _)| *u)
    }

    /// Returns a snapshot of `uuid`'s playtime stats.
    #[must_use]
    pub fn snapshot(&self, uuid: Uuid) -> Option<PlayerSnapshot> {
        let inner = self.inner.read();
        let exists = inner.totals.contains_key(&uuid)
            || inner.names.contains_key(&uuid)
            || inner.sessions.contains_key(&uuid);
        if !exists {
            return None;
        }
        let total_seconds = inner.totals.get(&uuid).copied().unwrap_or(0);
        let afk_seconds = inner.afk.get(&uuid).copied().unwrap_or(0);
        let today = today_iso();
        let daily_seconds = if inner.daily_dates.get(&uuid).map(String::as_str) == Some(&today) {
            inner.daily.get(&uuid).copied().unwrap_or(0)
        } else {
            0
        };
        let session = inner.sessions.get(&uuid);
        let max_streak_days = inner
            .streaks
            .get(&uuid)
            .and_then(|m| m.values().map(|p| p.days_played).max())
            .unwrap_or(0);
        let name = inner
            .names
            .get(&uuid)
            .cloned()
            .unwrap_or_else(|| short_uuid(uuid));
        Some(PlayerSnapshot {
            uuid,
            name,
            total_seconds,
            afk_seconds,
            daily_seconds,
            session_seconds: session.map_or(0, |s| s.session_seconds),
            joins: inner.joins.get(&uuid).copied().unwrap_or(0),
            first_join_ms: inner.first_joins.get(&uuid).copied().unwrap_or(0),
            online: session.is_some(),
            max_streak_days,
        })
    }

    /// Returns top players sorted descending by overall playtime.
    #[must_use]
    pub fn top_overall(&self, limit: usize) -> Vec<TopEntry> {
        let inner = self.inner.read();
        let mut entries: Vec<TopEntry> = inner
            .totals
            .iter()
            .filter(|(u, _)| !inner.exclusions.contains(u))
            .map(|(u, secs)| TopEntry {
                uuid: *u,
                name: inner
                    .names
                    .get(u)
                    .cloned()
                    .unwrap_or_else(|| short_uuid(*u)),
                seconds: *secs,
            })
            .collect();
        sort_and_truncate(&mut entries, limit);
        entries
    }

    /// Returns top players for a specific ISO day (`YYYY-MM-DD`).
    #[must_use]
    pub fn top_day(&self, date: &str, limit: usize) -> Vec<TopEntry> {
        let inner = self.inner.read();
        let Some(day_map) = inner.history.get(date.trim()) else {
            return Vec::new();
        };
        let mut entries: Vec<TopEntry> = day_map
            .iter()
            .filter(|(u, _)| !inner.exclusions.contains(u))
            .map(|(u, secs)| TopEntry {
                uuid: *u,
                name: inner
                    .names
                    .get(u)
                    .cloned()
                    .unwrap_or_else(|| short_uuid(*u)),
                seconds: *secs,
            })
            .collect();
        sort_and_truncate(&mut entries, limit);
        entries
    }

    /// Returns top players aggregated across an ISO month (`YYYY-MM`).
    #[must_use]
    pub fn top_month(&self, month: &str, limit: usize) -> Vec<TopEntry> {
        let prefix = month.trim();
        let inner = self.inner.read();
        let mut agg: HashMap<Uuid, u64> = HashMap::new();
        for (date, day_map) in &inner.history {
            if date.starts_with(prefix) {
                for (u, secs) in day_map {
                    if !inner.exclusions.contains(u) {
                        *agg.entry(*u).or_insert(0) += *secs;
                    }
                }
            }
        }
        let mut entries: Vec<TopEntry> = agg
            .into_iter()
            .map(|(u, secs)| TopEntry {
                uuid: u,
                name: inner
                    .names
                    .get(&u)
                    .cloned()
                    .unwrap_or_else(|| short_uuid(u)),
                seconds: secs,
            })
            .collect();
        sort_and_truncate(&mut entries, limit);
        entries
    }

    /// Resets a player's total/daily/afk playtime to 0.
    pub fn reset_playtime(&self, uuid: Uuid) -> bool {
        let mut inner = self.inner.write();
        if !inner.totals.contains_key(&uuid) && !inner.names.contains_key(&uuid) {
            return false;
        }
        inner.totals.insert(uuid, 0);
        inner.daily.insert(uuid, 0);
        inner.afk.insert(uuid, 0);
        if let Some(s) = inner.sessions.get_mut(&uuid) {
            s.session_seconds = 0;
        }
        for day_map in inner.history.values_mut() {
            day_map.remove(&uuid);
        }
        inner.mark_dirty();
        true
    }

    /// Checks whether `uuid` has achieved reward `(rt, id)`.
    #[must_use]
    pub fn has_achieved(&self, uuid: Uuid, rt: RewardType, id: &str) -> bool {
        self.inner
            .read()
            .achieved
            .get(&uuid)
            .and_then(|m| m.get(&rt))
            .is_some_and(|set| set.contains(id))
    }

    /// Marks reward `(rt, id)` as achieved for `uuid`.
    pub fn mark_achieved(&self, uuid: Uuid, rt: RewardType, id: &str) {
        let mut inner = self.inner.write();
        inner
            .achieved
            .entry(uuid)
            .or_default()
            .entry(rt)
            .or_default()
            .insert(id.to_owned());
        inner.mark_dirty();
    }

    /// Returns the last claimed milestone count for a repeatable `Constant` reward.
    #[must_use]
    pub fn constant_claim_count(&self, uuid: Uuid, id: &str) -> u64 {
        self.inner
            .read()
            .constant_counts
            .get(&(uuid, id.to_owned()))
            .copied()
            .unwrap_or(0)
    }

    /// Updates the claimed milestone count for a repeatable `Constant` reward and marks dirty.
    pub fn set_constant_claim_count(&self, uuid: Uuid, id: &str, count: u64) {
        let mut inner = self.inner.write();
        inner
            .constant_counts
            .insert((uuid, id.to_owned()), count);
        inner.mark_dirty();
    }

    /// Atomically checks eligibility and records a reward claim under the write lock
    /// to prevent TOCTOU double-claims between rapid GUI clicks and auto-claim ticks.
    #[allow(clippy::too_many_arguments)]
    pub fn try_claim_reward(
        &self,
        uuid: Uuid,
        rt: RewardType,
        id: &str,
        total_seconds: u64,
        required_seconds: u64,
        streak_days_req: u64,
        reset_on_claim: bool,
        today: &str,
    ) -> Result<(), &'static str> {
        let mut inner = self.inner.write();
        match rt {
            RewardType::Constant => {
                let interval = required_seconds.max(1);
                let milestone = total_seconds / interval;
                let key = (uuid, id.to_owned());
                let prev = inner.constant_counts.get(&key).copied().unwrap_or(0);
                if milestone <= prev {
                    return Err("not-eligible");
                }
                inner.constant_counts.insert(key, milestone);
                inner.mark_dirty();
                Ok(())
            }
            RewardType::Streaks => {
                let already = inner
                    .achieved
                    .get(&uuid)
                    .and_then(|m| m.get(&RewardType::Streaks))
                    .is_some_and(|set| set.contains(id));
                if already && !reset_on_claim {
                    return Err("claimed");
                }
                let mut prog = inner
                    .streaks
                    .get(&uuid)
                    .and_then(|m| m.get(id))
                    .cloned()
                    .unwrap_or_default();
                if prog.days_played < streak_days_req.max(1) {
                    return Err("not-eligible");
                }
                if reset_on_claim {
                    prog = StreakProgress {
                        days_played: 0,
                        last_date: today.to_owned(),
                        last_claimed_date: today.to_owned(),
                    };
                    inner
                        .streaks
                        .entry(uuid)
                        .or_default()
                        .insert(id.to_owned(), prog);
                } else {
                    prog.last_claimed_date = today.to_owned();
                    inner
                        .streaks
                        .entry(uuid)
                        .or_default()
                        .insert(id.to_owned(), prog);
                    inner
                        .achieved
                        .entry(uuid)
                        .or_default()
                        .entry(RewardType::Streaks)
                        .or_default()
                        .insert(id.to_owned());
                }
                inner.mark_dirty();
                Ok(())
            }
            other => {
                let already = inner
                    .achieved
                    .get(&uuid)
                    .and_then(|m| m.get(&other))
                    .is_some_and(|set| set.contains(id));
                if already {
                    return Err("claimed");
                }
                inner
                    .achieved
                    .entry(uuid)
                    .or_default()
                    .entry(other)
                    .or_default()
                    .insert(id.to_owned());
                inner.mark_dirty();
                Ok(())
            }
        }
    }

    /// Returns the streak progress for `(uuid, id)`.
    #[must_use]
    pub fn streak_progress(&self, uuid: Uuid, id: &str) -> StreakProgress {
        self.inner
            .read()
            .streaks
            .get(&uuid)
            .and_then(|m| m.get(id))
            .cloned()
            .unwrap_or_default()
    }

    /// Updates streak progress for `(uuid, id)`.
    pub fn set_streak_progress(&self, uuid: Uuid, id: &str, progress: StreakProgress) {
        let mut inner = self.inner.write();
        inner
            .streaks
            .entry(uuid)
            .or_default()
            .insert(id.to_owned(), progress);
        inner.mark_dirty();
    }

    /// Returns all streak entries recorded for `uuid`.
    #[must_use]
    pub fn all_streaks(&self, uuid: Uuid) -> BTreeMap<String, StreakProgress> {
        self.inner
            .read()
            .streaks
            .get(&uuid)
            .cloned()
            .unwrap_or_default()
    }

    /// Clears rewards for `uuid` (all non-constant types when `rt` is `None`).
    pub fn clear_rewards(&self, uuid: Uuid, rt: Option<RewardType>) {
        let mut inner = self.inner.write();
        match rt {
            None => {
                if let Some(m) = inner.achieved.get_mut(&uuid) {
                    m.remove(&RewardType::Unique);
                    m.remove(&RewardType::Daily);
                    m.remove(&RewardType::Session);
                    m.remove(&RewardType::Streaks);
                }
                inner.streaks.remove(&uuid);
                inner.mark_dirty();
            }
            Some(RewardType::Constant) => {}
            Some(RewardType::Streaks) => {
                if let Some(m) = inner.achieved.get_mut(&uuid) {
                    m.remove(&RewardType::Streaks);
                }
                inner.streaks.remove(&uuid);
                inner.mark_dirty();
            }
            Some(other) => {
                if let Some(m) = inner.achieved.get_mut(&uuid) {
                    m.remove(&other);
                }
                inner.mark_dirty();
            }
        }
    }

    /// Stages a clear-all-rewards confirmation for `admin` -> `target`.
    /// Returns `false` if `target` is already pending confirmation for `admin`.
    pub fn stage_clear_confirm(&self, admin: Uuid, target: Uuid) -> bool {
        let mut inner = self.inner.write();
        if inner.pending_clear.get(&admin) == Some(&target) {
            return false;
        }
        inner.pending_clear.insert(admin, target);
        true
    }

    /// Consumes a staged clear-all-rewards confirmation.
    pub fn consume_clear_confirm(&self, admin: Uuid, target: Uuid) -> bool {
        let mut inner = self.inner.write();
        if inner.pending_clear.get(&admin) == Some(&target) {
            inner.pending_clear.remove(&admin);
            true
        } else {
            false
        }
    }

    /// Seeds a player record directly (used by unit tests).
    #[cfg(test)]
    pub fn seed_player(&self, uuid: Uuid, name: &str, total_secs: u64, daily_secs: u64) {
        let mut inner = self.inner.write();
        let today = today_iso();
        inner.names.insert(uuid, name.to_owned());
        inner.totals.insert(uuid, total_secs);
        inner.daily.insert(uuid, daily_secs);
        inner.daily_dates.insert(uuid, today.clone());
        inner
            .history
            .entry(today)
            .or_default()
            .insert(uuid, daily_secs);
        inner.mark_dirty();
    }
}

fn sort_and_truncate(entries: &mut Vec<TopEntry>, limit: usize) {
    entries.sort_by(|a, b| b.seconds.cmp(&a.seconds).then_with(|| a.name.cmp(&b.name)));
    if limit > 0 && entries.len() > limit {
        entries.truncate(limit);
    }
}

fn short_uuid(u: Uuid) -> String {
    let s = u.to_string();
    s.chars().take(8).collect()
}

fn read_yaml(path: &Path) -> Result<Value, PlayTimeError> {
    let raw = fs::read_to_string(path).map_err(|source| PlayTimeError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if raw.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_yaml::from_str(&raw).map_err(|source| PlayTimeError::Yaml {
        path: path.to_path_buf(),
        source,
    })
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn write_atomic(path: &Path, yaml: &str) -> Result<(), PlayTimeError> {
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let fname = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("data.yml");
    let tmp = path.with_file_name(format!("{fname}.{}.{seq}.tmp", std::process::id()));
    fs::write(&tmp, yaml).map_err(|source| PlayTimeError::Io {
        path: tmp.clone(),
        source,
    })?;
    if let Err(rename_err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(PlayTimeError::Io {
            path: path.to_path_buf(),
            source: rename_err,
        });
    }
    Ok(())
}

fn load_data_yml(path: &Path, inner: &mut StoreInner) -> Result<(), PlayTimeError> {
    let val = read_yaml(path)?;
    let Some(map) = val.as_mapping() else {
        return Ok(());
    };
    for (k, v) in map {
        let Some(key) = k.as_str() else { continue };
        match key {
            "names" => {
                if let Some(m) = v.as_mapping() {
                    for (uk, uv) in m {
                        if let (Some(us), Some(name)) = (uk.as_str(), uv.as_str())
                            && let Ok(u) = Uuid::parse_str(us)
                        {
                            inner.names.insert(u, name.to_owned());
                        }
                    }
                }
            }
            "daily" => {
                if let Some(m) = v.as_mapping() {
                    for (uk, uv) in m {
                        if let (Some(us), Some(secs)) = (uk.as_str(), uv.as_u64())
                            && let Ok(u) = Uuid::parse_str(us)
                        {
                            inner.daily.insert(u, secs);
                        }
                    }
                }
            }
            "daily-date" => {
                if let Some(m) = v.as_mapping() {
                    for (uk, uv) in m {
                        if let (Some(us), Some(ds)) = (uk.as_str(), uv.as_str())
                            && let Ok(u) = Uuid::parse_str(us)
                        {
                            inner.daily_dates.insert(u, ds.to_owned());
                        }
                    }
                }
            }
            "afk" => {
                if let Some(m) = v.as_mapping() {
                    for (uk, uv) in m {
                        if let (Some(us), Some(secs)) = (uk.as_str(), uv.as_u64())
                            && let Ok(u) = Uuid::parse_str(us)
                        {
                            inner.afk.insert(u, secs);
                        }
                    }
                }
            }
            "joins" => {
                if let Some(m) = v.as_mapping() {
                    for (uk, uv) in m {
                        if let (Some(us), Some(cnt)) = (uk.as_str(), uv.as_u64())
                            && let Ok(u) = Uuid::parse_str(us)
                        {
                            inner.joins.insert(u, cnt);
                        }
                    }
                }
            }
            "first-join" => {
                if let Some(m) = v.as_mapping() {
                    for (uk, uv) in m {
                        if let (Some(us), Some(ms)) = (uk.as_str(), uv.as_i64())
                            && let Ok(u) = Uuid::parse_str(us)
                        {
                            inner.first_joins.insert(u, ms);
                        }
                    }
                }
            }
            other => {
                if let Ok(u) = Uuid::parse_str(other)
                    && let Some(secs) = v.as_u64()
                {
                    inner.totals.insert(u, secs);
                }
            }
        }
    }
    Ok(())
}

fn serialize_data_yml(inner: &StoreInner) -> Result<String, PlayTimeError> {
    let mut root = Mapping::new();
    for (u, secs) in &inner.totals {
        root.insert(Value::String(u.to_string()), Value::Number((*secs).into()));
    }
    if !inner.names.is_empty() {
        let mut m = Mapping::new();
        for (u, name) in &inner.names {
            m.insert(Value::String(u.to_string()), Value::String(name.clone()));
        }
        root.insert(Value::String(String::from("names")), Value::Mapping(m));
    }
    if !inner.daily.is_empty() {
        let mut m = Mapping::new();
        for (u, secs) in &inner.daily {
            m.insert(Value::String(u.to_string()), Value::Number((*secs).into()));
        }
        root.insert(Value::String(String::from("daily")), Value::Mapping(m));
    }
    if !inner.daily_dates.is_empty() {
        let mut m = Mapping::new();
        for (u, ds) in &inner.daily_dates {
            m.insert(Value::String(u.to_string()), Value::String(ds.clone()));
        }
        root.insert(Value::String(String::from("daily-date")), Value::Mapping(m));
    }
    if !inner.afk.is_empty() {
        let mut m = Mapping::new();
        for (u, secs) in &inner.afk {
            m.insert(Value::String(u.to_string()), Value::Number((*secs).into()));
        }
        root.insert(Value::String(String::from("afk")), Value::Mapping(m));
    }
    if !inner.joins.is_empty() {
        let mut m = Mapping::new();
        for (u, cnt) in &inner.joins {
            m.insert(Value::String(u.to_string()), Value::Number((*cnt).into()));
        }
        root.insert(Value::String(String::from("joins")), Value::Mapping(m));
    }
    if !inner.first_joins.is_empty() {
        let mut m = Mapping::new();
        for (u, ms) in &inner.first_joins {
            m.insert(Value::String(u.to_string()), Value::Number((*ms).into()));
        }
        root.insert(Value::String(String::from("first-join")), Value::Mapping(m));
    }
    serde_yaml::to_string(&Value::Mapping(root)).map_err(|source| PlayTimeError::Yaml {
        path: PathBuf::from("data.yml"),
        source,
    })
}

fn load_daily_playtime_yml(path: &Path, inner: &mut StoreInner) -> Result<(), PlayTimeError> {
    let val = read_yaml(path)?;
    let Some(dates) = val.get("dates").and_then(Value::as_mapping) else {
        return Ok(());
    };
    for (dk, dv) in dates {
        let Some(date_str) = dk.as_str() else {
            continue;
        };
        let Some(um) = dv.as_mapping() else { continue };
        let entry = inner.history.entry(date_str.to_owned()).or_default();
        for (uk, uv) in um {
            if let (Some(us), Some(secs)) = (uk.as_str(), uv.as_u64())
                && let Ok(u) = Uuid::parse_str(us)
            {
                entry.insert(u, secs);
            }
        }
    }
    Ok(())
}

fn serialize_daily_playtime_yml(inner: &StoreInner) -> Result<String, PlayTimeError> {
    let mut dates_map = Mapping::new();
    for (date, um) in &inner.history {
        let mut m = Mapping::new();
        for (u, secs) in um {
            m.insert(Value::String(u.to_string()), Value::Number((*secs).into()));
        }
        dates_map.insert(Value::String(date.clone()), Value::Mapping(m));
    }
    let mut root = Mapping::new();
    root.insert(Value::String(String::from("dates")), Value::Mapping(dates_map));
    serde_yaml::to_string(&Value::Mapping(root)).map_err(|source| PlayTimeError::Yaml {
        path: PathBuf::from("daily-playtime.yml"),
        source,
    })
}

fn load_streaks_yml(path: &Path, inner: &mut StoreInner) -> Result<(), PlayTimeError> {
    let val = read_yaml(path)?;
    let Some(players) = val
        .get("players")
        .and_then(Value::as_mapping)
        .or_else(|| val.as_mapping())
    else {
        return Ok(());
    };
    for (uk, uv) in players {
        let Some(us) = uk.as_str() else { continue };
        let Ok(u) = Uuid::parse_str(us) else { continue };
        let Some(rm) = uv.as_mapping() else { continue };
        let entry = inner.streaks.entry(u).or_default();
        for (rk, rv) in rm {
            if let Some(id) = rk.as_str()
                && let Ok(prog) = serde_yaml::from_value::<StreakProgress>(rv.clone())
            {
                entry.insert(id.to_owned(), prog);
            }
        }
    }
    Ok(())
}

fn serialize_streaks_yml(inner: &StoreInner) -> Result<String, PlayTimeError> {
    let mut players_map = Mapping::new();
    for (u, rm) in &inner.streaks {
        let mut m = Mapping::new();
        for (id, prog) in rm {
            if let Ok(v) = serde_yaml::to_value(prog) {
                m.insert(Value::String(id.clone()), v);
            }
        }
        players_map.insert(Value::String(u.to_string()), Value::Mapping(m));
    }
    let mut root = Mapping::new();
    root.insert(
        Value::String(String::from("players")),
        Value::Mapping(players_map),
    );
    serde_yaml::to_string(&Value::Mapping(root)).map_err(|source| PlayTimeError::Yaml {
        path: PathBuf::from("streaks-data.yml"),
        source,
    })
}

fn load_achieved_yml(path: &Path, inner: &mut StoreInner) -> Result<(), PlayTimeError> {
    let val = read_yaml(path)?;
    if let Some(cc) = val.get("constant_counts").and_then(Value::as_mapping) {
        for (uk, uv) in cc {
            let Some(us) = uk.as_str() else { continue };
            let Ok(u) = Uuid::parse_str(us) else { continue };
            let Some(rm) = uv.as_mapping() else { continue };
            for (rk, rv) in rm {
                if let (Some(id), Some(cnt)) = (rk.as_str(), rv.as_u64()) {
                    inner.constant_counts.insert((u, id.to_owned()), cnt);
                }
            }
        }
    }
    let Some(players) = val
        .get("players")
        .and_then(Value::as_mapping)
        .or_else(|| val.as_mapping())
    else {
        return Ok(());
    };
    for (uk, uv) in players {
        let Some(us) = uk.as_str() else { continue };
        let Ok(u) = Uuid::parse_str(us) else { continue };
        let Some(tm) = uv.as_mapping() else { continue };
        let entry = inner.achieved.entry(u).or_default();
        for (tk, tv) in tm {
            if let Some(ts) = tk.as_str()
                && let Some(rt) = RewardType::parse(ts)
                && let Some(seq) = tv.as_sequence()
            {
                let set = entry.entry(rt).or_default();
                for item in seq {
                    if let Some(id) = item.as_str() {
                        set.insert(id.to_owned());
                    }
                }
            }
        }
    }
    Ok(())
}

fn serialize_achieved_yml(inner: &StoreInner) -> Result<String, PlayTimeError> {
    let mut players_map = Mapping::new();
    for (u, tm) in &inner.achieved {
        let mut m = Mapping::new();
        for (rt, set) in tm {
            let mut ids: Vec<&String> = set.iter().collect();
            ids.sort();
            let seq = ids.into_iter().map(|s| Value::String(s.clone())).collect();
            m.insert(Value::String(rt.as_str().to_owned()), Value::Sequence(seq));
        }
        players_map.insert(Value::String(u.to_string()), Value::Mapping(m));
    }
    let mut constant_map: BTreeMap<Uuid, BTreeMap<&str, u64>> = BTreeMap::new();
    for ((u, id), &cnt) in &inner.constant_counts {
        if cnt > 0 {
            constant_map.entry(*u).or_default().insert(id.as_str(), cnt);
        }
    }
    let mut cc_yaml = Mapping::new();
    for (u, rm) in constant_map {
        let mut m = Mapping::new();
        for (id, cnt) in rm {
            m.insert(Value::String(id.to_owned()), Value::Number(cnt.into()));
        }
        cc_yaml.insert(Value::String(u.to_string()), Value::Mapping(m));
    }
    let mut root = Mapping::new();
    root.insert(
        Value::String(String::from("players")),
        Value::Mapping(players_map),
    );
    if !cc_yaml.is_empty() {
        root.insert(
            Value::String(String::from("constant_counts")),
            Value::Mapping(cc_yaml),
        );
    }
    serde_yaml::to_string(&Value::Mapping(root)).map_err(|source| PlayTimeError::Yaml {
        path: PathBuf::from("achieved-rewards.yml"),
        source,
    })
}

fn load_exclusions_yml(path: &Path, inner: &mut StoreInner) -> Result<(), PlayTimeError> {
    let val = read_yaml(path)?;
    let seq_opt = val
        .get("excluded")
        .and_then(Value::as_sequence)
        .or_else(|| val.as_sequence());
    if let Some(seq) = seq_opt {
        for item in seq {
            if let Some(s) = item.as_str()
                && let Ok(u) = Uuid::parse_str(s.trim())
            {
                inner.exclusions.insert(u);
            }
        }
    }
    Ok(())
}

fn serialize_exclusions_yml(inner: &StoreInner) -> Result<String, PlayTimeError> {
    let mut ids: Vec<String> = inner.exclusions.iter().map(Uuid::to_string).collect();
    ids.sort();
    let seq = ids.into_iter().map(Value::String).collect();
    let mut root = Mapping::new();
    root.insert(Value::String(String::from("excluded")), Value::Sequence(seq));
    serde_yaml::to_string(&Value::Mapping(root)).map_err(|source| PlayTimeError::Yaml {
        path: PathBuf::from("exclusions.yml"),
        source,
    })
}
