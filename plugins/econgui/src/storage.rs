//! Exact 1:1 SQLite WAL storage for `economy_transactions`.
//!
//! Schema matches legacy `EconomyGUI/database.db` exactly:
//! ```sql
//! CREATE TABLE IF NOT EXISTS economy_transactions (
//!     id INTEGER PRIMARY KEY AUTOINCREMENT,
//!     uuid VARCHAR(36) NOT NULL,
//!     timestamp BIGINT NOT NULL,
//!     description VARCHAR(255),
//!     amount DOUBLE NOT NULL,
//!     executor VARCHAR(36)
//! )
//! ```

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::Utc;
use parking_lot::{Mutex, RwLock};
use rusqlite::{Connection, OpenFlags, params};
use uuid::Uuid;

use crate::error::EconGuiResult;

/// Exact DDL matching `MC_Soulshale_Test/run/plugins/EconomyGUI/database.db`.
pub const CREATE_TRANSACTIONS_TABLE_SQL: &str = "CREATE TABLE IF NOT EXISTS economy_transactions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    uuid VARCHAR(36) NOT NULL,
    timestamp BIGINT NOT NULL,
    description VARCHAR(255),
    amount DOUBLE NOT NULL,
    executor VARCHAR(36)
)";

/// Single row from `economy_transactions`.
#[derive(Clone, Debug, PartialEq)]
pub struct TransactionRecord {
    /// Auto-increment primary key.
    pub id: i64,
    /// Target player UUID string (`VARCHAR(36)`).
    pub uuid: String,
    /// Unix epoch timestamp in milliseconds (`BIGINT`).
    pub timestamp: i64,
    /// Human-readable description (max 255 chars).
    pub description: Option<String>,
    /// Signed transaction delta (`+` deposit/give, `-` withdraw/take).
    pub amount: f64,
    /// Executor UUID or label (e.g. `"CONSOLE"` or admin UUID).
    pub executor: Option<String>,
}

/// Thread-safe SQLite WAL storage for `economy_transactions` plus an in-memory known-player cache.
#[derive(Debug)]
pub struct TransactionStorage {
    conn: Mutex<Connection>,
    read_only: bool,
    tx_count: AtomicU64,
    known_names: RwLock<HashMap<Uuid, String>>,
}

impl TransactionStorage {
    /// Opens (or creates) `db_path` in WAL mode and ensures `economy_transactions` exists.
    pub fn open(db_path: &Path) -> EconGuiResult<Self> {
        if let Some(parent) = db_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(db_path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;",
        )?;
        conn.execute(CREATE_TRANSACTIONS_TABLE_SQL, [])?;
        let _ = conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_econ_tx_uuid_ts ON economy_transactions (uuid, timestamp DESC)",
            [],
        );

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM economy_transactions", [], |r| r.get(0))
            .unwrap_or(0);

        let storage = Self {
            conn: Mutex::new(conn),
            read_only: false,
            tx_count: AtomicU64::new(count.max(0) as u64),
            known_names: RwLock::new(HashMap::new()),
        };
        storage.seed_known_uuids();
        Ok(storage)
    }

    /// Opens an existing SQLite database strictly read-only (for verification tests).
    pub fn open_readonly(db_path: &Path) -> EconGuiResult<Self> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(db_path, flags)?;
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM economy_transactions", [], |r| r.get(0))
            .unwrap_or(0);
        Ok(Self {
            conn: Mutex::new(conn),
            read_only: true,
            tx_count: AtomicU64::new(count.max(0) as u64),
            known_names: RwLock::new(HashMap::new()),
        })
    }

    /// Returns an in-memory SQLite storage for unit tests.
    pub fn in_memory() -> EconGuiResult<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute(CREATE_TRANSACTIONS_TABLE_SQL, [])?;
        Ok(Self {
            conn: Mutex::new(conn),
            read_only: false,
            tx_count: AtomicU64::new(0),
            known_names: RwLock::new(HashMap::new()),
        })
    }

    fn seed_known_uuids(&self) {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare("SELECT DISTINCT uuid FROM economy_transactions LIMIT 5000")
        else {
            return;
        };
        let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) else {
            return;
        };
        let mut names = self.known_names.write();
        for uuid_str in rows.flatten() {
            if let Ok(u) = Uuid::parse_str(uuid_str.trim()) {
                names.entry(u).or_insert_with(|| short_uuid_label(u));
            }
        }
    }

    /// Records a player's UUID and username in the in-memory directory.
    pub fn remember_player(&self, uuid: Uuid, name: &str) {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            self.known_names.write().insert(uuid, trimmed.to_owned());
        }
    }

    /// Resolves a player's last known username by UUID.
    #[must_use]
    pub fn name_of(&self, uuid: Uuid) -> Option<String> {
        self.known_names.read().get(&uuid).cloned()
    }

    /// Finds a known player UUID by case-insensitive username match.
    #[must_use]
    pub fn find_uuid_by_name(&self, name: &str) -> Option<(Uuid, String)> {
        let target = name.trim();
        if target.is_empty() {
            return None;
        }
        let guard = self.known_names.read();
        for (&uuid, known_name) in guard.iter() {
            if known_name.eq_ignore_ascii_case(target) {
                return Some((uuid, known_name.clone()));
            }
        }
        None
    }

    /// Returns all known `(uuid, name)` pairs.
    #[must_use]
    pub fn known_players(&self) -> Vec<(Uuid, String)> {
        self.known_names
            .read()
            .iter()
            .map(|(&u, n)| (u, n.clone()))
            .collect()
    }

    /// Cached total number of rows in `economy_transactions`.
    #[must_use]
    pub fn transaction_count(&self) -> u64 {
        self.tx_count.load(Ordering::Relaxed)
    }

    /// Logs a transaction row with current UTC millisecond timestamp. Returns inserted row ID.
    pub fn log_transaction(
        &self,
        uuid: Uuid,
        amount: f64,
        description: Option<&str>,
        executor: Option<&str>,
    ) -> EconGuiResult<i64> {
        self.log_transaction_at(uuid, Utc::now().timestamp_millis(), amount, description, executor)
    }

    /// Logs a transaction row with an explicit millisecond timestamp.
    pub fn log_transaction_at(
        &self,
        uuid: Uuid,
        timestamp_ms: i64,
        amount: f64,
        description: Option<&str>,
        executor: Option<&str>,
    ) -> EconGuiResult<i64> {
        if self.read_only {
            return Ok(0);
        }
        let uuid_str = uuid.hyphenated().to_string();
        let desc = description.map(|s| truncate_chars(s, 255));
        let exec = executor.map(|s| truncate_chars(s, 36));
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO economy_transactions (uuid, timestamp, description, amount, executor)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![uuid_str, timestamp_ms, desc, amount, exec],
        )?;
        let id = conn.last_insert_rowid();
        drop(conn);
        self.tx_count.fetch_add(1, Ordering::Relaxed);
        Ok(id)
    }

    /// Fetches a paginated slice of transactions for `uuid` (newest first).
    pub fn fetch_history_for(
        &self,
        uuid: Uuid,
        limit: usize,
        offset: usize,
    ) -> EconGuiResult<Vec<TransactionRecord>> {
        let uuid_str = uuid.hyphenated().to_string();
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, uuid, timestamp, description, amount, executor
             FROM economy_transactions
             WHERE uuid = ?1
             ORDER BY timestamp DESC, id DESC
             LIMIT ?2 OFFSET ?3",
        )?;
        let rows = stmt.query_map(
            params![uuid_str, limit as i64, offset as i64],
            map_tx_row,
        )?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Counts transactions recorded for a specific player UUID.
    pub fn count_history_for(&self, uuid: Uuid) -> EconGuiResult<usize> {
        let uuid_str = uuid.hyphenated().to_string();
        let conn = self.conn.lock();
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM economy_transactions WHERE uuid = ?1",
            params![uuid_str],
            |r| r.get(0),
        )?;
        Ok(count.max(0) as usize)
    }

    /// Fetches recent global transactions across all players (newest first).
    pub fn fetch_recent_all(
        &self,
        limit: usize,
        offset: usize,
    ) -> EconGuiResult<Vec<TransactionRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, uuid, timestamp, description, amount, executor
             FROM economy_transactions
             ORDER BY timestamp DESC, id DESC
             LIMIT ?1 OFFSET ?2",
        )?;
        let rows = stmt.query_map(params![limit as i64, offset as i64], map_tx_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Deletes transactions older than `retention_days` days. Returns rows deleted.
    pub fn prune_older_than_days(&self, retention_days: u32) -> EconGuiResult<usize> {
        if self.read_only || retention_days == 0 {
            return Ok(0);
        }
        let cutoff_ms = Utc::now().timestamp_millis()
            - i64::from(retention_days).saturating_mul(86_400_000);
        let conn = self.conn.lock();
        let deleted = conn.execute(
            "DELETE FROM economy_transactions WHERE timestamp < ?1",
            params![cutoff_ms],
        )?;
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM economy_transactions", [], |r| r.get(0))
            .unwrap_or(0);
        drop(conn);
        self.tx_count.store(count.max(0) as u64, Ordering::Relaxed);
        Ok(deleted)
    }

    /// Flushes WAL pages cleanly on disable.
    pub fn flush(&self) -> EconGuiResult<()> {
        if self.read_only {
            return Ok(());
        }
        let conn = self.conn.lock();
        conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);")?;
        Ok(())
    }

    /// Inspects the `economy_transactions` column names (used by schema parity tests).
    pub fn table_columns(&self) -> EconGuiResult<Vec<String>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare("PRAGMA table_info(economy_transactions)")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
        let mut cols = Vec::new();
        for row in rows {
            cols.push(row?);
        }
        Ok(cols)
    }
}

fn map_tx_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TransactionRecord> {
    Ok(TransactionRecord {
        id: row.get(0)?,
        uuid: row.get(1)?,
        timestamp: row.get(2)?,
        description: row.get(3)?,
        amount: row.get(4)?,
        executor: row.get(5)?,
    })
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        s.chars().take(max_chars).collect()
    }
}

fn short_uuid_label(u: Uuid) -> String {
    let s = u.hyphenated().to_string();
    s.chars().take(8).collect()
}
