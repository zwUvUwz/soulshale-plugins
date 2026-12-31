//! Extended metadata storage (`adminsuite_ext.db`) for upgraded CMI Homes (`home_meta`).
//!
//! Kept strictly separate from `cmi.sqlite.db` so CMI's 56-column `users` table schema
//! is NEVER altered or migrated.

use std::collections::HashMap;
use std::path::Path;

use chrono::Utc;
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};

use crate::error::AdminResult;

/// Rich metadata attached to a player's CMI home.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HomeMeta {
    /// Player UUID (lowercase hyphenated).
    pub player_uuid: String,
    /// Home name (case-preserved).
    pub home_name: String,
    /// Custom material icon (e.g. `RED_BED`, `DIAMOND_SWORD`).
    pub icon: String,
    /// Custom description shown in the Homes Chest GUI.
    pub description: String,
    /// Favorite star flag.
    pub favorite: bool,
    /// Total visits via `/home` or Homes GUI.
    pub visits: i64,
    /// Optional custom GUI slot index (`< 0` = auto).
    pub custom_slot: i32,
    /// Creation timestamp (Unix seconds).
    pub created_at: i64,
    /// Last updated timestamp (Unix seconds).
    pub updated_at: i64,
}

/// Thread-safe SQLite WAL storage for `adminsuite` extended metadata (`adminsuite_ext.db`).
#[derive(Debug)]
pub struct ExtStorage {
    conn: Mutex<Connection>,
}

impl ExtStorage {
    /// Opens or creates `adminsuite_ext.db` in WAL mode.
    pub fn open(path: &Path) -> AdminResult<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    /// Opens an in-memory instance for tests.
    pub fn in_memory() -> AdminResult<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> AdminResult<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;

             CREATE TABLE IF NOT EXISTS home_meta (
                 player_uuid TEXT    NOT NULL,
                 home_name   TEXT    NOT NULL,
                 name_lower  TEXT    NOT NULL,
                 icon        TEXT    NOT NULL DEFAULT 'RED_BED',
                 description TEXT    NOT NULL DEFAULT '',
                 favorite    INTEGER NOT NULL DEFAULT 0,
                 visits      INTEGER NOT NULL DEFAULT 0,
                 custom_slot INTEGER NOT NULL DEFAULT -1,
                 created_at  INTEGER NOT NULL,
                 updated_at  INTEGER NOT NULL,
                 PRIMARY KEY (player_uuid, name_lower)
             );

             CREATE TABLE IF NOT EXISTS chatcolor_prefs (
                 player_uuid TEXT    PRIMARY KEY,
                 color       TEXT    NOT NULL,
                 updated_at  INTEGER NOT NULL
             );",
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Ensures a metadata row exists for `(player_uuid, home_name)`.
    pub fn ensure_home(&self, player_uuid: &str, home_name: &str) -> AdminResult<HomeMeta> {
        let uuid_l = player_uuid.to_ascii_lowercase();
        let name_l = home_name.to_ascii_lowercase();
        if let Some(existing) = self.get_home(&uuid_l, home_name)? {
            return Ok(existing);
        }
        let now = Utc::now().timestamp();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT OR IGNORE INTO home_meta (
                player_uuid, home_name, name_lower, icon, description,
                favorite, visits, custom_slot, created_at, updated_at
             ) VALUES (?1, ?2, ?3, 'RED_BED', '', 0, 0, -1, ?4, ?4)",
            params![uuid_l, home_name, name_l, now],
        )?;
        drop(conn);
        Ok(HomeMeta {
            player_uuid: uuid_l,
            home_name: home_name.to_owned(),
            icon: "RED_BED".to_owned(),
            description: String::new(),
            favorite: false,
            visits: 0,
            custom_slot: -1,
            created_at: now,
            updated_at: now,
        })
    }

    /// Fetches metadata for a single home (case-insensitive).
    pub fn get_home(&self, player_uuid: &str, home_name: &str) -> AdminResult<Option<HomeMeta>> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT player_uuid, home_name, icon, description, favorite, visits, custom_slot, created_at, updated_at
             FROM home_meta
             WHERE LOWER(player_uuid) = LOWER(?1) AND name_lower = LOWER(?2) LIMIT 1",
            params![player_uuid, home_name],
            map_home_meta,
        )
        .optional()
        .map_err(Into::into)
    }

    /// Lists all home metadata rows for a player keyed by lowercase home name.
    pub fn list_for_player(&self, player_uuid: &str) -> AdminResult<HashMap<String, HomeMeta>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT player_uuid, home_name, icon, description, favorite, visits, custom_slot, created_at, updated_at
             FROM home_meta WHERE LOWER(player_uuid) = LOWER(?1)",
        )?;
        let rows = stmt.query_map(params![player_uuid], map_home_meta)?;
        let mut map = HashMap::new();
        for row in rows {
            let meta = row?;
            map.insert(meta.home_name.to_ascii_lowercase(), meta);
        }
        Ok(map)
    }

    /// Updates a home's GUI icon material.
    pub fn set_icon(&self, player_uuid: &str, home_name: &str, icon: &str) -> AdminResult<()> {
        self.ensure_home(player_uuid, home_name)?;
        let now = Utc::now().timestamp();
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE home_meta SET icon = ?1, updated_at = ?2
             WHERE LOWER(player_uuid) = LOWER(?3) AND name_lower = LOWER(?4)",
            params![icon.trim(), now, player_uuid, home_name],
        )?;
        Ok(())
    }

    /// Updates a home's description.
    pub fn set_description(&self, player_uuid: &str, home_name: &str, desc: &str) -> AdminResult<()> {
        self.ensure_home(player_uuid, home_name)?;
        let now = Utc::now().timestamp();
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE home_meta SET description = ?1, updated_at = ?2
             WHERE LOWER(player_uuid) = LOWER(?3) AND name_lower = LOWER(?4)",
            params![desc.trim(), now, player_uuid, home_name],
        )?;
        Ok(())
    }

    /// Toggles a home's favorite star and returns the new value.
    pub fn toggle_favorite(&self, player_uuid: &str, home_name: &str) -> AdminResult<bool> {
        let current = self.ensure_home(player_uuid, home_name)?;
        let next = !current.favorite;
        let now = Utc::now().timestamp();
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE home_meta SET favorite = ?1, updated_at = ?2
             WHERE LOWER(player_uuid) = LOWER(?3) AND name_lower = LOWER(?4)",
            params![i32::from(next), now, player_uuid, home_name],
        )?;
        Ok(next)
    }

    /// Increments visit counter on teleport.
    pub fn record_visit(&self, player_uuid: &str, home_name: &str) -> AdminResult<()> {
        self.ensure_home(player_uuid, home_name)?;
        let now = Utc::now().timestamp();
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE home_meta SET visits = visits + 1, updated_at = ?1
             WHERE LOWER(player_uuid) = LOWER(?2) AND name_lower = LOWER(?3)",
            params![now, player_uuid, home_name],
        )?;
        Ok(())
    }

    /// Deletes metadata when a home is deleted.
    pub fn delete_home(&self, player_uuid: &str, home_name: &str) -> AdminResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "DELETE FROM home_meta WHERE LOWER(player_uuid) = LOWER(?1) AND name_lower = LOWER(?2)",
            params![player_uuid, home_name],
        )?;
        Ok(())
    }

    /// Mirrors a player's active ChatColor2 selection into `adminsuite_ext.db`.
    pub fn upsert_chatcolor(&self, player_uuid: &str, color: &str) -> AdminResult<()> {
        let uuid_l = player_uuid.to_ascii_lowercase();
        let now = Utc::now().timestamp();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO chatcolor_prefs (player_uuid, color, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(player_uuid) DO UPDATE SET
                 color = excluded.color,
                 updated_at = excluded.updated_at",
            params![uuid_l, color, now],
        )?;
        Ok(())
    }

    /// Reads a player's mirrored ChatColor2 selection from `adminsuite_ext.db`.
    pub fn get_chatcolor(&self, player_uuid: &str) -> AdminResult<Option<String>> {
        let uuid_l = player_uuid.to_ascii_lowercase();
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT color FROM chatcolor_prefs WHERE player_uuid = ?1 LIMIT 1",
            params![uuid_l],
            |r| r.get(0),
        )
        .optional()
        .map_err(Into::into)
    }
}

fn map_home_meta(row: &rusqlite::Row<'_>) -> rusqlite::Result<HomeMeta> {
    Ok(HomeMeta {
        player_uuid: row.get(0)?,
        home_name: row.get(1)?,
        icon: row.get(2)?,
        description: row.get(3)?,
        favorite: row.get::<_, i64>(4)? != 0,
        visits: row.get(5)?,
        custom_slot: row.get(6)?,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
    })
}
