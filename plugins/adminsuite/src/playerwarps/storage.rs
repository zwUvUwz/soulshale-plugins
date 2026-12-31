//! SQLite WAL persistence (`playerwarps.db`) and JSON/YAML migration export/import.

use std::path::Path;

use chrono::Utc;
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::error::{PlayerWarpsError, PwResult};
use super::model::{
    AccessKind, AccessMode, ExportBundle, Warp, WarpAccessEntry, WarpFavorite, WarpRating,
    WarpRecent, WarpStats, WarpView,
};

/// Input payload for creating a new warp.
#[derive(Clone, Debug)]
pub struct NewWarp {
    /// Display name.
    pub name: String,
    /// Owner UUID string.
    pub owner_uuid: String,
    /// Owner username.
    pub owner_name: String,
    /// Target world name.
    pub world: String,
    /// X coordinate.
    pub x: f64,
    /// Y coordinate.
    pub y: f64,
    /// Z coordinate.
    pub z: f64,
    /// Yaw.
    pub yaw: f32,
    /// Pitch.
    pub pitch: f32,
    /// Default currency name.
    pub currency: String,
    /// `true` for Server/Official Warps (`/setwarp` or CMI `Warps.yml` imports).
    pub is_server_warp: bool,
}

/// Summary statistics across the entire database.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DatabaseStats {
    /// Total warps.
    pub total_warps: u64,
    /// Total visits summed across all warps.
    pub total_visits: u64,
    /// Total ratings.
    pub total_ratings: u64,
    /// Total favorites.
    pub total_favorites: u64,
    /// Total whitelist/blacklist entries.
    pub total_access_entries: u64,
}

/// Summary returned by [`WarpStorage::import_bundle`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    /// Warps inserted or updated.
    pub warps: usize,
    /// Ratings imported.
    pub ratings: usize,
    /// Favorites imported.
    pub favorites: usize,
    /// Recents imported.
    pub recents: usize,
    /// Access list entries imported.
    pub access: usize,
}

/// Thread-safe SQLite WAL storage engine for `playerwarps`.
#[derive(Debug)]
pub struct WarpStorage {
    conn: Mutex<Connection>,
}

impl WarpStorage {
    /// Opens (or creates) `db_path` in WAL mode with foreign keys enabled.
    pub fn open(db_path: &Path) -> PwResult<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(db_path)?;
        Self::init_conn(conn)
    }

    /// Opens an in-memory SQLite database (primarily for unit tests).
    pub fn in_memory() -> PwResult<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init_conn(conn)
    }

    fn init_conn(conn: Connection) -> PwResult<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;

             CREATE TABLE IF NOT EXISTS warps (
                 id             INTEGER PRIMARY KEY AUTOINCREMENT,
                 name           TEXT    NOT NULL,
                 name_lower     TEXT    NOT NULL,
                 owner_uuid     TEXT    NOT NULL,
                 owner_name     TEXT    NOT NULL,
                 world          TEXT    NOT NULL,
                 x              REAL    NOT NULL,
                 y              REAL    NOT NULL,
                 z              REAL    NOT NULL,
                 yaw            REAL    NOT NULL,
                 pitch          REAL    NOT NULL,
                 description    TEXT    NOT NULL DEFAULT '',
                 category       TEXT    NOT NULL DEFAULT '',
                 icon           TEXT    NOT NULL DEFAULT '',
                 access_mode    TEXT    NOT NULL DEFAULT 'public',
                 teleport_price REAL    NOT NULL DEFAULT 0.0,
                 currency       TEXT    NOT NULL DEFAULT '',
                 visits         INTEGER NOT NULL DEFAULT 0,
                 created_at     INTEGER NOT NULL,
                 updated_at     INTEGER NOT NULL,
                 earned         REAL    NOT NULL DEFAULT 0.0,
                 is_server_warp INTEGER NOT NULL DEFAULT 0
             );

             CREATE INDEX IF NOT EXISTS idx_warps_name_lower ON warps(name_lower);
             CREATE INDEX IF NOT EXISTS idx_warps_owner_uuid ON warps(owner_uuid);
             CREATE INDEX IF NOT EXISTS idx_warps_category   ON warps(category);

             CREATE TABLE IF NOT EXISTS warp_ratings (
                 warp_id    INTEGER NOT NULL REFERENCES warps(id) ON DELETE CASCADE,
                 rater_uuid TEXT    NOT NULL,
                 stars      INTEGER NOT NULL CHECK(stars BETWEEN 1 AND 5),
                 PRIMARY KEY (warp_id, rater_uuid)
             );

             CREATE TABLE IF NOT EXISTS warp_favorites (
                 player_uuid TEXT    NOT NULL,
                 warp_id     INTEGER NOT NULL REFERENCES warps(id) ON DELETE CASCADE,
                 PRIMARY KEY (player_uuid, warp_id)
             );

             CREATE TABLE IF NOT EXISTS warp_recents (
                 player_uuid TEXT    NOT NULL,
                 warp_id     INTEGER NOT NULL REFERENCES warps(id) ON DELETE CASCADE,
                 visited_at  INTEGER NOT NULL,
                 PRIMARY KEY (player_uuid, warp_id)
             );

             CREATE INDEX IF NOT EXISTS idx_warp_recents_player_time
                 ON warp_recents(player_uuid, visited_at DESC);

             CREATE TABLE IF NOT EXISTS warp_access (
                 warp_id     INTEGER NOT NULL REFERENCES warps(id) ON DELETE CASCADE,
                 target_uuid TEXT    NOT NULL,
                 target_name TEXT    NOT NULL DEFAULT '',
                 kind        TEXT    NOT NULL CHECK(kind IN ('whitelist', 'blacklist')),
                 added_at    INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY (warp_id, target_uuid, kind)
             );",
        )?;
        // Additive schema migration for pre-existing playerwarps.db without `is_server_warp`.
        let has_server_col: bool = {
            let mut stmt = conn.prepare("PRAGMA table_info(warps)")?;
            let cols = stmt.query_map([], |r| r.get::<_, String>(1))?;
            let mut found = false;
            for col in cols {
                if col?.eq_ignore_ascii_case("is_server_warp") {
                    found = true;
                    break;
                }
            }
            found
        };
        if !has_server_col {
            conn.execute(
                "ALTER TABLE warps ADD COLUMN is_server_warp INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    // ------------------------------------------------------------------------
    // Warp CRUD
    // ------------------------------------------------------------------------

    /// Inserts a new warp, enforcing uniqueness according to `case_sensitive`.
    pub fn create_warp(&self, input: &NewWarp, case_sensitive: bool) -> PwResult<Warp> {
        let conn = self.conn.lock();
        if Self::name_exists_locked(&conn, &input.name, case_sensitive, None)? {
            return Err(PlayerWarpsError::WarpAlreadyExists(input.name.clone()));
        }
        let now = Utc::now().timestamp();
        let name_lower = input.name.to_ascii_lowercase();
        conn.execute(
            "INSERT INTO warps (
                 name, name_lower, owner_uuid, owner_name,
                 world, x, y, z, yaw, pitch,
                 description, category, icon, access_mode,
                 teleport_price, currency, visits, created_at, updated_at, earned, is_server_warp
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, '', '', '', 'public', 0.0, ?11, 0, ?12, ?12, 0.0, ?13)",
            params![
                input.name,
                name_lower,
                input.owner_uuid,
                input.owner_name,
                input.world,
                input.x,
                input.y,
                input.z,
                f64::from(input.yaw),
                f64::from(input.pitch),
                input.currency,
                now,
                i32::from(input.is_server_warp),
            ],
        )?;
        let id = conn.last_insert_rowid();
        Self::get_warp_by_id_locked(&conn, id)?
            .ok_or_else(|| PlayerWarpsError::WarpNotFound(input.name.clone()))
    }

    /// Looks up a warp by name (`case_sensitive` controls matching semantics).
    pub fn get_warp_by_name(&self, name: &str, case_sensitive: bool) -> PwResult<Option<Warp>> {
        let conn = self.conn.lock();
        Self::get_warp_by_name_locked(&conn, name, case_sensitive)
    }

    /// Looks up a warp by numeric ID.
    pub fn get_warp_by_id(&self, id: i64) -> PwResult<Option<Warp>> {
        let conn = self.conn.lock();
        Self::get_warp_by_id_locked(&conn, id)
    }

    /// Looks up a warp with its aggregated stats by name.
    pub fn get_warp_view_by_name(
        &self,
        name: &str,
        case_sensitive: bool,
    ) -> PwResult<Option<WarpView>> {
        let conn = self.conn.lock();
        let Some(warp) = Self::get_warp_by_name_locked(&conn, name, case_sensitive)? else {
            return Ok(None);
        };
        let stats = Self::stats_for_warp_locked(&conn, warp.id)?;
        Ok(Some(WarpView { warp, stats }))
    }

    /// Looks up a warp with its aggregated stats by ID.
    pub fn get_warp_view_by_id(&self, id: i64) -> PwResult<Option<WarpView>> {
        let conn = self.conn.lock();
        let Some(warp) = Self::get_warp_by_id_locked(&conn, id)? else {
            return Ok(None);
        };
        let stats = Self::stats_for_warp_locked(&conn, warp.id)?;
        Ok(Some(WarpView { warp, stats }))
    }

    /// Returns all warps with their stats.
    pub fn list_all_warp_views(&self) -> PwResult<Vec<WarpView>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(WARP_VIEW_SELECT_SQL)?;
        let rows = stmt.query_map([], map_warp_view_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Returns all warps owned by `owner_uuid` with their stats.
    pub fn list_owner_warp_views(&self, owner_uuid: &str) -> PwResult<Vec<WarpView>> {
        let conn = self.conn.lock();
        let sql = format!("{WARP_VIEW_SELECT_SQL} WHERE LOWER(w.owner_uuid) = LOWER(?1)");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![owner_uuid], map_warp_view_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Returns warps favorited by `player_uuid` with their stats.
    pub fn list_favorite_warp_views(&self, player_uuid: &str) -> PwResult<Vec<WarpView>> {
        let conn = self.conn.lock();
        let sql = format!(
            "{WARP_VIEW_SELECT_SQL}
             INNER JOIN warp_favorites f ON f.warp_id = w.id
             WHERE LOWER(f.player_uuid) = LOWER(?1)"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![player_uuid], map_warp_view_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Returns warps recently visited by `player_uuid`, newest visit first.
    pub fn list_recent_warp_views(&self, player_uuid: &str) -> PwResult<Vec<WarpView>> {
        let conn = self.conn.lock();
        let sql = format!(
            "{WARP_VIEW_SELECT_SQL}
             INNER JOIN warp_recents rc ON rc.warp_id = w.id
             WHERE LOWER(rc.player_uuid) = LOWER(?1)
             ORDER BY rc.visited_at DESC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![player_uuid], map_warp_view_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Counts total warps in the database.
    pub fn total_warp_count(&self) -> PwResult<u32> {
        let conn = self.conn.lock();
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM warps", [], |r| r.get(0))?;
        Ok(u32::try_from(count.max(0)).unwrap_or(u32::MAX))
    }

    /// Counts warps owned by `owner_uuid`.
    pub fn player_warp_count(&self, owner_uuid: &str) -> PwResult<u32> {
        let conn = self.conn.lock();
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM warps WHERE LOWER(owner_uuid) = LOWER(?1)",
            params![owner_uuid],
            |r| r.get(0),
        )?;
        Ok(u32::try_from(count.max(0)).unwrap_or(u32::MAX))
    }

    /// Counts favorites for `player_uuid`.
    pub fn player_favorite_count(&self, player_uuid: &str) -> PwResult<u32> {
        let conn = self.conn.lock();
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM warp_favorites WHERE LOWER(player_uuid) = LOWER(?1)",
            params![player_uuid],
            |r| r.get(0),
        )?;
        Ok(u32::try_from(count.max(0)).unwrap_or(u32::MAX))
    }

    /// Deletes a warp by ID (cascading ratings, favorites, recents, and access lists).
    pub fn delete_warp(&self, id: i64) -> PwResult<bool> {
        let conn = self.conn.lock();
        let changed = conn.execute("DELETE FROM warps WHERE id = ?1", params![id])?;
        Ok(changed > 0)
    }

    /// Renames a warp, enforcing uniqueness according to `case_sensitive`.
    pub fn rename_warp(&self, id: i64, new_name: &str, case_sensitive: bool) -> PwResult<Warp> {
        let conn = self.conn.lock();
        if Self::name_exists_locked(&conn, new_name, case_sensitive, Some(id))? {
            return Err(PlayerWarpsError::WarpAlreadyExists(new_name.to_owned()));
        }
        let now = Utc::now().timestamp();
        let changed = conn.execute(
            "UPDATE warps SET name = ?1, name_lower = ?2, updated_at = ?3 WHERE id = ?4",
            params![new_name, new_name.to_ascii_lowercase(), now, id],
        )?;
        if changed == 0 {
            return Err(PlayerWarpsError::WarpNotFound(id.to_string()));
        }
        Self::get_warp_by_id_locked(&conn, id)?
            .ok_or_else(|| PlayerWarpsError::WarpNotFound(id.to_string()))
    }

    /// Updates a warp's location.
    #[allow(clippy::too_many_arguments)]
    pub fn update_location(
        &self,
        id: i64,
        world: &str,
        x: f64,
        y: f64,
        z: f64,
        yaw: f32,
        pitch: f32,
    ) -> PwResult<Warp> {
        let conn = self.conn.lock();
        let now = Utc::now().timestamp();
        let changed = conn.execute(
            "UPDATE warps SET world = ?1, x = ?2, y = ?3, z = ?4, yaw = ?5, pitch = ?6, updated_at = ?7 WHERE id = ?8",
            params![world, x, y, z, f64::from(yaw), f64::from(pitch), now, id],
        )?;
        if changed == 0 {
            return Err(PlayerWarpsError::WarpNotFound(id.to_string()));
        }
        Self::get_warp_by_id_locked(&conn, id)?
            .ok_or_else(|| PlayerWarpsError::WarpNotFound(id.to_string()))
    }

    /// Updates a warp's multiline description.
    pub fn update_description(&self, id: i64, description: &str) -> PwResult<Warp> {
        let conn = self.conn.lock();
        let now = Utc::now().timestamp();
        let changed = conn.execute(
            "UPDATE warps SET description = ?1, updated_at = ?2 WHERE id = ?3",
            params![description, now, id],
        )?;
        if changed == 0 {
            return Err(PlayerWarpsError::WarpNotFound(id.to_string()));
        }
        Self::get_warp_by_id_locked(&conn, id)?
            .ok_or_else(|| PlayerWarpsError::WarpNotFound(id.to_string()))
    }

    /// Updates a warp's category id (empty to unset).
    pub fn update_category(&self, id: i64, category: &str) -> PwResult<Warp> {
        let conn = self.conn.lock();
        let now = Utc::now().timestamp();
        let changed = conn.execute(
            "UPDATE warps SET category = ?1, updated_at = ?2 WHERE id = ?3",
            params![category, now, id],
        )?;
        if changed == 0 {
            return Err(PlayerWarpsError::WarpNotFound(id.to_string()));
        }
        Self::get_warp_by_id_locked(&conn, id)?
            .ok_or_else(|| PlayerWarpsError::WarpNotFound(id.to_string()))
    }

    /// Updates a warp's icon material key (empty to reset to default).
    pub fn update_icon(&self, id: i64, icon: &str) -> PwResult<Warp> {
        let conn = self.conn.lock();
        let now = Utc::now().timestamp();
        let changed = conn.execute(
            "UPDATE warps SET icon = ?1, updated_at = ?2 WHERE id = ?3",
            params![icon, now, id],
        )?;
        if changed == 0 {
            return Err(PlayerWarpsError::WarpNotFound(id.to_string()));
        }
        Self::get_warp_by_id_locked(&conn, id)?
            .ok_or_else(|| PlayerWarpsError::WarpNotFound(id.to_string()))
    }

    /// Updates a warp's access mode.
    pub fn update_access_mode(&self, id: i64, mode: AccessMode) -> PwResult<Warp> {
        let conn = self.conn.lock();
        let now = Utc::now().timestamp();
        let changed = conn.execute(
            "UPDATE warps SET access_mode = ?1, updated_at = ?2 WHERE id = ?3",
            params![mode.as_str(), now, id],
        )?;
        if changed == 0 {
            return Err(PlayerWarpsError::WarpNotFound(id.to_string()));
        }
        Self::get_warp_by_id_locked(&conn, id)?
            .ok_or_else(|| PlayerWarpsError::WarpNotFound(id.to_string()))
    }

    /// Updates a warp's teleport price and currency.
    pub fn update_price(&self, id: i64, price: f64, currency: &str) -> PwResult<Warp> {
        let conn = self.conn.lock();
        let now = Utc::now().timestamp();
        let clean_price = if price.is_finite() && price > 0.0 {
            price
        } else {
            0.0
        };
        let changed = conn.execute(
            "UPDATE warps SET teleport_price = ?1, currency = ?2, updated_at = ?3 WHERE id = ?4",
            params![clean_price, currency, now, id],
        )?;
        if changed == 0 {
            return Err(PlayerWarpsError::WarpNotFound(id.to_string()));
        }
        Self::get_warp_by_id_locked(&conn, id)?
            .ok_or_else(|| PlayerWarpsError::WarpNotFound(id.to_string()))
    }

    /// Transfers warp ownership to a new player.
    pub fn transfer_owner(
        &self,
        id: i64,
        new_owner_uuid: &str,
        new_owner_name: &str,
    ) -> PwResult<Warp> {
        let conn = self.conn.lock();
        let now = Utc::now().timestamp();
        let changed = conn.execute(
            "UPDATE warps SET owner_uuid = ?1, owner_name = ?2, updated_at = ?3 WHERE id = ?4",
            params![new_owner_uuid, new_owner_name, now, id],
        )?;
        if changed == 0 {
            return Err(PlayerWarpsError::WarpNotFound(id.to_string()));
        }
        Self::get_warp_by_id_locked(&conn, id)?
            .ok_or_else(|| PlayerWarpsError::WarpNotFound(id.to_string()))
    }

    /// Updates cached `owner_name` when a player joins with a renamed username.
    pub fn update_owner_name(&self, owner_uuid: &str, owner_name: &str) -> PwResult<usize> {
        let conn = self.conn.lock();
        let n = conn.execute(
            "UPDATE warps SET owner_name = ?1 WHERE LOWER(owner_uuid) = LOWER(?2) AND owner_name != ?1",
            params![owner_name, owner_uuid],
        )?;
        let _ = conn.execute(
            "UPDATE warp_access SET target_name = ?1 WHERE LOWER(target_uuid) = LOWER(?2) AND target_name != ?1",
            params![owner_name, owner_uuid],
        );
        Ok(n)
    }

    /// Records a warp visit: increments `visits`, adds `earned_delta`, and upserts `warp_recents`.
    pub fn record_visit(
        &self,
        warp_id: i64,
        visitor_uuid: &str,
        earned_delta: f64,
    ) -> PwResult<()> {
        let conn = self.conn.lock();
        let now = Utc::now().timestamp();
        let delta = if earned_delta.is_finite() && earned_delta > 0.0 {
            earned_delta
        } else {
            0.0
        };
        conn.execute(
            "UPDATE warps SET visits = visits + 1, earned = earned + ?1 WHERE id = ?2",
            params![delta, warp_id],
        )?;
        conn.execute(
            "INSERT INTO warp_recents (player_uuid, warp_id, visited_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(player_uuid, warp_id) DO UPDATE SET visited_at = excluded.visited_at",
            params![visitor_uuid, warp_id, now],
        )?;
        Ok(())
    }

    /// Atomically withdraws and resets `earned` from a warp's bank, returning the withdrawn amount.
    pub fn withdraw_earned(&self, warp_id: i64) -> PwResult<f64> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let earned: Option<f64> = tx
            .query_row(
                "SELECT earned FROM warps WHERE id = ?1",
                params![warp_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(amount) = earned else {
            return Err(PlayerWarpsError::WarpNotFound(warp_id.to_string()));
        };
        if !amount.is_finite() || amount <= 0.0 {
            return Ok(0.0);
        }
        tx.execute(
            "UPDATE warps SET earned = 0.0 WHERE id = ?1",
            params![warp_id],
        )?;
        tx.commit()?;
        Ok(amount)
    }

    /// Restores `amount` back into a warp's `earned` bank balance (e.g. if economy deposit failed).
    pub fn refund_earned(&self, warp_id: i64, amount: f64) -> PwResult<()> {
        if !amount.is_finite() || amount <= 0.0 {
            return Ok(());
        }
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE warps SET earned = earned + ?1 WHERE id = ?2",
            params![amount, warp_id],
        )?;
        Ok(())
    }

    // ------------------------------------------------------------------------
    // Ratings
    // ------------------------------------------------------------------------

    /// Inserts or updates a player's 1..=5 star rating for a warp.
    pub fn set_rating(&self, warp_id: i64, rater_uuid: &str, stars: u8) -> PwResult<()> {
        if !(1..=5).contains(&stars) {
            return Err(PlayerWarpsError::InvalidArgument(
                "stars must be between 1 and 5".to_owned(),
            ));
        }
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO warp_ratings (warp_id, rater_uuid, stars)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(warp_id, rater_uuid) DO UPDATE SET stars = excluded.stars",
            params![warp_id, rater_uuid, i64::from(stars)],
        )?;
        Ok(())
    }

    /// Removes a player's rating for a warp. Returns `true` if a rating existed.
    pub fn remove_rating(&self, warp_id: i64, rater_uuid: &str) -> PwResult<bool> {
        let conn = self.conn.lock();
        let changed = conn.execute(
            "DELETE FROM warp_ratings WHERE warp_id = ?1 AND LOWER(rater_uuid) = LOWER(?2)",
            params![warp_id, rater_uuid],
        )?;
        Ok(changed > 0)
    }

    /// Returns a player's current rating for a warp, if any.
    pub fn get_player_rating(&self, warp_id: i64, rater_uuid: &str) -> PwResult<Option<u8>> {
        let conn = self.conn.lock();
        let val: Option<i64> = conn
            .query_row(
                "SELECT stars FROM warp_ratings WHERE warp_id = ?1 AND LOWER(rater_uuid) = LOWER(?2)",
                params![warp_id, rater_uuid],
                |r| r.get(0),
            )
            .optional()?;
        Ok(val.and_then(|v| u8::try_from(v).ok()))
    }

    // ------------------------------------------------------------------------
    // Favorites
    // ------------------------------------------------------------------------

    /// Toggles favorite status for `(player_uuid, warp_id)`. Returns `true` if now favorited.
    pub fn toggle_favorite(&self, player_uuid: &str, warp_id: i64) -> PwResult<bool> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let removed = tx.execute(
            "DELETE FROM warp_favorites WHERE LOWER(player_uuid) = LOWER(?1) AND warp_id = ?2",
            params![player_uuid, warp_id],
        )?;
        let now_fav = if removed > 0 {
            false
        } else {
            tx.execute(
                "INSERT OR IGNORE INTO warp_favorites (player_uuid, warp_id) VALUES (?1, ?2)",
                params![player_uuid, warp_id],
            )?;
            true
        };
        tx.commit()?;
        Ok(now_fav)
    }

    /// Returns `true` if `player_uuid` has favorited `warp_id`.
    pub fn is_favorite(&self, player_uuid: &str, warp_id: i64) -> PwResult<bool> {
        let conn = self.conn.lock();
        let found: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM warp_favorites WHERE LOWER(player_uuid) = LOWER(?1) AND warp_id = ?2",
                params![player_uuid, warp_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    }

    // ------------------------------------------------------------------------
    // Access Lists (Whitelist / Blacklist)
    // ------------------------------------------------------------------------

    /// Adds (or updates) a player on a warp's whitelist or blacklist.
    pub fn add_access(
        &self,
        warp_id: i64,
        target_uuid: &str,
        target_name: &str,
        kind: AccessKind,
    ) -> PwResult<()> {
        let conn = self.conn.lock();
        let now = Utc::now().timestamp();
        conn.execute(
            "INSERT INTO warp_access (warp_id, target_uuid, target_name, kind, added_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(warp_id, target_uuid, kind) DO UPDATE SET
                 target_name = excluded.target_name,
                 added_at = excluded.added_at",
            params![warp_id, target_uuid, target_name, kind.as_str(), now],
        )?;
        Ok(())
    }

    /// Removes a player from a warp's whitelist or blacklist.
    pub fn remove_access(
        &self,
        warp_id: i64,
        target_uuid: &str,
        kind: AccessKind,
    ) -> PwResult<bool> {
        let conn = self.conn.lock();
        let changed = conn.execute(
            "DELETE FROM warp_access
             WHERE warp_id = ?1 AND LOWER(target_uuid) = LOWER(?2) AND kind = ?3",
            params![warp_id, target_uuid, kind.as_str()],
        )?;
        Ok(changed > 0)
    }

    /// Clears all entries of `kind` for `warp_id`.
    pub fn clear_access(&self, warp_id: i64, kind: AccessKind) -> PwResult<usize> {
        let conn = self.conn.lock();
        let changed = conn.execute(
            "DELETE FROM warp_access WHERE warp_id = ?1 AND kind = ?2",
            params![warp_id, kind.as_str()],
        )?;
        Ok(changed)
    }

    /// Checks whether `target_uuid` is in `kind` list for `warp_id`.
    pub fn has_access(&self, warp_id: i64, target_uuid: &str, kind: AccessKind) -> PwResult<bool> {
        let conn = self.conn.lock();
        let found: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM warp_access
                 WHERE warp_id = ?1 AND LOWER(target_uuid) = LOWER(?2) AND kind = ?3",
                params![warp_id, target_uuid, kind.as_str()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    }

    /// Lists all entries of `kind` for `warp_id`.
    pub fn list_access(&self, warp_id: i64, kind: AccessKind) -> PwResult<Vec<WarpAccessEntry>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT warp_id, target_uuid, target_name, kind, added_at
             FROM warp_access
             WHERE warp_id = ?1 AND kind = ?2
             ORDER BY added_at DESC, target_name ASC",
        )?;
        let rows = stmt.query_map(params![warp_id, kind.as_str()], |row| {
            let kind_str: String = row.get(3)?;
            Ok(WarpAccessEntry {
                warp_id: row.get(0)?,
                target_uuid: row.get(1)?,
                target_name: row.get(2)?,
                kind: AccessKind::parse(&kind_str).unwrap_or(kind),
                added_at: row.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Looks up a known `(uuid, name)` pair from existing warp owners or access entries.
    pub fn lookup_known_player(&self, name: &str) -> PwResult<Option<(String, String)>> {
        let conn = self.conn.lock();
        if let Some(found) = conn
            .query_row(
                "SELECT owner_uuid, owner_name FROM warps WHERE LOWER(owner_name) = LOWER(?1) LIMIT 1",
                params![name],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
        {
            return Ok(Some(found));
        }
        let found = conn
            .query_row(
                "SELECT target_uuid, target_name FROM warp_access WHERE LOWER(target_name) = LOWER(?1) LIMIT 1",
                params![name],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        Ok(found)
    }

    // ------------------------------------------------------------------------
    // Stats & Export / Import
    // ------------------------------------------------------------------------

    /// Computes global database summary stats.
    pub fn database_stats(&self) -> PwResult<DatabaseStats> {
        let conn = self.conn.lock();
        let (total_warps, total_visits): (i64, i64) = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(visits), 0) FROM warps",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let total_ratings: i64 =
            conn.query_row("SELECT COUNT(*) FROM warp_ratings", [], |r| r.get(0))?;
        let total_favorites: i64 =
            conn.query_row("SELECT COUNT(*) FROM warp_favorites", [], |r| r.get(0))?;
        let total_access_entries: i64 =
            conn.query_row("SELECT COUNT(*) FROM warp_access", [], |r| r.get(0))?;
        Ok(DatabaseStats {
            total_warps: total_warps.max(0) as u64,
            total_visits: total_visits.max(0) as u64,
            total_ratings: total_ratings.max(0) as u64,
            total_favorites: total_favorites.max(0) as u64,
            total_access_entries: total_access_entries.max(0) as u64,
        })
    }

    /// Exports the entire database into a portable [`ExportBundle`].
    pub fn export_bundle(&self) -> PwResult<ExportBundle> {
        let conn = self.conn.lock();
        let mut warps = Vec::new();
        {
            let mut stmt = conn.prepare(WARP_SELECT_SQL)?;
            let rows = stmt.query_map([], map_warp_row)?;
            for r in rows {
                warps.push(r?);
            }
        }
        let mut ratings = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT warp_id, rater_uuid, stars FROM warp_ratings ORDER BY warp_id, rater_uuid",
            )?;
            let rows = stmt.query_map([], |row| {
                let s: i64 = row.get(2)?;
                Ok(WarpRating {
                    warp_id: row.get(0)?,
                    rater_uuid: row.get(1)?,
                    stars: s.clamp(1, 5) as u8,
                })
            })?;
            for r in rows {
                ratings.push(r?);
            }
        }
        let mut favorites = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT player_uuid, warp_id FROM warp_favorites ORDER BY player_uuid, warp_id",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(WarpFavorite {
                    player_uuid: row.get(0)?,
                    warp_id: row.get(1)?,
                })
            })?;
            for r in rows {
                favorites.push(r?);
            }
        }
        let mut recents = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT player_uuid, warp_id, visited_at FROM warp_recents ORDER BY visited_at DESC",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(WarpRecent {
                    player_uuid: row.get(0)?,
                    warp_id: row.get(1)?,
                    visited_at: row.get(2)?,
                })
            })?;
            for r in rows {
                recents.push(r?);
            }
        }
        let mut access = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT warp_id, target_uuid, target_name, kind, added_at FROM warp_access ORDER BY warp_id, kind, target_uuid",
            )?;
            let rows = stmt.query_map([], |row| {
                let k: String = row.get(3)?;
                Ok(WarpAccessEntry {
                    warp_id: row.get(0)?,
                    target_uuid: row.get(1)?,
                    target_name: row.get(2)?,
                    kind: AccessKind::parse(&k).unwrap_or(AccessKind::Whitelist),
                    added_at: row.get(4)?,
                })
            })?;
            for r in rows {
                access.push(r?);
            }
        }

        Ok(ExportBundle {
            format_version: 1,
            exported_at: Utc::now().timestamp(),
            warps,
            ratings,
            favorites,
            recents,
            access,
        })
    }

    /// Exports the database to a `.json` or `.yml`/`.yaml` file (detected by extension).
    pub fn export_to_file(&self, path: &Path) -> PwResult<ExportBundle> {
        let bundle = self.export_bundle()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let is_yaml = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("yml") || e.eq_ignore_ascii_case("yaml"));
        let content = if is_yaml {
            serde_yaml::to_string(&bundle)?
        } else {
            serde_json::to_string_pretty(&bundle)?
        };
        std::fs::write(path, content)?;
        Ok(bundle)
    }

    /// Imports an [`ExportBundle`] transactionally, preserving IDs or remapping cleanly on conflict.
    pub fn import_bundle(&self, bundle: &ExportBundle) -> PwResult<ImportReport> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut id_map = std::collections::HashMap::<i64, i64>::new();
        let mut report = ImportReport::default();

        for w in &bundle.warps {
            let name_lower = w.name.to_ascii_lowercase();
            let existing_id: Option<i64> = tx
                .query_row(
                    "SELECT id FROM warps WHERE name_lower = ?1 LIMIT 1",
                    params![name_lower],
                    |r| r.get(0),
                )
                .optional()?;

            let final_id = if let Some(eid) = existing_id {
                tx.execute(
                    "UPDATE warps SET
                         name = ?1, name_lower = ?2, owner_uuid = ?3, owner_name = ?4,
                         world = ?5, x = ?6, y = ?7, z = ?8, yaw = ?9, pitch = ?10,
                         description = ?11, category = ?12, icon = ?13, access_mode = ?14,
                         teleport_price = ?15, currency = ?16, visits = ?17,
                         created_at = ?18, updated_at = ?19, earned = ?20,
                         is_server_warp = ?21
                     WHERE id = ?22",
                    params![
                        w.name,
                        name_lower,
                        w.owner_uuid,
                        w.owner_name,
                        w.world,
                        w.x,
                        w.y,
                        w.z,
                        f64::from(w.yaw),
                        f64::from(w.pitch),
                        w.description,
                        w.category,
                        w.icon,
                        w.access_mode.as_str(),
                        w.teleport_price,
                        w.currency,
                        w.visits,
                        w.created_at,
                        w.updated_at,
                        w.earned,
                        i32::from(w.is_server_warp),
                        eid,
                    ],
                )?;
                eid
            } else {
                tx.execute(
                    "INSERT INTO warps (
                         name, name_lower, owner_uuid, owner_name,
                         world, x, y, z, yaw, pitch,
                         description, category, icon, access_mode,
                         teleport_price, currency, visits, created_at, updated_at, earned,
                         is_server_warp
                     ) VALUES (
                         ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10,
                         ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21
                     )",
                    params![
                        w.name,
                        name_lower,
                        w.owner_uuid,
                        w.owner_name,
                        w.world,
                        w.x,
                        w.y,
                        w.z,
                        f64::from(w.yaw),
                        f64::from(w.pitch),
                        w.description,
                        w.category,
                        w.icon,
                        w.access_mode.as_str(),
                        w.teleport_price,
                        w.currency,
                        w.visits,
                        w.created_at,
                        w.updated_at,
                        w.earned,
                        i32::from(w.is_server_warp),
                    ],
                )?;
                tx.last_insert_rowid()
            };
            id_map.insert(w.id, final_id);
            report.warps += 1;
        }

        for r in &bundle.ratings {
            let Some(&mapped_id) = id_map.get(&r.warp_id) else {
                continue;
            };
            let stars = r.stars.clamp(1, 5);
            tx.execute(
                "INSERT INTO warp_ratings (warp_id, rater_uuid, stars)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(warp_id, rater_uuid) DO UPDATE SET stars = excluded.stars",
                params![mapped_id, r.rater_uuid, i64::from(stars)],
            )?;
            report.ratings += 1;
        }

        for f in &bundle.favorites {
            let Some(&mapped_id) = id_map.get(&f.warp_id) else {
                continue;
            };
            tx.execute(
                "INSERT OR IGNORE INTO warp_favorites (player_uuid, warp_id) VALUES (?1, ?2)",
                params![f.player_uuid, mapped_id],
            )?;
            report.favorites += 1;
        }

        for rc in &bundle.recents {
            let Some(&mapped_id) = id_map.get(&rc.warp_id) else {
                continue;
            };
            tx.execute(
                "INSERT INTO warp_recents (player_uuid, warp_id, visited_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(player_uuid, warp_id) DO UPDATE SET visited_at = MAX(warp_recents.visited_at, excluded.visited_at)",
                params![rc.player_uuid, mapped_id, rc.visited_at],
            )?;
            report.recents += 1;
        }

        for acc in &bundle.access {
            let Some(&mapped_id) = id_map.get(&acc.warp_id) else {
                continue;
            };
            tx.execute(
                "INSERT INTO warp_access (warp_id, target_uuid, target_name, kind, added_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(warp_id, target_uuid, kind) DO UPDATE SET
                     target_name = excluded.target_name,
                     added_at = excluded.added_at",
                params![
                    mapped_id,
                    acc.target_uuid,
                    acc.target_name,
                    acc.kind.as_str(),
                    acc.added_at
                ],
            )?;
            report.access += 1;
        }

        tx.commit()?;
        Ok(report)
    }

    /// Loads a `.json` or `.yml`/`.yaml` export bundle from `path` and imports it.
    pub fn import_from_file(&self, path: &Path) -> PwResult<ImportReport> {
        let raw = std::fs::read_to_string(path)?;
        let is_yaml = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("yml") || e.eq_ignore_ascii_case("yaml"));
        let bundle: ExportBundle = if is_yaml {
            serde_yaml::from_str(&raw)?
        } else {
            serde_json::from_str(&raw)?
        };
        self.import_bundle(&bundle)
    }

    // ------------------------------------------------------------------------
    // Internal helpers
    // ------------------------------------------------------------------------

    fn name_exists_locked(
        conn: &Connection,
        name: &str,
        case_sensitive: bool,
        exclude_id: Option<i64>,
    ) -> PwResult<bool> {
        let found: Option<i64> = match (case_sensitive, exclude_id) {
            (true, None) => conn
                .query_row(
                    "SELECT id FROM warps WHERE name = ?1 LIMIT 1",
                    params![name],
                    |r| r.get(0),
                )
                .optional()?,
            (true, Some(ex)) => conn
                .query_row(
                    "SELECT id FROM warps WHERE name = ?1 AND id != ?2 LIMIT 1",
                    params![name, ex],
                    |r| r.get(0),
                )
                .optional()?,
            (false, None) => conn
                .query_row(
                    "SELECT id FROM warps WHERE name_lower = ?1 LIMIT 1",
                    params![name.to_ascii_lowercase()],
                    |r| r.get(0),
                )
                .optional()?,
            (false, Some(ex)) => conn
                .query_row(
                    "SELECT id FROM warps WHERE name_lower = ?1 AND id != ?2 LIMIT 1",
                    params![name.to_ascii_lowercase(), ex],
                    |r| r.get(0),
                )
                .optional()?,
        };
        Ok(found.is_some())
    }

    fn get_warp_by_name_locked(
        conn: &Connection,
        name: &str,
        case_sensitive: bool,
    ) -> PwResult<Option<Warp>> {
        if case_sensitive {
            let sql = format!("{WARP_SELECT_SQL} WHERE name = ?1 LIMIT 1");
            Ok(conn.query_row(&sql, params![name], map_warp_row).optional()?)
        } else {
            let sql = format!("{WARP_SELECT_SQL} WHERE name_lower = ?1 LIMIT 1");
            Ok(conn
                .query_row(&sql, params![name.to_ascii_lowercase()], map_warp_row)
                .optional()?)
        }
    }

    fn get_warp_by_id_locked(conn: &Connection, id: i64) -> PwResult<Option<Warp>> {
        let sql = format!("{WARP_SELECT_SQL} WHERE id = ?1 LIMIT 1");
        Ok(conn.query_row(&sql, params![id], map_warp_row).optional()?)
    }

    fn stats_for_warp_locked(conn: &Connection, warp_id: i64) -> PwResult<WarpStats> {
        let (avg, rcount): (f64, i64) = conn.query_row(
            "SELECT COALESCE(AVG(CAST(stars AS REAL)), 0.0), COUNT(*) FROM warp_ratings WHERE warp_id = ?1",
            params![warp_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let favs: i64 = conn.query_row(
            "SELECT COUNT(*) FROM warp_favorites WHERE warp_id = ?1",
            params![warp_id],
            |r| r.get(0),
        )?;
        let wl: i64 = conn.query_row(
            "SELECT COUNT(*) FROM warp_access WHERE warp_id = ?1 AND kind = 'whitelist'",
            params![warp_id],
            |r| r.get(0),
        )?;
        let bl: i64 = conn.query_row(
            "SELECT COUNT(*) FROM warp_access WHERE warp_id = ?1 AND kind = 'blacklist'",
            params![warp_id],
            |r| r.get(0),
        )?;
        Ok(WarpStats {
            rating_avg: avg,
            rating_count: u32::try_from(rcount.max(0)).unwrap_or(u32::MAX),
            favorite_count: u32::try_from(favs.max(0)).unwrap_or(u32::MAX),
            whitelist_count: u32::try_from(wl.max(0)).unwrap_or(u32::MAX),
            blacklist_count: u32::try_from(bl.max(0)).unwrap_or(u32::MAX),
        })
    }
}

const WARP_SELECT_SQL: &str = "SELECT
    id, name, owner_uuid, owner_name,
    world, x, y, z, yaw, pitch,
    description, category, icon, access_mode,
    teleport_price, currency, visits, created_at, updated_at, earned,
    is_server_warp
 FROM warps";

const WARP_VIEW_SELECT_SQL: &str = "SELECT
    w.id, w.name, w.owner_uuid, w.owner_name,
    w.world, w.x, w.y, w.z, w.yaw, w.pitch,
    w.description, w.category, w.icon, w.access_mode,
    w.teleport_price, w.currency, w.visits, w.created_at, w.updated_at, w.earned,
    w.is_server_warp,
    COALESCE((SELECT AVG(CAST(r.stars AS REAL)) FROM warp_ratings r WHERE r.warp_id = w.id), 0.0),
    (SELECT COUNT(*) FROM warp_ratings r WHERE r.warp_id = w.id),
    (SELECT COUNT(*) FROM warp_favorites f WHERE f.warp_id = w.id),
    (SELECT COUNT(*) FROM warp_access a WHERE a.warp_id = w.id AND a.kind = 'whitelist'),
    (SELECT COUNT(*) FROM warp_access a WHERE a.warp_id = w.id AND a.kind = 'blacklist')
 FROM warps w";

fn map_warp_row(row: &Row<'_>) -> rusqlite::Result<Warp> {
    let yaw: f64 = row.get(8)?;
    let pitch: f64 = row.get(9)?;
    let access_str: String = row.get(13)?;
    Ok(Warp {
        id: row.get(0)?,
        name: row.get(1)?,
        owner_uuid: row.get(2)?,
        owner_name: row.get(3)?,
        world: row.get(4)?,
        x: row.get(5)?,
        y: row.get(6)?,
        z: row.get(7)?,
        yaw: yaw as f32,
        pitch: pitch as f32,
        description: row.get(10)?,
        category: row.get(11)?,
        icon: row.get(12)?,
        access_mode: AccessMode::parse(&access_str).unwrap_or(AccessMode::Public),
        teleport_price: row.get(14)?,
        currency: row.get(15)?,
        visits: row.get(16)?,
        created_at: row.get(17)?,
        updated_at: row.get(18)?,
        earned: row.get(19)?,
        is_server_warp: row.get::<_, i64>(20).unwrap_or(0) != 0,
    })
}

fn map_warp_view_row(row: &Row<'_>) -> rusqlite::Result<WarpView> {
    let warp = map_warp_row(row)?;
    let rating_avg: f64 = row.get(21)?;
    let rating_count: i64 = row.get(22)?;
    let favorite_count: i64 = row.get(23)?;
    let whitelist_count: i64 = row.get(24)?;
    let blacklist_count: i64 = row.get(25)?;
    Ok(WarpView {
        warp,
        stats: WarpStats {
            rating_avg,
            rating_count: u32::try_from(rating_count.max(0)).unwrap_or(u32::MAX),
            favorite_count: u32::try_from(favorite_count.max(0)).unwrap_or(u32::MAX),
            whitelist_count: u32::try_from(whitelist_count.max(0)).unwrap_or(u32::MAX),
            blacklist_count: u32::try_from(blacklist_count.max(0)).unwrap_or(u32::MAX),
        },
    })
}
