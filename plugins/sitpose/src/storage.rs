//! SQLite WAL persistence matching GSit's exact `data/data.db` schema:
//! - `gsit_crawl_toggle (uuid TEXT)`
//! - `gsit_player_toggle (uuid TEXT)`
//! - `gsit_sit_toggle (uuid TEXT)`

use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::path::Path;

use parking_lot::Mutex;
use rusqlite::{Connection, params};
use soulshale_plugin::abi::Uuid;

/// Toggle categories persisted in GSit's SQLite tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToggleKind {
    /// Right-click block sit toggle (`gsit_sit_toggle`).
    Sit,
    /// Right-click player sit toggle (`gsit_player_toggle`).
    PlayerSit,
    /// Double-sneak crawl toggle (`gsit_crawl_toggle`).
    Crawl,
}

impl ToggleKind {
    /// Exact GSit SQLite table name for this toggle category.
    #[must_use]
    pub const fn table_name(self) -> &'static str {
        match self {
            Self::Sit => "gsit_sit_toggle",
            Self::PlayerSit => "gsit_player_toggle",
            Self::Crawl => "gsit_crawl_toggle",
        }
    }
}

/// Thread-safe SQLite WAL store compatible with GSit's `data/data.db`.
pub struct SitStore {
    conn: Mutex<Connection>,
}

impl fmt::Debug for SitStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SitStore").finish_non_exhaustive()
    }
}

impl SitStore {
    /// Opens or creates a SQLite WAL database at `db_path`.
    pub fn open(db_path: &Path) -> Result<Self, rusqlite::Error> {
        if let Some(parent) = db_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let conn = Connection::open(db_path)?;
        configure_and_migrate(&conn, true)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Opens an in-memory SQLite database (for fallback or unit tests).
    pub fn open_in_memory() -> Result<Self, rusqlite::Error> {
        let conn = Connection::open_in_memory()?;
        configure_and_migrate(&conn, false)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Reads the active journal mode (returns `"wal"` for file-backed stores).
    pub fn journal_mode(&self) -> Result<String, rusqlite::Error> {
        let conn = self.conn.lock();
        conn.query_row("PRAGMA journal_mode;", [], |row| row.get::<_, String>(0))
    }

    /// Returns `true` if `player` has a row stored in the table for `kind`.
    pub fn contains(&self, kind: ToggleKind, player: Uuid) -> Result<bool, rusqlite::Error> {
        let key = uuid_to_dashed(player);
        let sql = format!("SELECT 1 FROM {} WHERE uuid = ?1 LIMIT 1", kind.table_name());
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(&sql)?;
        stmt.exists(params![key])
    }

    /// Inserts or removes `player`'s UUID row in the table for `kind`.
    pub fn set_present(
        &self,
        kind: ToggleKind,
        player: Uuid,
        present: bool,
    ) -> Result<(), rusqlite::Error> {
        let key = uuid_to_dashed(player);
        let table = kind.table_name();
        let conn = self.conn.lock();
        if present {
            let exists_sql = format!("SELECT 1 FROM {table} WHERE uuid = ?1 LIMIT 1");
            let exists = conn.prepare(&exists_sql)?.exists(params![key])?;
            if !exists {
                let ins_sql = format!("INSERT INTO {table} (uuid) VALUES (?1)");
                conn.execute(&ins_sql, params![key])?;
            }
        } else {
            let del_sql = format!("DELETE FROM {table} WHERE uuid = ?1");
            conn.execute(&del_sql, params![key])?;
        }
        Ok(())
    }

    /// Loads every UUID stored in the table for `kind`.
    pub fn load_all(&self, kind: ToggleKind) -> Result<HashSet<u128>, rusqlite::Error> {
        let sql = format!("SELECT uuid FROM {}", kind.table_name());
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = HashSet::new();
        for item in rows {
            if let Some(u) = parse_uuid(&item?) {
                out.insert(u.to_u128());
            }
        }
        Ok(out)
    }
}

/// Converts a `sitpose` toggle store loader result to `HashSet<u128>`.
pub fn load_toggle_set(store: &SitStore, kind: ToggleKind) -> HashSet<u128> {
    store.load_all(kind).unwrap_or_default()
}

fn configure_and_migrate(conn: &Connection, enable_wal: bool) -> Result<(), rusqlite::Error> {
    if enable_wal {
        let _ = conn.query_row("PRAGMA journal_mode = WAL;", [], |row| {
            row.get::<_, String>(0)
        })?;
        let _ = conn.execute("PRAGMA synchronous = NORMAL;", []);
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS gsit_sit_toggle (uuid TEXT);
         CREATE TABLE IF NOT EXISTS gsit_player_toggle (uuid TEXT);
         CREATE TABLE IF NOT EXISTS gsit_crawl_toggle (uuid TEXT);",
    )?;
    Ok(())
}

/// Formats a Soulshale [`Uuid`] into standard lowercase dashed string form.
#[must_use]
pub fn uuid_to_dashed(u: Uuid) -> String {
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&u.hi.to_be_bytes());
    bytes[8..].copy_from_slice(&u.lo.to_be_bytes());
    uuid::Uuid::from_bytes(bytes).hyphenated().to_string()
}

/// Parses a dashed or undashed UUID string into a Soulshale [`Uuid`].
#[must_use]
pub fn parse_uuid(s: &str) -> Option<Uuid> {
    let parsed = uuid::Uuid::parse_str(s.trim()).ok()?;
    let bytes = parsed.into_bytes();
    let mut hi_b = [0u8; 8];
    let mut lo_b = [0u8; 8];
    hi_b.copy_from_slice(&bytes[..8]);
    lo_b.copy_from_slice(&bytes[8..]);
    Some(Uuid {
        hi: u64::from_be_bytes(hi_b),
        lo: u64::from_be_bytes(lo_b),
    })
}
