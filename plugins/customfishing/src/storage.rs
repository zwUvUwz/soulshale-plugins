//! SQLite WAL persistence for `customfishing` player catch stats & fish journal.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use parking_lot::Mutex;
use rusqlite::{Connection, params};
use soulshale_plugin::abi::Uuid;

/// Aggregated catch stats for one player.
#[derive(Clone, Debug, Default)]
pub struct PlayerFishStats {
    /// Total fish caught.
    pub total_caught: u64,
    /// Distinct species caught.
    pub unique_species: usize,
    /// Personal largest fish (cm).
    pub max_size: f64,
    /// Per-species `(count, best_size_cm)`.
    pub by_species: BTreeMap<String, (u64, f64)>,
}

/// Thread-safe SQLite WAL storage for fishing stats and discovered species.
pub struct FishStorage {
    conn: Mutex<Connection>,
}

impl std::fmt::Debug for FishStorage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FishStorage").finish()
    }
}

impl FishStorage {
    /// Opens (or initializes) `data_dir/customfishing.db` in WAL mode.
    pub fn open(data_dir: &Path) -> rusqlite::Result<Self> {
        let _ = fs::create_dir_all(data_dir);
        let conn = Connection::open(data_dir.join("customfishing.db"))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        Self::init_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// In-memory database (unit tests / safe fallback).
    pub fn in_memory() -> rusqlite::Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn init_schema(conn: &Connection) -> rusqlite::Result<()> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS fish_journal (
                player_uuid TEXT NOT NULL,
                species_id TEXT NOT NULL,
                catch_count INTEGER NOT NULL DEFAULT 0,
                best_size REAL NOT NULL DEFAULT 0.0,
                PRIMARY KEY (player_uuid, species_id)
            );",
        )
    }

    /// Records a caught fish; returns `true` when `size_cm` beats the player's previous record.
    pub fn record_catch(&self, player: Uuid, species_id: &str, size_cm: f64) -> bool {
        let key = format!("{:016x}{:016x}", player.hi, player.lo);
        let guard = self.conn.lock();
        let prev_best: f64 = guard
            .query_row(
                "SELECT best_size FROM fish_journal WHERE player_uuid = ?1 AND species_id = ?2",
                params![key, species_id],
                |r| r.get(0),
            )
            .unwrap_or(0.0);
        let is_record = size_cm > prev_best;
        let next_best = prev_best.max(size_cm);
        if let Err(err) = guard.execute(
            "INSERT INTO fish_journal (player_uuid, species_id, catch_count, best_size)
             VALUES (?1, ?2, 1, ?3)
             ON CONFLICT(player_uuid, species_id) DO UPDATE SET
               catch_count = catch_count + 1,
               best_size = MAX(best_size, ?3)",
            params![key, species_id, next_best],
        ) {
            soulshale_plugin::warn!(
                "customfishing: failed to record catch {species_id} for {key}: {err}"
            );
            return false;
        }
        is_record
    }

    /// Returns how many times `player` has caught `species_id`.
    #[must_use]
    pub fn catch_count(&self, player: Uuid, species_id: &str) -> u64 {
        let key = format!("{:016x}{:016x}", player.hi, player.lo);
        let guard = self.conn.lock();
        guard
            .query_row(
                "SELECT catch_count FROM fish_journal WHERE player_uuid = ?1 AND species_id = ?2",
                params![key, species_id],
                |r| r.get::<_, i64>(0),
            )
            .ok()
            .map_or(0, |n| n.max(0) as u64)
    }

    /// Returns `true` if `player` has already discovered `species_id`.
    #[must_use]
    pub fn has_caught(&self, player: Uuid, species_id: &str) -> bool {
        self.catch_count(player, species_id) > 0
    }

    /// Loads full stats & per-species journal for `player`.
    #[must_use]
    pub fn stats(&self, player: Uuid) -> PlayerFishStats {
        let key = format!("{:016x}{:016x}", player.hi, player.lo);
        let guard = self.conn.lock();
        let mut out = PlayerFishStats::default();
        if let Ok(mut stmt) = guard.prepare(
            "SELECT species_id, catch_count, best_size FROM fish_journal WHERE player_uuid = ?1",
        ) && let Ok(rows) = stmt.query_map(params![key], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, f64>(2)?))
        }) {
            for row in rows.flatten() {
                let cnt = row.1.max(0) as u64;
                out.total_caught += cnt;
                if row.2 > out.max_size {
                    out.max_size = row.2;
                }
                out.by_species.insert(row.0, (cnt, row.2));
            }
        }
        out.unique_species = out.by_species.len();
        out
    }
}
