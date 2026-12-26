//! SQLite WAL audit cache & obfuscation store (`shulkerview.db`).

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use rusqlite::{Connection, params};
use uuid::Uuid as StdUuid;

/// Cached shulker snapshot stored in SQLite WAL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedShulkerRecord {
    /// Shulker UUID.
    pub shulker_uuid: StdUuid,
    /// Vanilla 1.21 `minecraft:container` SNBT.
    pub container_snbt: String,
    /// Last editor UUID string.
    pub last_editor: String,
    /// Unix timestamp in seconds.
    pub updated_at: i64,
}

/// Thread-safe SQLite WAL database for shulker obfuscation and edit auditing.
#[derive(Debug)]
pub struct ShulkerDb {
    path: PathBuf,
    conn: Mutex<Connection>,
}

impl ShulkerDb {
    /// Opens or creates `data_dir/shulkerview.db` with WAL journaling enabled.
    pub fn open(data_dir: &Path) -> Result<Self, rusqlite::Error> {
        let _ = std::fs::create_dir_all(data_dir);
        let path = data_dir.join("shulkerview.db");
        let conn = Connection::open(&path)?;
        Self::init_schema(&conn)?;
        Ok(Self {
            path,
            conn: Mutex::new(conn),
        })
    }

    /// Opens an in-memory SQLite database (for unit tests).
    pub fn open_in_memory() -> Result<Self, rusqlite::Error> {
        let conn = Connection::open_in_memory()?;
        Self::init_schema(&conn)?;
        Ok(Self {
            path: PathBuf::from(":memory:"),
            conn: Mutex::new(conn),
        })
    }

    fn init_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS shulker_cache (
                 shulker_uuid TEXT PRIMARY KEY,
                 container_snbt TEXT NOT NULL,
                 last_editor TEXT NOT NULL,
                 updated_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS shulker_audit (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 shulker_uuid TEXT NOT NULL,
                 editor_uuid TEXT NOT NULL,
                 action TEXT NOT NULL,
                 item_count INTEGER NOT NULL,
                 timestamp INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_shulker_audit_uuid ON shulker_audit(shulker_uuid);",
        )?;
        Ok(())
    }

    /// Database file path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Upserts a shulker box snapshot into `shulker_cache`.
    pub fn upsert_cache(
        &self,
        shulker_uuid: StdUuid,
        container_snbt: &str,
        editor_uuid: &str,
    ) -> Result<(), rusqlite::Error> {
        let now = unix_now();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO shulker_cache (shulker_uuid, container_snbt, last_editor, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(shulker_uuid) DO UPDATE SET
                 container_snbt = excluded.container_snbt,
                 last_editor = excluded.last_editor,
                 updated_at = excluded.updated_at",
            params![shulker_uuid.to_string(), container_snbt, editor_uuid, now],
        )?;
        Ok(())
    }

    /// Reads a cached shulker box snapshot.
    pub fn get_cache(
        &self,
        shulker_uuid: StdUuid,
    ) -> Result<Option<CachedShulkerRecord>, rusqlite::Error> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT container_snbt, last_editor, updated_at
             FROM shulker_cache WHERE shulker_uuid = ?1",
        )?;
        let mut rows = stmt.query(params![shulker_uuid.to_string()])?;
        if let Some(row) = rows.next()? {
            Ok(Some(CachedShulkerRecord {
                shulker_uuid,
                container_snbt: row.get(0)?,
                last_editor: row.get(1)?,
                updated_at: row.get(2)?,
            }))
        } else {
            Ok(None)
        }
    }

    /// Deletes a single shulker box entry from `shulker_cache`.
    pub fn remove_cache(&self, shulker_uuid: StdUuid) -> Result<bool, rusqlite::Error> {
        let conn = self.conn.lock();
        let changed = conn.execute(
            "DELETE FROM shulker_cache WHERE shulker_uuid = ?1",
            params![shulker_uuid.to_string()],
        )?;
        Ok(changed > 0)
    }

    /// Clears all rows in `shulker_cache` (admin `/axshulkers clearcache`).
    pub fn clear_cache(&self) -> Result<usize, rusqlite::Error> {
        let conn = self.conn.lock();
        conn.execute("DELETE FROM shulker_cache", [])
    }

    /// Appends an audit log row for a shulker open/save/clear action.
    pub fn log_audit(
        &self,
        shulker_uuid: StdUuid,
        editor_uuid: &str,
        action: &str,
        item_count: usize,
    ) -> Result<(), rusqlite::Error> {
        let now = unix_now();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO shulker_audit (shulker_uuid, editor_uuid, action, item_count, timestamp)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                shulker_uuid.to_string(),
                editor_uuid,
                action,
                item_count as i64,
                now
            ],
        )?;
        Ok(())
    }

    /// Returns `(cache_count, audit_count)` statistics.
    pub fn stats(&self) -> Result<(usize, usize), rusqlite::Error> {
        let conn = self.conn.lock();
        let cache_count: i64 =
            conn.query_row("SELECT COUNT(*) FROM shulker_cache", [], |r| r.get(0))?;
        let audit_count: i64 =
            conn.query_row("SELECT COUNT(*) FROM shulker_audit", [], |r| r.get(0))?;
        Ok((cache_count.max(0) as usize, audit_count.max(0) as usize))
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
