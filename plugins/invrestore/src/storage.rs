//! SQLite WAL snapshot storage (`invrestore.db`), pruning, and JSON/YAML H2 migration helpers.

use std::collections::BTreeMap;
use std::path::Path;

use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};

use crate::error::Result;
use crate::model::{BackupExportEnvelope, BackupSnapshot, BackupSummary, NewBackup, SavedItem};

/// Current Unix epoch timestamp in seconds.
pub fn now_epoch_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Thread-safe SQLite WAL storage engine for `ir_backups`.
#[derive(Debug)]
pub struct BackupStorage {
    conn: Mutex<Connection>,
}

impl BackupStorage {
    /// Opens or creates the SQLite WAL database at `path` and ensures schema + indexes exist.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "busy_timeout", 5000)?;
        let storage = Self {
            conn: Mutex::new(conn),
        };
        storage.init_schema()?;
        Ok(storage)
    }

    /// Creates an isolated in-memory SQLite database (used in unit tests).
    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        let storage = Self {
            conn: Mutex::new(conn),
        };
        storage.init_schema()?;
        Ok(storage)
    }

    fn init_schema(&self) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS ir_backups (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                player_uuid TEXT NOT NULL,
                player_name TEXT NOT NULL,
                reason TEXT NOT NULL,
                world TEXT NOT NULL,
                x REAL NOT NULL,
                y REAL NOT NULL,
                z REAL NOT NULL,
                level INTEGER NOT NULL,
                xp REAL NOT NULL,
                contents_json TEXT NOT NULL,
                armor_json TEXT NOT NULL,
                offhand_json TEXT NOT NULL,
                ender_json TEXT NOT NULL,
                created_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_ir_backups_uuid_time
                ON ir_backups (player_uuid, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_ir_backups_uuid_reason_time
                ON ir_backups (player_uuid, reason, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_ir_backups_name_lower
                ON ir_backups (LOWER(player_name));
            CREATE INDEX IF NOT EXISTS idx_ir_backups_created_at
                ON ir_backups (created_at);",
        )?;
        Ok(())
    }

    /// Inserts a new backup snapshot and returns its assigned auto-increment id.
    pub fn insert_backup(&self, input: &NewBackup<'_>) -> Result<i64> {
        let contents_json = serde_json::to_string(input.contents)?;
        let armor_json = serde_json::to_string(input.armor)?;
        let offhand_json = serde_json::to_string(input.offhand)?;
        let ender_json = serde_json::to_string(input.ender)?;

        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO ir_backups (
                player_uuid, player_name, reason, world, x, y, z, level, xp,
                contents_json, armor_json, offhand_json, ender_json, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                input.player_uuid,
                input.player_name,
                input.reason,
                input.world,
                input.x,
                input.y,
                input.z,
                input.level,
                input.xp,
                contents_json,
                armor_json,
                offhand_json,
                ender_json,
                input.created_at,
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Fetches a full snapshot by database id.
    pub fn get_backup(&self, id: i64) -> Result<Option<BackupSnapshot>> {
        let conn = self.conn.lock();
        let row = conn
            .query_row(
                "SELECT id, player_uuid, player_name, reason, world, x, y, z, level, xp,
                        contents_json, armor_json, offhand_json, ender_json, created_at
                 FROM ir_backups WHERE id = ?1",
                params![id],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, f64>(5)?,
                        r.get::<_, f64>(6)?,
                        r.get::<_, f64>(7)?,
                        r.get::<_, i32>(8)?,
                        r.get::<_, f64>(9)?,
                        r.get::<_, String>(10)?,
                        r.get::<_, String>(11)?,
                        r.get::<_, String>(12)?,
                        r.get::<_, String>(13)?,
                        r.get::<_, i64>(14)?,
                    ))
                },
            )
            .optional()?;
        drop(conn);

        match row {
            Some(raw) => Ok(Some(decode_snapshot_row(raw)?)),
            None => Ok(None),
        }
    }

    /// Deletes a single backup by id; returns `true` if a row was removed.
    pub fn delete_backup(&self, id: i64) -> Result<bool> {
        let conn = self.conn.lock();
        let deleted = conn.execute("DELETE FROM ir_backups WHERE id = ?1", params![id])?;
        Ok(deleted > 0)
    }

    /// Lists paginated summaries for `player_uuid`, optionally filtered by uppercase `reason`.
    pub fn list_backups(
        &self,
        player_uuid: &str,
        reason_filter: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<BackupSummary>> {
        let conn = self.conn.lock();
        let lim = i64::try_from(limit.max(1)).unwrap_or(54);
        let off = i64::try_from(offset).unwrap_or(0);
        let mut out = Vec::new();

        if let Some(reason) = reason_filter.filter(|r| !r.is_empty() && !r.eq_ignore_ascii_case("ALL")) {
            let mut stmt = conn.prepare(
                "SELECT id, player_uuid, player_name, reason, world, x, y, z, level, created_at
                 FROM ir_backups
                 WHERE player_uuid = ?1 AND UPPER(reason) = UPPER(?2)
                 ORDER BY created_at DESC, id DESC
                 LIMIT ?3 OFFSET ?4",
            )?;
            let rows = stmt.query_map(params![player_uuid, reason, lim, off], map_summary_row)?;
            for row in rows {
                out.push(row?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, player_uuid, player_name, reason, world, x, y, z, level, created_at
                 FROM ir_backups
                 WHERE player_uuid = ?1
                 ORDER BY created_at DESC, id DESC
                 LIMIT ?2 OFFSET ?3",
            )?;
            let rows = stmt.query_map(params![player_uuid, lim, off], map_summary_row)?;
            for row in rows {
                out.push(row?);
            }
        }
        Ok(out)
    }

    /// Resolves a player's most recent `(uuid, name)` from stored backups by name (case-insensitive).
    pub fn find_player_by_name(&self, name: &str) -> Result<Option<(String, String)>> {
        let conn = self.conn.lock();
        let found = conn
            .query_row(
                "SELECT player_uuid, player_name FROM ir_backups
                 WHERE LOWER(player_name) = LOWER(?1)
                 ORDER BY created_at DESC, id DESC LIMIT 1",
                params![name],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        Ok(found)
    }

    /// Counts backups for `player_uuid`, optionally filtered by `reason`.
    pub fn count_for_player(&self, player_uuid: &str, reason_filter: Option<&str>) -> Result<u64> {
        let conn = self.conn.lock();
        let count: i64 = if let Some(reason) =
            reason_filter.filter(|r| !r.is_empty() && !r.eq_ignore_ascii_case("ALL"))
        {
            conn.query_row(
                "SELECT COUNT(*) FROM ir_backups WHERE player_uuid = ?1 AND UPPER(reason) = UPPER(?2)",
                params![player_uuid, reason],
                |r| r.get(0),
            )?
        } else {
            conn.query_row(
                "SELECT COUNT(*) FROM ir_backups WHERE player_uuid = ?1",
                params![player_uuid],
                |r| r.get(0),
            )?
        };
        Ok(u64::try_from(count).unwrap_or(0))
    }

    /// Returns per-reason backup counts for `player_uuid`.
    pub fn count_by_reason(&self, player_uuid: &str) -> Result<BTreeMap<String, u64>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT UPPER(reason), COUNT(*) FROM ir_backups WHERE player_uuid = ?1 GROUP BY UPPER(reason)",
        )?;
        let rows = stmt.query_map(params![player_uuid], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?;
        let mut map = BTreeMap::new();
        for row in rows {
            let (reason, count) = row?;
            map.insert(reason, u64::try_from(count).unwrap_or(0));
        }
        Ok(map)
    }

    /// Total backup count across all players.
    pub fn total_count(&self) -> Result<u64> {
        let conn = self.conn.lock();
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM ir_backups", [], |r| r.get(0))?;
        Ok(u64::try_from(count).unwrap_or(0))
    }

    /// Prunes backups older than `retention_days` (when `> 0`), returning rows deleted.
    pub fn prune_older_than_days(&self, retention_days: i64, now_secs: i64) -> Result<usize> {
        if retention_days <= 0 {
            return Ok(0);
        }
        let cutoff = now_secs.saturating_sub(retention_days.saturating_mul(86_400));
        let conn = self.conn.lock();
        let deleted = conn.execute(
            "DELETE FROM ir_backups WHERE created_at < ?1",
            params![cutoff],
        )?;
        Ok(deleted)
    }

    /// Enforces a per-player maximum backup count (optionally scoped to one `reason`).
    pub fn enforce_player_limit(
        &self,
        player_uuid: &str,
        reason: Option<&str>,
        max_keep: i64,
    ) -> Result<usize> {
        if max_keep <= 0 {
            return Ok(0);
        }
        let conn = self.conn.lock();
        let deleted = if let Some(r) = reason.filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("ALL")) {
            conn.execute(
                "DELETE FROM ir_backups
                 WHERE player_uuid = ?1 AND UPPER(reason) = UPPER(?2)
                   AND id NOT IN (
                       SELECT id FROM ir_backups
                       WHERE player_uuid = ?1 AND UPPER(reason) = UPPER(?2)
                       ORDER BY created_at DESC, id DESC
                       LIMIT ?3
                   )",
                params![player_uuid, r, max_keep],
            )?
        } else {
            conn.execute(
                "DELETE FROM ir_backups
                 WHERE player_uuid = ?1
                   AND id NOT IN (
                       SELECT id FROM ir_backups
                       WHERE player_uuid = ?1
                       ORDER BY created_at DESC, id DESC
                       LIMIT ?2
                   )",
                params![player_uuid, max_keep],
            )?
        };
        Ok(deleted)
    }

    /// Runs SQLite `VACUUM` to reclaim disk space after cleanup.
    pub fn compact(&self) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute_batch("VACUUM;")?;
        Ok(())
    }

    /// Exports all backups (or those of a specific player) to a portable JSON string.
    pub fn export_json(&self, player_uuid: Option<&str>) -> Result<String> {
        let envelope = self.build_export_envelope(player_uuid)?;
        Ok(serde_json::to_string_pretty(&envelope)?)
    }

    /// Exports all backups (or those of a specific player) to a portable YAML string.
    pub fn export_yaml(&self, player_uuid: Option<&str>) -> Result<String> {
        let envelope = self.build_export_envelope(player_uuid)?;
        Ok(serde_yaml::to_string(&envelope)?)
    }

    /// Imports backups from a JSON export envelope (for migrating from H2 dumps).
    pub fn import_json(&self, raw_json: &str) -> Result<usize> {
        let envelope: BackupExportEnvelope = serde_json::from_str(raw_json)?;
        self.import_envelope(envelope)
    }

    /// Imports backups from a YAML export envelope (for migrating from H2 dumps).
    pub fn import_yaml(&self, raw_yaml: &str) -> Result<usize> {
        let envelope: BackupExportEnvelope = serde_yaml::from_str(raw_yaml)?;
        self.import_envelope(envelope)
    }

    fn build_export_envelope(&self, player_uuid: Option<&str>) -> Result<BackupExportEnvelope> {
        let conn = self.conn.lock();
        let mut raw_rows = Vec::new();
        if let Some(uuid) = player_uuid {
            let mut stmt = conn.prepare(
                "SELECT id, player_uuid, player_name, reason, world, x, y, z, level, xp,
                        contents_json, armor_json, offhand_json, ender_json, created_at
                 FROM ir_backups WHERE player_uuid = ?1 ORDER BY created_at ASC, id ASC",
            )?;
            let iter = stmt.query_map(params![uuid], read_raw_snapshot_row)?;
            for item in iter {
                raw_rows.push(item?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, player_uuid, player_name, reason, world, x, y, z, level, xp,
                        contents_json, armor_json, offhand_json, ender_json, created_at
                 FROM ir_backups ORDER BY created_at ASC, id ASC",
            )?;
            let iter = stmt.query_map([], read_raw_snapshot_row)?;
            for item in iter {
                raw_rows.push(item?);
            }
        }
        drop(conn);

        let mut backups = Vec::with_capacity(raw_rows.len());
        for raw in raw_rows {
            backups.push(decode_snapshot_row(raw)?);
        }

        Ok(BackupExportEnvelope {
            version: 1,
            source: "InvRestore-SQLite".to_owned(),
            exported_at: now_epoch_secs(),
            backups,
        })
    }

    fn import_envelope(&self, envelope: BackupExportEnvelope) -> Result<usize> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut imported = 0usize;
        for snap in envelope.backups {
            let contents_json = serde_json::to_string(&snap.contents)?;
            let armor_json = serde_json::to_string(&snap.armor)?;
            let offhand_json = serde_json::to_string(&snap.offhand)?;
            let ender_json = serde_json::to_string(&snap.ender)?;
            tx.execute(
                "INSERT INTO ir_backups (
                    player_uuid, player_name, reason, world, x, y, z,
                    level, xp, contents_json, armor_json, offhand_json, ender_json, created_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    snap.player_uuid,
                    snap.player_name,
                    snap.reason,
                    snap.world,
                    snap.x,
                    snap.y,
                    snap.z,
                    snap.level,
                    snap.xp,
                    contents_json,
                    armor_json,
                    offhand_json,
                    ender_json,
                    snap.created_at
                ],
            )?;
            imported += 1;
        }
        tx.commit()?;
        Ok(imported)
    }
}

type RawSnapshotRow = (
    i64,
    String,
    String,
    String,
    String,
    f64,
    f64,
    f64,
    i32,
    f64,
    String,
    String,
    String,
    String,
    i64,
);

fn read_raw_snapshot_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawSnapshotRow> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
        r.get(8)?,
        r.get(9)?,
        r.get(10)?,
        r.get(11)?,
        r.get(12)?,
        r.get(13)?,
        r.get(14)?,
    ))
}

fn decode_snapshot_row(raw: RawSnapshotRow) -> Result<BackupSnapshot> {
    let contents: Vec<SavedItem> = serde_json::from_str(&raw.10)?;
    let armor: Vec<SavedItem> = serde_json::from_str(&raw.11)?;
    let offhand: Vec<SavedItem> = serde_json::from_str(&raw.12)?;
    let ender: Vec<SavedItem> = serde_json::from_str(&raw.13)?;
    Ok(BackupSnapshot {
        id: raw.0,
        player_uuid: raw.1,
        player_name: raw.2,
        reason: raw.3,
        world: raw.4,
        x: raw.5,
        y: raw.6,
        z: raw.7,
        level: raw.8,
        xp: raw.9,
        contents,
        armor,
        offhand,
        ender,
        created_at: raw.14,
    })
}

fn map_summary_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<BackupSummary> {
    Ok(BackupSummary {
        id: r.get(0)?,
        player_uuid: r.get(1)?,
        player_name: r.get(2)?,
        reason: r.get(3)?,
        world: r.get(4)?,
        x: r.get(5)?,
        y: r.get(6)?,
        z: r.get(7)?,
        level: r.get(8)?,
        created_at: r.get(9)?,
    })
}
