//! Exact 1:1 SQLite WAL storage compatible with `BackpackPlus/backpack.db`.
//!
//! Preserves exact table schemas:
//! - `backpacks(id, backpackUUID, tier, backpackOwnerUUID, content, last_updated, last_player_uuid, is_open)`
//! - `deaths_items(id, playerUniqueId, content)`
//! - `players(id, playerName, playerUniqueId)`

use std::path::Path;

use parking_lot::Mutex;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{BackpackError, BackpackResult};

/// A serialized slot entry stored inside the `content` JSON column of `backpacks` / `deaths_items`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSlot {
    /// Zero-based slot index within the backpack.
    pub slot: usize,
    /// Full SNBT item representation (e.g., `{id:"minecraft:diamond",count:3}`).
    pub snbt: String,
    /// Normalized item ID for quick blacklist/summary checks.
    #[serde(default)]
    pub item_id: String,
    /// Item stack count for summary lore.
    #[serde(default = "default_count")]
    pub count: u32,
}

const fn default_count() -> u32 {
    1
}

/// A row from the `backpacks` table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackpackRecord {
    /// Auto-increment row ID.
    pub id: i64,
    /// Unique backpack UUID (`VARCHAR(36)`).
    pub backpack_uuid: String,
    /// Tier ID matching `config.yml`.
    pub tier: i32,
    /// Owner player UUID (empty string if unowned).
    pub owner_uuid: String,
    /// Serialized JSON contents array.
    pub content_json: String,
    /// SQLite timestamp string.
    pub last_updated: String,
    /// UUID of the last player who interacted with this backpack.
    pub last_player_uuid: String,
    /// Anti-dupe lock flag (`true` while open by a player).
    pub is_open: bool,
}

/// A row from the `players` table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayerRecord {
    /// Auto-increment row ID.
    pub id: i64,
    /// Last known player name (`TEXT(32)`).
    pub player_name: String,
    /// Unique player UUID (`VARCHAR(36)`).
    pub player_uuid: String,
}

/// A row from the `deaths_items` table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeathItemsRecord {
    /// Auto-increment row ID.
    pub id: i64,
    /// Player UUID (`VARCHAR(36)`).
    pub player_uuid: String,
    /// Serialized JSON contents saved on death.
    pub content_json: String,
}

/// Thread-safe SQLite WAL storage backing `backpack.db`.
#[derive(Debug)]
pub struct BackpackStorage {
    conn: Mutex<Connection>,
    read_only: bool,
}

impl BackpackStorage {
    /// Opens (or creates) `db_path` in WAL mode and ensures the exact BackpackPlus schema exists.
    pub fn open(db_path: &Path) -> BackpackResult<Self> {
        if let Some(parent) = db_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(db_path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        ensure_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            read_only: false,
        })
    }

    /// Opens an existing database strictly read-only (for safe inspection and unit tests).
    pub fn open_read_only(db_path: &Path) -> BackpackResult<Self> {
        let conn = Connection::open_with_flags(
            db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
            read_only: true,
        })
    }

    fn require_writable(&self) -> BackpackResult<()> {
        if self.read_only {
            Err(BackpackError::ReadOnly)
        } else {
            Ok(())
        }
    }

    /// Clears stale `is_open = 1` locks (e.g., on server startup after crash or on disable).
    pub fn clear_all_locks(&self) -> BackpackResult<usize> {
        self.require_writable()?;
        let conn = self.conn.lock();
        let changed = conn.execute("UPDATE backpacks SET is_open = 0 WHERE is_open != 0", [])?;
        Ok(changed)
    }

    /// Upserts a player row into `players`.
    pub fn upsert_player(&self, uuid: Uuid, name: &str) -> BackpackResult<()> {
        self.require_writable()?;
        let uuid_str = uuid.hyphenated().to_string();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO players (playerName, playerUniqueId) VALUES (?1, ?2)
             ON CONFLICT(playerUniqueId) DO UPDATE SET playerName = excluded.playerName",
            params![name, uuid_str],
        )?;
        Ok(())
    }

    /// Returns the total number of players recorded in `players`.
    pub fn player_count(&self) -> usize {
        let conn = self.conn.lock();
        conn.query_row("SELECT COUNT(*) FROM players", [], |row| {
            row.get::<_, i64>(0)
        })
        .ok()
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(0)
    }

    /// Finds a player record by case-insensitive name.
    pub fn find_player_by_name(&self, name: &str) -> BackpackResult<Option<PlayerRecord>> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT id, playerName, playerUniqueId FROM players WHERE LOWER(playerName) = LOWER(?1) LIMIT 1",
            params![name],
            |row| {
                Ok(PlayerRecord {
                    id: row.get(0)?,
                    player_name: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    player_uuid: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    /// Creates a new backpack row with empty JSON content and returns the created record.
    pub fn create_backpack(
        &self,
        backpack_uuid: &str,
        tier: i32,
        owner_uuid: &str,
    ) -> BackpackResult<BackpackRecord> {
        self.require_writable()?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO backpacks (backpackUUID, tier, backpackOwnerUUID, content, last_player_uuid, is_open)
             VALUES (?1, ?2, ?3, ?4, ?5, 0)",
            params![backpack_uuid, tier, owner_uuid, "[]", owner_uuid],
        )?;
        let id = conn.last_insert_rowid();
        Ok(BackpackRecord {
            id,
            backpack_uuid: backpack_uuid.to_owned(),
            tier,
            owner_uuid: owner_uuid.to_owned(),
            content_json: "[]".to_owned(),
            last_updated: String::new(),
            last_player_uuid: owner_uuid.to_owned(),
            is_open: false,
        })
    }

    /// Loads a backpack row by its `backpackUUID`.
    pub fn get_backpack(&self, backpack_uuid: &str) -> BackpackResult<Option<BackpackRecord>> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT id, backpackUUID, tier, backpackOwnerUUID, content,
                    COALESCE(CAST(last_updated AS TEXT), ''), last_player_uuid, is_open
             FROM backpacks WHERE backpackUUID = ?1 LIMIT 1",
            params![backpack_uuid],
            row_to_backpack,
        )
        .optional()
        .map_err(Into::into)
    }

    /// Lists all backpacks owned by a player UUID (ordered by `id` ascending).
    pub fn list_by_owner(&self, owner_uuid: &str) -> BackpackResult<Vec<BackpackRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, backpackUUID, tier, backpackOwnerUUID, content,
                    COALESCE(CAST(last_updated AS TEXT), ''), last_player_uuid, is_open
             FROM backpacks WHERE LOWER(backpackOwnerUUID) = LOWER(?1) ORDER BY id ASC",
        )?;
        let rows = stmt.query_map(params![owner_uuid], row_to_backpack)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Lists all backpacks in the database (capped at `limit`).
    pub fn list_all(&self, limit: usize) -> BackpackResult<Vec<BackpackRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, backpackUUID, tier, backpackOwnerUUID, content,
                    COALESCE(CAST(last_updated AS TEXT), ''), last_player_uuid, is_open
             FROM backpacks ORDER BY id ASC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], row_to_backpack)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Total number of backpacks in the database.
    pub fn backpack_count(&self) -> usize {
        let conn = self.conn.lock();
        conn.query_row("SELECT COUNT(*) FROM backpacks", [], |row| {
            row.get::<_, i64>(0)
        })
        .ok()
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(0)
    }

    /// Returns whether a backpack currently has `is_open != 0`.
    pub fn is_open(&self, backpack_uuid: &str) -> BackpackResult<bool> {
        let conn = self.conn.lock();
        let open: Option<i64> = conn
            .query_row(
                "SELECT is_open FROM backpacks WHERE backpackUUID = ?1 LIMIT 1",
                params![backpack_uuid],
                |row| row.get(0),
            )
            .optional()?;
        Ok(open.unwrap_or(0) != 0)
    }

    /// Atomically acquires the `is_open = 1` anti-dupe lock on `backpack_uuid`.
    /// Returns [`BackpackError::AlreadyOpen`] if another player already holds the lock,
    /// or [`BackpackError::NotFound`] if the UUID does not exist.
    pub fn acquire_open_lock(
        &self,
        backpack_uuid: &str,
        opener_uuid: &str,
    ) -> BackpackResult<BackpackRecord> {
        self.require_writable()?;
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let existing: Option<BackpackRecord> = tx
            .query_row(
                "SELECT id, backpackUUID, tier, backpackOwnerUUID, content,
                        COALESCE(CAST(last_updated AS TEXT), ''), last_player_uuid, is_open
                 FROM backpacks WHERE backpackUUID = ?1 LIMIT 1",
                params![backpack_uuid],
                row_to_backpack,
            )
            .optional()?;
        let Some(mut rec) = existing else {
            return Err(BackpackError::NotFound(backpack_uuid.to_owned()));
        };
        if rec.is_open {
            return Err(BackpackError::AlreadyOpen(backpack_uuid.to_owned()));
        }
        let updated = tx.execute(
            "UPDATE backpacks
             SET is_open = 1, last_player_uuid = ?2, last_updated = CURRENT_TIMESTAMP
             WHERE backpackUUID = ?1 AND is_open = 0",
            params![backpack_uuid, opener_uuid],
        )?;
        if updated == 0 {
            return Err(BackpackError::AlreadyOpen(backpack_uuid.to_owned()));
        }
        tx.commit()?;
        rec.is_open = true;
        rec.last_player_uuid = opener_uuid.to_owned();
        Ok(rec)
    }

    /// Saves serialized slot JSON contents and optionally releases `is_open = 0`.
    pub fn save_and_unlock(
        &self,
        backpack_uuid: &str,
        last_player_uuid: &str,
        content_json: &str,
        unlock: bool,
    ) -> BackpackResult<bool> {
        self.require_writable()?;
        let conn = self.conn.lock();
        let open_flag = if unlock { 0 } else { 1 };
        let changed = conn.execute(
            "UPDATE backpacks
             SET content = ?2, last_player_uuid = ?3, is_open = ?4, last_updated = CURRENT_TIMESTAMP
             WHERE backpackUUID = ?1",
            params![backpack_uuid, content_json, last_player_uuid, open_flag],
        )?;
        Ok(changed > 0)
    }

    /// Forces `is_open = 0` for a single backpack without overwriting contents.
    pub fn release_lock(&self, backpack_uuid: &str) -> BackpackResult<bool> {
        self.require_writable()?;
        let conn = self.conn.lock();
        let changed = conn.execute(
            "UPDATE backpacks SET is_open = 0 WHERE backpackUUID = ?1",
            params![backpack_uuid],
        )?;
        Ok(changed > 0)
    }

    /// Transfers backpack ownership to `new_owner_uuid`.
    pub fn transfer_owner(
        &self,
        backpack_uuid: &str,
        new_owner_uuid: &str,
    ) -> BackpackResult<bool> {
        self.require_writable()?;
        let conn = self.conn.lock();
        let changed = conn.execute(
            "UPDATE backpacks SET backpackOwnerUUID = ?2, last_updated = CURRENT_TIMESTAMP
             WHERE backpackUUID = ?1",
            params![backpack_uuid, new_owner_uuid],
        )?;
        Ok(changed > 0)
    }

    /// Deletes a backpack row by UUID.
    pub fn delete_backpack(&self, backpack_uuid: &str) -> BackpackResult<bool> {
        self.require_writable()?;
        let conn = self.conn.lock();
        let changed = conn.execute(
            "DELETE FROM backpacks WHERE backpackUUID = ?1",
            params![backpack_uuid],
        )?;
        Ok(changed > 0)
    }

    /// Inserts a player death-protection snapshot into `deaths_items`.
    pub fn save_death_items(&self, player_uuid: &str, content_json: &str) -> BackpackResult<i64> {
        self.require_writable()?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO deaths_items (playerUniqueId, content) VALUES (?1, ?2)",
            params![player_uuid, content_json],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Pops and deletes all pending `deaths_items` snapshots for a player UUID.
    pub fn take_death_items(&self, player_uuid: &str) -> BackpackResult<Vec<DeathItemsRecord>> {
        self.require_writable()?;
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut out = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT id, playerUniqueId, content FROM deaths_items
                 WHERE LOWER(playerUniqueId) = LOWER(?1) ORDER BY id ASC",
            )?;
            let rows = stmt.query_map(params![player_uuid], |row| {
                Ok(DeathItemsRecord {
                    id: row.get(0)?,
                    player_uuid: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    content_json: row.get::<_, Option<String>>(2)?.unwrap_or_else(|| "[]".to_owned()),
                })
            })?;
            for row in rows {
                out.push(row?);
            }
        }
        tx.execute(
            "DELETE FROM deaths_items WHERE LOWER(playerUniqueId) = LOWER(?1)",
            params![player_uuid],
        )?;
        tx.commit()?;
        Ok(out)
    }

    /// Lists all tables present in the database (for diagnostics/tests).
    pub fn table_names(&self) -> BackpackResult<Vec<String>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut names = Vec::new();
        for row in rows {
            names.push(row?);
        }
        Ok(names)
    }

    /// Parses stored JSON content into typed [`StoredSlot`] entries.
    pub fn parse_content(content_json: &str) -> Vec<StoredSlot> {
        let trimmed = content_json.trim();
        if trimmed.is_empty() || trimmed == "[]" {
            return Vec::new();
        }
        serde_json::from_str(trimmed).unwrap_or_default()
    }

    /// Serializes [`StoredSlot`] entries to JSON.
    pub fn encode_content(slots: &[StoredSlot]) -> BackpackResult<String> {
        Ok(serde_json::to_string(slots)?)
    }
}

fn ensure_schema(conn: &Connection) -> BackpackResult<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS backpacks(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            backpackUUID VARCHAR(36),
            tier INTEGER DEFAULT 0,
            backpackOwnerUUID VARCHAR(36),
            content JSON,
            last_updated TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
            last_player_uuid VARCHAR(36),
            is_open INTEGER DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_backpacks_uuid ON backpacks(backpackUUID);
        CREATE INDEX IF NOT EXISTS idx_backpacks_owner ON backpacks(backpackOwnerUUID);
        CREATE TABLE IF NOT EXISTS deaths_items(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            playerUniqueId VARCHAR(36),
            content JSON
        );
        CREATE TABLE IF NOT EXISTS players(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            playerName TEXT(32),
            playerUniqueId VARCHAR(36) UNIQUE
        );",
    )?;
    Ok(())
}

fn row_to_backpack(row: &rusqlite::Row<'_>) -> rusqlite::Result<BackpackRecord> {
    Ok(BackpackRecord {
        id: row.get(0)?,
        backpack_uuid: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
        tier: row.get::<_, Option<i32>>(2)?.unwrap_or(0),
        owner_uuid: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
        content_json: row
            .get::<_, Option<String>>(4)?
            .unwrap_or_else(|| "[]".to_owned()),
        last_updated: row.get::<_, Option<String>>(5)?.unwrap_or_default(),
        last_player_uuid: row.get::<_, Option<String>>(6)?.unwrap_or_default(),
        is_open: row.get::<_, Option<i64>>(7)?.unwrap_or(0) != 0,
    })
}
