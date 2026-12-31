//! SQLite WAL persistence matching the exact `McMmoStats` schema:
//! - `mcmmostats_players`
//! - `mcmmostats_stats`
//! - `mcmmostats_milestones`

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use parking_lot::Mutex;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use soulshale_plugin::abi::Uuid;

use crate::config::ALL_STATS;

/// Exact DDL for `mcmmostats_players`.
pub const DDL_PLAYERS: &str = "CREATE TABLE IF NOT EXISTS mcmmostats_players (
    uuid VARCHAR(36) PRIMARY KEY,
    player_name VARCHAR(64) NOT NULL,
    available_points INTEGER NOT NULL DEFAULT 0,
    total_earned_points INTEGER NOT NULL DEFAULT 0,
    last_updated BIGINT NOT NULL
)";

/// Exact DDL for `mcmmostats_stats`.
pub const DDL_STATS: &str = "CREATE TABLE IF NOT EXISTS mcmmostats_stats (
    uuid VARCHAR(36) NOT NULL,
    stat_type VARCHAR(32) NOT NULL,
    allocated_points INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (uuid, stat_type),
    FOREIGN KEY (uuid) REFERENCES mcmmostats_players(uuid) ON DELETE CASCADE
)";

/// Exact DDL for `mcmmostats_milestones`.
pub const DDL_MILESTONES: &str = "CREATE TABLE IF NOT EXISTS mcmmostats_milestones (
    uuid VARCHAR(36) NOT NULL,
    skill_name VARCHAR(32) NOT NULL,
    milestone_level INT NOT NULL,
    claimed_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (uuid, skill_name, milestone_level)
)";

/// Converts a Soulshale [`Uuid`] to canonical hyphenated lowercase string.
#[must_use]
pub fn uuid_to_dashed(uuid: Uuid) -> String {
    let mut b = [0u8; 16];
    b[0..8].copy_from_slice(&uuid.hi.to_be_bytes());
    b[8..16].copy_from_slice(&uuid.lo.to_be_bytes());
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13],
        b[14], b[15]
    )
}

/// Parses a hyphenated UUID string into a Soulshale [`Uuid`].
#[must_use]
pub fn parse_uuid(s: &str) -> Option<Uuid> {
    let hex: String = s.chars().filter(|c| *c != '-').collect();
    if hex.len() != 32 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let hi = u64::from_str_radix(&hex[0..16], 16).ok()?;
    let lo = u64::from_str_radix(&hex[16..32], 16).ok()?;
    Some(Uuid { hi, lo })
}

/// Stored player row (`mcmmostats_players` + `mcmmostats_stats` + `mcmmostats_milestones`).
#[derive(Clone, Debug, Default)]
pub struct PlayerRecord {
    /// Hyphenated UUID string.
    pub uuid: String,
    /// Last known player name.
    pub player_name: String,
    /// Unspent stat points.
    pub available_points: i32,
    /// Lifetime earned stat points.
    pub total_earned_points: i32,
    /// Last update epoch milliseconds.
    pub last_updated: i64,
    /// Allocated points per uppercase stat ID.
    pub allocated: BTreeMap<String, i32>,
    /// Claimed `(skill_name, milestone_level)` pairs.
    pub claimed_milestones: BTreeSet<(String, i32)>,
}

impl PlayerRecord {
    /// Sum of all allocated stat points.
    #[must_use]
    pub fn used_points(&self) -> i32 {
        self.allocated.values().copied().filter(|&v| v > 0).sum()
    }
}

/// Thread-safe SQLite WAL storage wrapper.
#[derive(Debug)]
pub struct StatsStore {
    conn: Mutex<Connection>,
}

impl StatsStore {
    /// Opens (or creates) `db_path` in WAL mode with exact `McMmoStats` schema and indexes.
    pub fn open(db_path: &Path) -> rusqlite::Result<Self> {
        if let Some(parent) = db_path.parent()
            && !parent.as_os_str().is_empty()
            && let Err(err) = fs::create_dir_all(parent)
        {
            soulshale_plugin::warn!("mcmmo-stats: failed to create dir {}: {err}", parent.display());
        }
        let conn = Connection::open(db_path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;",
        )?;
        conn.execute_batch(DDL_PLAYERS)?;
        conn.execute_batch(DDL_STATS)?;
        conn.execute_batch(DDL_MILESTONES)?;
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_mcmmostats_stats_uuid ON mcmmostats_stats(uuid);
             CREATE INDEX IF NOT EXISTS idx_mcmmostats_stats_leaderboard ON mcmmostats_stats(stat_type, allocated_points DESC);
             CREATE INDEX IF NOT EXISTS idx_mcmmostats_players_total ON mcmmostats_players(total_earned_points DESC);
             CREATE INDEX IF NOT EXISTS idx_mcmmostats_players_available ON mcmmostats_players(available_points DESC);
             CREATE INDEX IF NOT EXISTS idx_mcmmostats_milestones_uuid ON mcmmostats_milestones(uuid);",
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Opens an existing SQLite database strictly read-only (for verification tests).
    pub fn open_read_only(db_path: &Path) -> rusqlite::Result<Self> {
        let conn = Connection::open_with_flags(
            db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Total rows in `mcmmostats_players`.
    pub fn count_players(&self) -> rusqlite::Result<i64> {
        self.conn
            .lock()
            .query_row("SELECT COUNT(*) FROM mcmmostats_players", [], |r| r.get(0))
    }

    /// Total rows in `mcmmostats_stats`.
    pub fn count_stats(&self) -> rusqlite::Result<i64> {
        self.conn
            .lock()
            .query_row("SELECT COUNT(*) FROM mcmmostats_stats", [], |r| r.get(0))
    }

    /// Total rows in `mcmmostats_milestones`.
    pub fn count_milestones(&self) -> rusqlite::Result<i64> {
        self.conn
            .lock()
            .query_row("SELECT COUNT(*) FROM mcmmostats_milestones", [], |r| r.get(0))
    }

    /// Finds a player's UUID string by exact (case-insensitive) name.
    pub fn find_uuid_by_name(&self, name: &str) -> rusqlite::Result<Option<String>> {
        self.conn
            .lock()
            .query_row(
                "SELECT uuid FROM mcmmostats_players WHERE LOWER(player_name) = LOWER(?1) LIMIT 1",
                params![name],
                |r| r.get(0),
            )
            .optional()
    }

    /// Loads a player record by hyphenated UUID string.
    pub fn load_player(&self, uuid: &str) -> rusqlite::Result<Option<PlayerRecord>> {
        let conn = self.conn.lock();
        let header: Option<(String, i32, i32, i64)> = conn
            .query_row(
                "SELECT player_name, available_points, total_earned_points, last_updated
                 FROM mcmmostats_players WHERE uuid = ?1",
                params![uuid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((player_name, available_points, total_earned_points, last_updated)) = header
        else {
            return Ok(None);
        };

        let mut allocated = BTreeMap::new();
        {
            let mut stmt = conn
                .prepare("SELECT stat_type, allocated_points FROM mcmmostats_stats WHERE uuid = ?1")?;
            let rows = stmt.query_map(params![uuid], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i32>(1)?))
            })?;
            for row in rows {
                let (stat, pts) = row?;
                allocated.insert(stat.to_ascii_uppercase(), pts);
            }
        }

        let mut claimed_milestones = BTreeSet::new();
        {
            let mut stmt = conn.prepare(
                "SELECT skill_name, milestone_level FROM mcmmostats_milestones WHERE uuid = ?1",
            )?;
            let rows = stmt.query_map(params![uuid], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i32>(1)?))
            })?;
            for row in rows {
                let (skill, lvl) = row?;
                claimed_milestones.insert((skill.to_ascii_uppercase(), lvl));
            }
        }

        Ok(Some(PlayerRecord {
            uuid: uuid.to_owned(),
            player_name,
            available_points,
            total_earned_points,
            last_updated,
            allocated,
            claimed_milestones,
        }))
    }

    /// Persists a player record (upsert header + all 12 stats) atomically.
    pub fn save_player(&self, record: &PlayerRecord) -> rusqlite::Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO mcmmostats_players (uuid, player_name, available_points, total_earned_points, last_updated)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(uuid) DO UPDATE SET
                 player_name = excluded.player_name,
                 available_points = excluded.available_points,
                 total_earned_points = excluded.total_earned_points,
                 last_updated = excluded.last_updated",
            params![
                record.uuid,
                record.player_name,
                record.available_points,
                record.total_earned_points,
                record.last_updated
            ],
        )?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO mcmmostats_stats (uuid, stat_type, allocated_points)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(uuid, stat_type) DO UPDATE SET
                     allocated_points = excluded.allocated_points",
            )?;
            for stat_id in ALL_STATS {
                let pts = record.allocated.get(*stat_id).copied().unwrap_or(0);
                stmt.execute(params![record.uuid, *stat_id, pts])?;
            }
            for (stat_id, pts) in &record.allocated {
                if !ALL_STATS.contains(&stat_id.as_str()) {
                    stmt.execute(params![record.uuid, stat_id, *pts])?;
                }
            }
        }
        tx.commit()
    }

    /// Atomically records a milestone claim (`INSERT OR IGNORE`). Returns `true` if newly inserted.
    pub fn claim_milestone(&self, uuid: &str, skill: &str, level: i32) -> rusqlite::Result<bool> {
        let conn = self.conn.lock();
        let changed = conn.execute(
            "INSERT OR IGNORE INTO mcmmostats_milestones (uuid, skill_name, milestone_level)
             VALUES (?1, ?2, ?3)",
            params![uuid, skill.to_ascii_uppercase(), level],
        )?;
        Ok(changed > 0)
    }

    /// Atomically inserts newly reached milestones AND updates the player record in a single SQLite transaction.
    /// Returns the list of `(skill, level, reward_pts)` actually inserted and committed.
    pub fn claim_milestones_and_save(
        &self,
        record: &PlayerRecord,
        candidates: &[(String, i32, i32)],
    ) -> rusqlite::Result<Vec<(String, i32, i32)>> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut awarded = Vec::new();
        let mut total_pts = 0i32;

        // Ensure parent row exists before inserting milestones.
        tx.execute(
            "INSERT INTO mcmmostats_players (uuid, player_name, available_points, total_earned_points, last_updated)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(uuid) DO UPDATE SET player_name = excluded.player_name",
            params![
                record.uuid,
                record.player_name,
                record.available_points,
                record.total_earned_points,
                record.last_updated
            ],
        )?;

        for (skill, level, pts) in candidates {
            let changed = tx.execute(
                "INSERT OR IGNORE INTO mcmmostats_milestones (uuid, skill_name, milestone_level)
                 VALUES (?1, ?2, ?3)",
                params![record.uuid, skill.to_ascii_uppercase(), *level],
            )?;
            if changed > 0 {
                total_pts = total_pts.saturating_add(*pts);
                awarded.push((skill.clone(), *level, *pts));
            }
        }

        if total_pts > 0 {
            tx.execute(
                "UPDATE mcmmostats_players
                 SET available_points = ?2, total_earned_points = ?3, last_updated = ?4
                 WHERE uuid = ?1",
                params![
                    record.uuid,
                    record.available_points.saturating_add(total_pts),
                    record.total_earned_points.saturating_add(total_pts),
                    record.last_updated
                ],
            )?;
        }
        tx.commit()?;
        Ok(awarded)
    }

    /// Lists top players by `total_earned_points`.
    pub fn top_players(&self, limit: usize) -> rusqlite::Result<Vec<(String, i32, i32)>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT player_name, total_earned_points, available_points
             FROM mcmmostats_players
             ORDER BY total_earned_points DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::parse_uuid;

    #[test]
    fn parse_uuid_rejects_non_ascii_without_panic() {
        assert!(parse_uuid("éééééééééééééééééééééééééééééééé").is_none());
        assert!(parse_uuid("01234567-89ab-cdef-0123-456789abcdef").is_some());
    }
}
