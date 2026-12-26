//! SQLite WAL persistence for `scriptcore` key-value variables (`data_dir()/variables.db`).

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};

/// Thread-safe SQLite WAL store for persistent script variables.
#[derive(Debug)]
pub struct VarStore {
    conn: Mutex<Connection>,
}

/// A persisted variable row returned by [`VarStore::list_prefix`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VarEntry {
    /// Variable key.
    pub key: String,
    /// Variable value stored as text.
    pub value: String,
    /// Last update Unix epoch timestamp in milliseconds.
    pub updated_at: i64,
}

impl VarStore {
    /// Opens (or creates) `variables.db` in WAL mode and ensures the schema exists.
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create db dir {}: {e}", parent.display()))?;
        }
        let conn = Connection::open(path)
            .map_err(|e| format!("failed to open variables db {}: {e}", path.display()))?;
        Self::init_conn(conn)
    }

    /// Opens an isolated in-memory SQLite database (useful for unit tests).
    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory()
            .map_err(|e| format!("failed to open in-memory variables db: {e}"))?;
        Self::init_conn(conn)
    }

    fn init_conn(conn: Connection) -> Result<Self, String> {
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|e| format!("failed to enable WAL mode: {e}"))?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(|e| format!("failed to set synchronous=NORMAL: {e}"))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| format!("failed to set busy_timeout: {e}"))?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS script_vars (
                k TEXT PRIMARY KEY,
                v TEXT NOT NULL,
                updated_at INTEGER NOT NULL
            );",
        )
        .map_err(|e| format!("failed to initialize script_vars table: {e}"))?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Reads a variable value by key.
    pub fn get(&self, key: &str) -> Option<String> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT v FROM script_vars WHERE k = ?1",
            params![key],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .ok()
        .flatten()
    }

    /// Inserts or updates a variable value.
    pub fn set(&self, key: &str, value: &str) -> Result<(), String> {
        let now = now_unix_ms();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO script_vars (k, v, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(k) DO UPDATE SET v = excluded.v, updated_at = excluded.updated_at",
            params![key, value, now],
        )
        .map(|_| ())
        .map_err(|e| format!("var_set failed for '{key}': {e}"))
    }

    /// Deletes a variable key, returning `true` if a row was removed.
    pub fn delete(&self, key: &str) -> bool {
        let conn = self.conn.lock();
        conn.execute("DELETE FROM script_vars WHERE k = ?1", params![key])
            .is_ok_and(|rows| rows > 0)
    }

    /// Returns whether a variable key exists.
    pub fn exists(&self, key: &str) -> bool {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT 1 FROM script_vars WHERE k = ?1 LIMIT 1",
            params![key],
            |_| Ok(()),
        )
        .optional()
        .ok()
        .flatten()
        .is_some()
    }

    /// Lists all keys starting with `prefix`, ordered alphabetically.
    pub fn list_prefix(&self, prefix: &str) -> Vec<VarEntry> {
        let pattern = format!("{}%", escape_like(prefix));
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            "SELECT k, v, updated_at FROM script_vars
             WHERE k LIKE ?1 ESCAPE '\\'
             ORDER BY k ASC",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map(params![pattern], |row| {
            Ok(VarEntry {
                key: row.get(0)?,
                value: row.get(1)?,
                updated_at: row.get(2)?,
            })
        }) else {
            return Vec::new();
        };
        rows.flatten().collect()
    }

    /// Lists only the keys starting with `prefix`, ordered alphabetically.
    pub fn keys_with_prefix(&self, prefix: &str) -> Vec<String> {
        self.list_prefix(prefix)
            .into_iter()
            .map(|e| e.key)
            .collect()
    }

    /// Returns the total number of stored variables.
    pub fn count(&self) -> usize {
        let conn = self.conn.lock();
        conn.query_row("SELECT COUNT(*) FROM script_vars", [], |row| {
            row.get::<_, i64>(0)
        })
        .ok()
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(0)
    }
}

fn escape_like(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Returns current Unix epoch time in milliseconds.
pub fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}
