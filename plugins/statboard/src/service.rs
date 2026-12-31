//! Concurrent in-memory statistics cache, session playtime tracking, and batched SQLite flusher.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
#[cfg(test)]
use std::time::Duration;

use dashmap::DashMap;
use parking_lot::Mutex;
use uuid::Uuid;

use crate::error::StatError;
use crate::model::{
    BlockAction, ItemAction, MovementMode, PlayerStatistics, PlayerStatisticsSnapshot, TopEntry,
};
use crate::storage::StatsStorage;

/// Per-player runtime session state for movement mode and playtime delta.
#[derive(Clone, Debug)]
struct SessionState {
    sprinting: bool,
    sneaking: bool,
    last_y: Option<f64>,
    last_time: Instant,
}

impl SessionState {
    fn new(now: Instant) -> Self {
        Self {
            sprinting: false,
            sneaking: false,
            last_y: None,
            last_time: now,
        }
    }

    fn mode(&self) -> MovementMode {
        if self.sprinting {
            MovementMode::Sprint
        } else if self.sneaking {
            MovementMode::Sneak
        } else {
            MovementMode::Walk
        }
    }
}

/// Thread-safe statistics cache and persistence coordinator.
pub struct StatsService {
    storage: Arc<StatsStorage>,
    cache: DashMap<Uuid, (PlayerStatistics, u64)>,
    sessions: DashMap<Uuid, SessionState>,
    flush_lock: Mutex<()>,
    flushing: AtomicBool,
}

struct FlushingGuard<'a>(&'a AtomicBool);
impl Drop for FlushingGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl std::fmt::Debug for StatsService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StatsService")
            .field("cached_players", &self.cache.len())
            .field("online_sessions", &self.sessions.len())
            .finish_non_exhaustive()
    }
}

impl StatsService {
    /// Creates a new service backed by `storage`.
    pub fn new(storage: Arc<StatsStorage>) -> Self {
        Self {
            storage,
            cache: DashMap::new(),
            sessions: DashMap::new(),
            flush_lock: Mutex::new(()),
            flushing: AtomicBool::new(false),
        }
    }

    /// Returns a handle to the underlying SQLite storage.
    pub fn storage(&self) -> &Arc<StatsStorage> {
        &self.storage
    }

    /// Ensures the player is loaded into the cache (from SQLite or newly created).
    pub fn load_or_create(&self, uuid: Uuid, name: &str) {
        if let Some(mut entry) = self.cache.get_mut(&uuid) {
            entry.0.update_name(name);
            entry.1 = entry.1.wrapping_add(1);
            return;
        }
        let loaded = self.storage.load_player(uuid).ok().flatten();
        let mut stats = loaded.unwrap_or_else(|| PlayerStatistics::new(uuid, name));
        stats.update_name(name);
        self.cache.insert(uuid, (stats, 0));
    }

    /// Handles a player joining: loads stats, increments join count, starts playtime clock.
    pub fn on_join(&self, uuid: Uuid, name: &str) {
        self.load_or_create(uuid, name);
        if let Some(mut entry) = self.cache.get_mut(&uuid) {
            entry.0.increment_join();
            entry.1 = entry.1.wrapping_add(1);
        }
        self.sessions.insert(uuid, SessionState::new(Instant::now()));
    }

    /// Handles a player leaving: commits elapsed playtime, removes session, flushes, and evicts if clean.
    pub fn on_leave(&self, uuid: Uuid) {
        self.commit_playtime(uuid, Instant::now());
        self.sessions.remove(&uuid);
        let snap_opt = self.cache.get(&uuid).and_then(|entry| {
            entry.0.dirty.then(|| (entry.0.snapshot(), entry.1))
        });
        if let Some((snap, snap_gen)) = snap_opt {
            match self.storage.flush_batch(&[snap]) {
                Ok(_) => {
                    let remove = if let Some(mut e) = self.cache.get_mut(&uuid) {
                        if e.1 == snap_gen {
                            e.0.dirty = false;
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                    if remove {
                        self.cache.remove(&uuid);
                    }
                }
                Err(err) => {
                    soulshale_plugin::warn!("statboard: failed to flush player {uuid} on leave: {err}");
                }
            }
        } else {
            // Evict clean offline entry to bound memory.
            self.cache.remove(&uuid);
        }
    }

    /// Updates sprint state for a player.
    pub fn set_sprinting(&self, uuid: Uuid, on: bool) {
        let mut session = self
            .sessions
            .entry(uuid)
            .or_insert_with(|| SessionState::new(Instant::now()));
        session.sprinting = on;
    }

    /// Updates sneak state for a player.
    pub fn set_sneaking(&self, uuid: Uuid, on: bool) {
        let mut session = self
            .sessions
            .entry(uuid)
            .or_insert_with(|| SessionState::new(Instant::now()));
        session.sneaking = on;
    }

    /// Records a movement delta between two positions.
    #[allow(clippy::too_many_arguments)]
    pub fn record_move(
        &self,
        uuid: Uuid,
        from_x: f64,
        from_y: f64,
        from_z: f64,
        to_x: f64,
        to_y: f64,
        to_z: f64,
    ) {
        let dx = to_x - from_x;
        let dy = to_y - from_y;
        let dz = to_z - from_z;
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();

        let (mode, jumped) = {
            let mut session = self
                .sessions
                .entry(uuid)
                .or_insert_with(|| SessionState::new(Instant::now()));
            let jumped = if let Some(prev_y) = session.last_y {
                dy > 0.35 && (to_y - prev_y) > 0.35
            } else {
                false
            };
            session.last_y = Some(to_y);
            (session.mode(), jumped)
        };

        self.ensure_cached(uuid);
        if let Some(mut entry) = self.cache.get_mut(&uuid) {
            entry.0.add_distance(mode, dist);
            if jumped {
                entry.0.increment_jump();
            }
            entry.1 = entry.1.wrapping_add(1);
        }
    }

    /// Records a block break or place action.
    pub fn record_block(&self, uuid: Uuid, action: BlockAction, material: &str) {
        self.ensure_cached(uuid);
        if let Some(mut entry) = self.cache.get_mut(&uuid) {
            entry.0.record_block(action, material);
            entry.1 = entry.1.wrapping_add(1);
        }
    }

    /// Records a block or item interaction key.
    pub fn record_interaction(&self, uuid: Uuid, key: &str) {
        self.ensure_cached(uuid);
        if let Some(mut entry) = self.cache.get_mut(&uuid) {
            entry.0.record_interaction(key);
            entry.1 = entry.1.wrapping_add(1);
        }
    }

    /// Records an entity kill by a player.
    pub fn record_entity_kill(&self, uuid: Uuid, entity: &str) {
        self.ensure_cached(uuid);
        if let Some(mut entry) = self.cache.get_mut(&uuid) {
            entry.0.record_entity_kill(entity);
            entry.1 = entry.1.wrapping_add(1);
        }
    }

    /// Records an item craft, drop, or pickup event.
    pub fn record_item(&self, uuid: Uuid, action: ItemAction, material: &str, amount: i64) {
        self.ensure_cached(uuid);
        if let Some(mut entry) = self.cache.get_mut(&uuid) {
            entry.0.record_item(action, material, amount);
            entry.1 = entry.1.wrapping_add(1);
        }
    }

    /// Records a player death.
    pub fn record_death(&self, uuid: Uuid) {
        self.ensure_cached(uuid);
        if let Some(mut entry) = self.cache.get_mut(&uuid) {
            entry.0.increment_death();
            entry.1 = entry.1.wrapping_add(1);
        }
    }

    /// Commits elapsed playtime for a single online player.
    pub fn commit_playtime(&self, uuid: Uuid, now: Instant) {
        let delta_ms = if let Some(mut session) = self.sessions.get_mut(&uuid) {
            let elapsed = now.saturating_duration_since(session.last_time);
            session.last_time = now;
            elapsed.as_millis().min(i64::MAX as u128) as i64
        } else {
            return;
        };
        if delta_ms > 0
            && let Some(mut entry) = self.cache.get_mut(&uuid)
        {
            entry.0.add_play_time_ms(delta_ms);
            entry.1 = entry.1.wrapping_add(1);
        }
    }

    /// Commits playtime for all online sessions.
    pub fn commit_all_playtime(&self) {
        let now = Instant::now();
        let uuids: Vec<Uuid> = self.sessions.iter().map(|e| *e.key()).collect();
        for uuid in uuids {
            self.commit_playtime(uuid, now);
        }
    }

    /// Returns a fresh snapshot for a player (cache first, then SQLite; does NOT leak offline entries).
    pub fn snapshot(&self, uuid: Uuid) -> Option<PlayerStatisticsSnapshot> {
        self.commit_playtime(uuid, Instant::now());
        if let Some(entry) = self.cache.get(&uuid) {
            return Some(entry.0.snapshot());
        }
        let loaded = self.storage.load_player(uuid).ok().flatten()?;
        Some(loaded.snapshot())
    }

    /// Resolves a player snapshot by username (checks cache then SQLite).
    pub fn snapshot_by_name(&self, name: &str) -> Option<PlayerStatisticsSnapshot> {
        let lower = name.to_ascii_lowercase();
        let cached_uuid = self
            .cache
            .iter()
            .find(|e| e.value().0.name.to_ascii_lowercase() == lower)
            .map(|e| *e.key());
        if let Some(uuid) = cached_uuid {
            return self.snapshot(uuid);
        }
        let uuid = self.storage.find_uuid_by_name(name).ok().flatten()?;
        self.snapshot(uuid)
    }

    /// Queries the top `limit` players for a given metric.
    pub fn top_players(&self, metric: &str, limit: usize) -> Result<Vec<TopEntry>, StatError> {
        self.storage.top_players(metric, limit)
    }

    /// Flushes all dirty cached players to SQLite in a single transaction.
    /// Uses an RAII drop guard for `flushing` and generation tracking to preserve concurrent updates.
    pub fn flush_dirty(&self) -> Result<usize, StatError> {
        if self.flushing.swap(true, Ordering::AcqRel) {
            return Ok(0);
        }
        let _flushing_guard = FlushingGuard(&self.flushing);
        let _guard = self.flush_lock.lock();
        self.commit_all_playtime();

        let mut dirty_ids: Vec<(Uuid, u64)> = Vec::new();
        let mut batch = Vec::new();
        for entry in self.cache.iter() {
            if entry.value().0.dirty {
                dirty_ids.push((*entry.key(), entry.value().1));
                batch.push(entry.value().0.snapshot());
            }
        }

        if batch.is_empty() {
            return Ok(0);
        }
        let written = self.storage.flush_batch(&batch)?;
        for (uuid, snap_gen) in dirty_ids {
            let mut evict = false;
            if let Some(mut entry) = self.cache.get_mut(&uuid)
                && entry.1 == snap_gen
            {
                entry.0.dirty = false;
                evict = !self.sessions.contains_key(&uuid);
            }
            if evict {
                self.cache.remove(&uuid);
            }
        }
        Ok(written)
    }

    /// Number of cached players.
    pub fn cached_count(&self) -> usize {
        self.cache.len()
    }

    /// Number of active online sessions.
    pub fn online_count(&self) -> usize {
        self.sessions.len()
    }

    /// Helper for tests: returns elapsed duration since session start.
    #[cfg(test)]
    pub fn age_session(&self, uuid: Uuid, by: Duration) {
        if let Some(mut s) = self.sessions.get_mut(&uuid) {
            s.last_time = s.last_time.checked_sub(by).unwrap_or(s.last_time);
        }
    }

    fn ensure_cached(&self, uuid: Uuid) {
        if !self.cache.contains_key(&uuid) {
            let loaded = self.storage.load_player(uuid).ok().flatten();
            let stats = loaded.unwrap_or_else(|| PlayerStatistics::new(uuid, "Unknown"));
            self.cache.insert(uuid, (stats, 0));
        }
    }
}
