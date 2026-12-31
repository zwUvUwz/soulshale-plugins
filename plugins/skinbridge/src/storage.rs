//! SQLite WAL persistence for player skin assignments, cached Mojang/URL textures,
//! UUID lookup cache, command cooldowns, and `/skin undo` history.

use std::path::Path;

use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};

use crate::model::{
    HistoryEntry, PlayerSkinRecord, SkinData, SkinType, SkinVariant, UuidCacheEntry,
};

/// Aggregate storage counts for `/sr status`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StorageStats {
    /// Assigned player skin records.
    pub players: usize,
    /// Cached/custom/URL textures.
    pub skins: usize,
    /// Cached Mojang username->UUID entries.
    pub uuid_cache: usize,
    /// Active cooldown records.
    pub cooldowns: usize,
    /// Stored undo history records.
    pub history: usize,
}

/// Thread-safe SQLite WAL storage handle.
#[derive(Debug)]
pub struct SkinStorage {
    conn: Mutex<Connection>,
}

impl SkinStorage {
    /// Opens (or creates) the SQLite WAL database at `db_path`.
    pub fn open(db_path: &Path) -> Result<Self, String> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create db parent dir: {e}"))?;
        }
        let conn = Connection::open(db_path)
            .map_err(|e| format!("failed to open SQLite db {}: {e}", db_path.display()))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )
        .map_err(|e| format!("failed to configure SQLite PRAGMAs: {e}"))?;
        init_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Inserts or updates a player's skin assignment.
    pub fn set_player_skin(&self, rec: &PlayerSkinRecord) -> Result<(), String> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO players (uuid, last_known_name, skin_type, skin_identifier, skin_variant, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(uuid) DO UPDATE SET
                 last_known_name = CASE WHEN excluded.last_known_name != '' THEN excluded.last_known_name ELSE players.last_known_name END,
                 skin_type = excluded.skin_type,
                 skin_identifier = excluded.skin_identifier,
                 skin_variant = excluded.skin_variant,
                 updated_at = excluded.updated_at",
            params![
                rec.uuid.to_ascii_lowercase(),
                rec.last_known_name,
                rec.skin_type.as_str(),
                rec.skin_identifier,
                rec.skin_variant.map(SkinVariant::as_str),
                rec.updated_at,
            ],
        )
        .map_err(|e| format!("sqlite set_player_skin failed: {e}"))?;
        Ok(())
    }

    /// Updates a player's `last_known_name` if a record already exists.
    pub fn update_player_name(&self, uuid: &str, name: &str) -> Result<(), String> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE players SET last_known_name = ?2 WHERE uuid = ?1",
            params![uuid.to_ascii_lowercase(), name],
        )
        .map_err(|e| format!("sqlite update_player_name failed: {e}"))?;
        Ok(())
    }

    /// Gets a player's assigned skin record by UUID.
    pub fn get_player_skin(&self, uuid: &str) -> Result<Option<PlayerSkinRecord>, String> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT uuid, last_known_name, skin_type, skin_identifier, skin_variant, updated_at
             FROM players WHERE uuid = ?1",
            params![uuid.to_ascii_lowercase()],
            row_to_player_record,
        )
        .optional()
        .map_err(|e| format!("sqlite get_player_skin failed: {e}"))
    }

    /// Finds a player's assigned skin record by last known username (case-insensitive).
    pub fn find_player_by_name(&self, name: &str) -> Result<Option<PlayerSkinRecord>, String> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT uuid, last_known_name, skin_type, skin_identifier, skin_variant, updated_at
             FROM players WHERE lower(last_known_name) = lower(?1) LIMIT 1",
            params![name],
            row_to_player_record,
        )
        .optional()
        .map_err(|e| format!("sqlite find_player_by_name failed: {e}"))
    }

    /// Removes a player's skin assignment, returning true if a row existed.
    pub fn clear_player_skin(&self, uuid: &str) -> Result<bool, String> {
        let conn = self.conn.lock();
        let rows = conn
            .execute(
                "DELETE FROM players WHERE uuid = ?1",
                params![uuid.to_ascii_lowercase()],
            )
            .map_err(|e| format!("sqlite clear_player_skin failed: {e}"))?;
        Ok(rows > 0)
    }

    /// Inserts or updates a cached texture in `skins`.
    pub fn upsert_skin(&self, skin: &SkinData) -> Result<(), String> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO skins (skin_key, skin_type, display_name, variant, value, signature, fetched_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(skin_key) DO UPDATE SET
                 skin_type = excluded.skin_type,
                 display_name = excluded.display_name,
                 variant = excluded.variant,
                 value = excluded.value,
                 signature = excluded.signature,
                 fetched_at = excluded.fetched_at",
            params![
                skin.skin_key,
                skin.skin_type.as_str(),
                skin.display_name,
                skin.variant.map(SkinVariant::as_str),
                skin.value,
                skin.signature,
                skin.fetched_at,
            ],
        )
        .map_err(|e| format!("sqlite upsert_skin failed: {e}"))?;
        Ok(())
    }

    /// Fetches a skin by exact `skin_key`.
    pub fn get_skin_by_key(&self, skin_key: &str) -> Result<Option<SkinData>, String> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT skin_key, skin_type, display_name, variant, value, signature, fetched_at
             FROM skins WHERE skin_key = ?1",
            params![skin_key],
            row_to_skin_data,
        )
        .optional()
        .map_err(|e| format!("sqlite get_skin_by_key failed: {e}"))
    }

    /// Fetches a skin by exact key, returning `None` if it is a `Player` skin older than `ttl_secs`.
    ///
    /// Custom, URL, Legacy, and Recommended skins never auto-expire.
    /// If `ttl_secs <= 0`, `Player` skins are always considered expired when `allow_expired` is false.
    pub fn get_fresh_skin(
        &self,
        skin_key: &str,
        now_secs: i64,
        ttl_secs: i64,
        disallow_auto_update: bool,
    ) -> Result<Option<SkinData>, String> {
        let Some(skin) = self.get_skin_by_key(skin_key)? else {
            return Ok(None);
        };
        if skin.skin_type != SkinType::Player || disallow_auto_update {
            return Ok(Some(skin));
        }
        if ttl_secs <= 0 {
            return Ok(None);
        }
        if now_secs.saturating_sub(skin.fetched_at) < ttl_secs {
            Ok(Some(skin))
        } else {
            Ok(None)
        }
    }

    /// Finds any stored skin matching `display_name` (case-insensitive), preferring `custom` > `recommended` > `legacy` > `player`.
    pub fn find_skin_by_name(&self, name: &str) -> Result<Option<SkinData>, String> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT skin_key, skin_type, display_name, variant, value, signature, fetched_at
             FROM skins
             WHERE lower(display_name) = lower(?1)
             ORDER BY CASE skin_type
                 WHEN 'custom' THEN 0
                 WHEN 'recommended' THEN 1
                 WHEN 'legacy' THEN 2
                 WHEN 'player' THEN 3
                 ELSE 4
             END
             LIMIT 1",
            params![name],
            row_to_skin_data,
        )
        .optional()
        .map_err(|e| format!("sqlite find_skin_by_name failed: {e}"))
    }

    /// Searches stored skins whose `display_name` or `skin_key` contains `query` (case-insensitive).
    pub fn search_skins(&self, query: &str, limit: usize) -> Result<Vec<SkinData>, String> {
        let conn = self.conn.lock();
        let pattern = format!("%{}%", query.trim().to_ascii_lowercase());
        let mut stmt = conn
            .prepare(
                "SELECT skin_key, skin_type, display_name, variant, value, signature, fetched_at
                 FROM skins
                 WHERE lower(display_name) LIKE ?1 OR lower(skin_key) LIKE ?1
                 ORDER BY CASE skin_type
                     WHEN 'custom' THEN 0
                     WHEN 'recommended' THEN 1
                     WHEN 'legacy' THEN 2
                     WHEN 'player' THEN 3
                     WHEN 'url' THEN 4
                     ELSE 5
                 END, lower(display_name) ASC
                 LIMIT ?2",
            )
            .map_err(|e| format!("sqlite search_skins prepare failed: {e}"))?;
        let rows = stmt
            .query_map(params![pattern, limit as i64], row_to_skin_data)
            .map_err(|e| format!("sqlite search_skins query failed: {e}"))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| format!("sqlite search_skins row failed: {e}"))?);
        }
        Ok(out)
    }

    /// Lists all cached skin display names (for tab-completion).
    pub fn list_skin_names(&self, limit: usize) -> Result<Vec<String>, String> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare("SELECT DISTINCT display_name FROM skins ORDER BY display_name ASC LIMIT ?1")
            .map_err(|e| format!("sqlite list_skin_names prepare failed: {e}"))?;
        let rows = stmt
            .query_map(params![limit as i64], |r| r.get::<_, String>(0))
            .map_err(|e| format!("sqlite list_skin_names query failed: {e}"))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| format!("sqlite list_skin_names row failed: {e}"))?);
        }
        Ok(out)
    }

    /// Deletes a skin by `skin_type` and `name`, or all matching types when `skin_type` is `None`.
    pub fn drop_skin(&self, skin_type: Option<SkinType>, name: &str) -> Result<usize, String> {
        let conn = self.conn.lock();
        let rows = match skin_type {
            Some(t) => conn
                .execute(
                    "DELETE FROM skins WHERE skin_type = ?1 AND (lower(display_name) = lower(?2) OR lower(skin_key) = lower(?3))",
                    params![t.as_str(), name, format!("{}:{}", t.as_str(), name)],
                )
                .map_err(|e| format!("sqlite drop_skin failed: {e}"))?,
            None => conn
                .execute(
                    "DELETE FROM skins WHERE lower(display_name) = lower(?1) OR lower(skin_key) = lower(?1)",
                    params![name],
                )
                .map_err(|e| format!("sqlite drop_skin failed: {e}"))?,
        };
        Ok(rows)
    }

    /// Caches a Mojang username -> UUID resolution.
    pub fn upsert_uuid_cache(&self, entry: &UuidCacheEntry) -> Result<(), String> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO uuid_cache (name_lower, uuid, canonical_name, fetched_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(name_lower) DO UPDATE SET
                 uuid = excluded.uuid,
                 canonical_name = excluded.canonical_name,
                 fetched_at = excluded.fetched_at",
            params![
                entry.name_lower.to_ascii_lowercase(),
                entry.uuid.to_ascii_lowercase(),
                entry.canonical_name,
                entry.fetched_at,
            ],
        )
        .map_err(|e| format!("sqlite upsert_uuid_cache failed: {e}"))?;
        Ok(())
    }

    /// Reads a cached Mojang UUID entry if not expired relative to `ttl_secs`.
    pub fn get_fresh_uuid_cache(
        &self,
        username: &str,
        now_secs: i64,
        ttl_secs: i64,
    ) -> Result<Option<UuidCacheEntry>, String> {
        if ttl_secs <= 0 {
            return Ok(None);
        }
        let conn = self.conn.lock();
        let entry = conn
            .query_row(
                "SELECT name_lower, uuid, canonical_name, fetched_at
                 FROM uuid_cache WHERE name_lower = ?1",
                params![username.trim().to_ascii_lowercase()],
                |r| {
                    Ok(UuidCacheEntry {
                        name_lower: r.get(0)?,
                        uuid: r.get(1)?,
                        canonical_name: r.get(2)?,
                        fetched_at: r.get(3)?,
                    })
                },
            )
            .optional()
            .map_err(|e| format!("sqlite get_fresh_uuid_cache failed: {e}"))?;
        Ok(entry.filter(|e| now_secs.saturating_sub(e.fetched_at) < ttl_secs))
    }

    /// Looks up any cached UUID by username ignoring TTL (useful for offline `/sr set`).
    pub fn get_any_uuid_by_name(&self, username: &str) -> Result<Option<String>, String> {
        let conn = self.conn.lock();
        if let Some(u) = conn
            .query_row(
                "SELECT uuid FROM players WHERE lower(last_known_name) = lower(?1) LIMIT 1",
                params![username],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| format!("sqlite get_any_uuid_by_name players failed: {e}"))?
        {
            return Ok(Some(u));
        }
        conn.query_row(
            "SELECT uuid FROM uuid_cache WHERE name_lower = ?1 LIMIT 1",
            params![username.trim().to_ascii_lowercase()],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| format!("sqlite get_any_uuid_by_name cache failed: {e}"))
    }

    /// Sets a cooldown expiry timestamp (Unix seconds) for `(uuid, group_name)`.
    pub fn set_cooldown(&self, uuid: &str, group_name: &str, expires_at: i64) -> Result<(), String> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO cooldowns (uuid, group_name, expires_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(uuid, group_name) DO UPDATE SET expires_at = excluded.expires_at",
            params![uuid.to_ascii_lowercase(), group_name, expires_at],
        )
        .map_err(|e| format!("sqlite set_cooldown failed: {e}"))?;
        Ok(())
    }

    /// Returns remaining cooldown seconds (`> 0`) if active, or `0` if expired/absent.
    pub fn remaining_cooldown(
        &self,
        uuid: &str,
        group_name: &str,
        now_secs: i64,
    ) -> Result<u64, String> {
        let conn = self.conn.lock();
        let expires: Option<i64> = conn
            .query_row(
                "SELECT expires_at FROM cooldowns WHERE uuid = ?1 AND group_name = ?2",
                params![uuid.to_ascii_lowercase(), group_name],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("sqlite remaining_cooldown failed: {e}"))?;
        match expires {
            Some(exp) if exp > now_secs => Ok((exp - now_secs) as u64),
            _ => Ok(0),
        }
    }

    /// Pushes an entry onto a player's `/skin undo` history stack and trims to `max_len`.
    pub fn push_history(
        &self,
        uuid: &str,
        skin_type: SkinType,
        skin_identifier: &str,
        skin_variant: Option<SkinVariant>,
        timestamp: i64,
        max_len: usize,
    ) -> Result<(), String> {
        if max_len == 0 {
            return Ok(());
        }
        let u = uuid.to_ascii_lowercase();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO skin_history (uuid, skin_type, skin_identifier, skin_variant, timestamp)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                u,
                skin_type.as_str(),
                skin_identifier,
                skin_variant.map(SkinVariant::as_str),
                timestamp,
            ],
        )
        .map_err(|e| format!("sqlite push_history failed: {e}"))?;

        conn.execute(
            "DELETE FROM skin_history
             WHERE uuid = ?1 AND id NOT IN (
                 SELECT id FROM skin_history WHERE uuid = ?1 ORDER BY id DESC LIMIT ?2
             )",
            params![u, max_len as i64],
        )
        .map_err(|e| format!("sqlite trim_history failed: {e}"))?;
        Ok(())
    }

    /// Pops the most recent entry from a player's `/skin undo` history stack.
    pub fn pop_history(&self, uuid: &str) -> Result<Option<HistoryEntry>, String> {
        let u = uuid.to_ascii_lowercase();
        let conn = self.conn.lock();
        let entry = conn
            .query_row(
                "SELECT id, uuid, skin_type, skin_identifier, skin_variant, timestamp
                 FROM skin_history
                 WHERE uuid = ?1
                 ORDER BY id DESC
                 LIMIT 1",
                params![u],
                |r| {
                    let st_raw: String = r.get(2)?;
                    let sv_raw: Option<String> = r.get(4)?;
                    Ok(HistoryEntry {
                        id: r.get(0)?,
                        uuid: r.get(1)?,
                        skin_type: SkinType::parse(&st_raw).unwrap_or(SkinType::Player),
                        skin_identifier: r.get(3)?,
                        skin_variant: sv_raw.as_deref().and_then(SkinVariant::parse_opt),
                        timestamp: r.get(5)?,
                    })
                },
            )
            .optional()
            .map_err(|e| format!("sqlite pop_history query failed: {e}"))?;

        if let Some(ref e) = entry {
            conn.execute("DELETE FROM skin_history WHERE id = ?1", params![e.id])
                .map_err(|err| format!("sqlite pop_history delete failed: {err}"))?;
        }
        Ok(entry)
    }

    /// Purges cached `player` skins, `uuid_cache` entries, and expired cooldowns older than `cutoff_epoch`.
    ///
    /// Returns `(skins_purged, uuids_purged, cooldowns_purged)`.
    pub fn purge_old_data(&self, cutoff_epoch: i64, now_secs: i64) -> Result<(usize, usize, usize), String> {
        let conn = self.conn.lock();
        let skins = conn
            .execute(
                "DELETE FROM skins WHERE skin_type = 'player' AND fetched_at < ?1",
                params![cutoff_epoch],
            )
            .map_err(|e| format!("sqlite purge skins failed: {e}"))?;
        let uuids = conn
            .execute(
                "DELETE FROM uuid_cache WHERE fetched_at < ?1",
                params![cutoff_epoch],
            )
            .map_err(|e| format!("sqlite purge uuid_cache failed: {e}"))?;
        let cooldowns = conn
            .execute(
                "DELETE FROM cooldowns WHERE expires_at <= ?1",
                params![now_secs],
            )
            .map_err(|e| format!("sqlite purge cooldowns failed: {e}"))?;
        Ok((skins, uuids, cooldowns))
    }

    /// Returns aggregate row counts across all tables.
    pub fn stats(&self) -> Result<StorageStats, String> {
        let conn = self.conn.lock();
        let count = |table: &str| -> Result<usize, String> {
            let sql = format!("SELECT COUNT(*) FROM {table}");
            let n: i64 = conn
                .query_row(&sql, [], |r| r.get(0))
                .map_err(|e| format!("sqlite count {table} failed: {e}"))?;
            Ok(usize::try_from(n).unwrap_or(0))
        };
        Ok(StorageStats {
            players: count("players")?,
            skins: count("skins")?,
            uuid_cache: count("uuid_cache")?,
            cooldowns: count("cooldowns")?,
            history: count("skin_history")?,
        })
    }

    /// Reads a key-value metadata string (used for import fingerprinting).
    pub fn get_meta(&self, key: &str) -> Result<Option<String>, String> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT value FROM meta WHERE key = ?1",
            params![key],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| format!("sqlite get_meta failed: {e}"))
    }

    /// Stores a key-value metadata string.
    pub fn set_meta(&self, key: &str, value: &str) -> Result<(), String> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )
        .map_err(|e| format!("sqlite set_meta failed: {e}"))?;
        Ok(())
    }

    /// Opens a single SQLite write transaction for high-speed bulk imports (1 fsync instead of N).
    pub fn begin_batch(&self) -> Result<ImportBatch<'_>, String> {
        let guard = self.conn.lock();
        guard
            .execute_batch("BEGIN IMMEDIATE;")
            .map_err(|e| format!("sqlite begin batch failed: {e}"))?;
        Ok(ImportBatch {
            conn: guard,
            committed: false,
        })
    }
}

/// Active SQLite write transaction batching bulk import operations.
#[derive(Debug)]
pub struct ImportBatch<'a> {
    conn: parking_lot::MutexGuard<'a, Connection>,
    committed: bool,
}

impl ImportBatch<'_> {
    /// Inserts or updates a player skin assignment inside the batch transaction.
    pub fn set_player_skin(&self, rec: &PlayerSkinRecord) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO players (uuid, last_known_name, skin_type, skin_identifier, skin_variant, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(uuid) DO UPDATE SET
                     last_known_name = CASE WHEN excluded.last_known_name != '' THEN excluded.last_known_name ELSE players.last_known_name END,
                     skin_type = excluded.skin_type,
                     skin_identifier = excluded.skin_identifier,
                     skin_variant = excluded.skin_variant,
                     updated_at = excluded.updated_at",
                params![
                    rec.uuid.to_ascii_lowercase(),
                    rec.last_known_name,
                    rec.skin_type.as_str(),
                    rec.skin_identifier,
                    rec.skin_variant.map(SkinVariant::as_str),
                    rec.updated_at,
                ],
            )
            .map_err(|e| format!("sqlite batch set_player_skin failed: {e}"))?;
        Ok(())
    }

    /// Inserts or updates a cached texture inside the batch transaction.
    pub fn upsert_skin(&self, skin: &SkinData) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO skins (skin_key, skin_type, display_name, variant, value, signature, fetched_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(skin_key) DO UPDATE SET
                     skin_type = excluded.skin_type,
                     display_name = excluded.display_name,
                     variant = excluded.variant,
                     value = excluded.value,
                     signature = excluded.signature,
                     fetched_at = excluded.fetched_at",
                params![
                    skin.skin_key,
                    skin.skin_type.as_str(),
                    skin.display_name,
                    skin.variant.map(SkinVariant::as_str),
                    skin.value,
                    skin.signature,
                    skin.fetched_at,
                ],
            )
            .map_err(|e| format!("sqlite batch upsert_skin failed: {e}"))?;
        Ok(())
    }

    /// Upserts a UUID cache entry inside the batch transaction.
    pub fn upsert_uuid_cache(&self, entry: &UuidCacheEntry) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO uuid_cache (name_lower, uuid, canonical_name, fetched_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(name_lower) DO UPDATE SET
                     uuid = excluded.uuid,
                     canonical_name = excluded.canonical_name,
                     fetched_at = excluded.fetched_at",
                params![
                    entry.name_lower.to_ascii_lowercase(),
                    entry.uuid.to_ascii_lowercase(),
                    entry.canonical_name,
                    entry.fetched_at,
                ],
            )
            .map_err(|e| format!("sqlite batch upsert_uuid_cache failed: {e}"))?;
        Ok(())
    }

    /// Sets a cooldown expiry timestamp inside the batch transaction.
    pub fn set_cooldown(&self, uuid: &str, group_name: &str, expires_at: i64) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO cooldowns (uuid, group_name, expires_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(uuid, group_name) DO UPDATE SET expires_at = excluded.expires_at",
                params![uuid.to_ascii_lowercase(), group_name, expires_at],
            )
            .map_err(|e| format!("sqlite batch set_cooldown failed: {e}"))?;
        Ok(())
    }

    /// Pushes a history entry inside the batch transaction.
    pub fn push_history(
        &self,
        uuid: &str,
        skin_type: SkinType,
        skin_identifier: &str,
        skin_variant: Option<SkinVariant>,
        timestamp: i64,
        max_len: usize,
    ) -> Result<(), String> {
        if max_len == 0 {
            return Ok(());
        }
        let u = uuid.to_ascii_lowercase();
        self.conn
            .execute(
                "INSERT INTO skin_history (uuid, skin_type, skin_identifier, skin_variant, timestamp)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    u,
                    skin_type.as_str(),
                    skin_identifier,
                    skin_variant.map(SkinVariant::as_str),
                    timestamp,
                ],
            )
            .map_err(|e| format!("sqlite batch push_history failed: {e}"))?;
        self.conn
            .execute(
                "DELETE FROM skin_history
                 WHERE uuid = ?1 AND id NOT IN (
                     SELECT id FROM skin_history WHERE uuid = ?1 ORDER BY id DESC LIMIT ?2
                 )",
                params![u, max_len as i64],
            )
            .map_err(|e| format!("sqlite batch trim_history failed: {e}"))?;
        Ok(())
    }

    /// Commits all queued batch operations in a single SQLite fsync.
    pub fn commit(mut self) -> Result<(), String> {
        self.conn
            .execute_batch("COMMIT;")
            .map_err(|e| format!("sqlite commit batch failed: {e}"))?;
        self.committed = true;
        Ok(())
    }
}

impl Drop for ImportBatch<'_> {
    fn drop(&mut self) {
        if !self.committed {
            let _ = self.conn.execute_batch("ROLLBACK;");
        }
    }
}

fn init_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS players (
            uuid TEXT PRIMARY KEY,
            last_known_name TEXT NOT NULL DEFAULT '',
            skin_type TEXT NOT NULL,
            skin_identifier TEXT NOT NULL,
            skin_variant TEXT,
            updated_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_players_name ON players (lower(last_known_name));

        CREATE TABLE IF NOT EXISTS skins (
            skin_key TEXT PRIMARY KEY,
            skin_type TEXT NOT NULL,
            display_name TEXT NOT NULL,
            variant TEXT,
            value TEXT NOT NULL,
            signature TEXT NOT NULL,
            fetched_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_skins_name ON skins (lower(display_name));
        CREATE INDEX IF NOT EXISTS idx_skins_type_ts ON skins (skin_type, fetched_at);

        CREATE TABLE IF NOT EXISTS uuid_cache (
            name_lower TEXT PRIMARY KEY,
            uuid TEXT NOT NULL,
            canonical_name TEXT NOT NULL,
            fetched_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS cooldowns (
            uuid TEXT NOT NULL,
            group_name TEXT NOT NULL,
            expires_at INTEGER NOT NULL,
            PRIMARY KEY (uuid, group_name)
        );

        CREATE TABLE IF NOT EXISTS skin_history (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            uuid TEXT NOT NULL,
            skin_type TEXT NOT NULL,
            skin_identifier TEXT NOT NULL,
            skin_variant TEXT,
            timestamp INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_history_uuid_id ON skin_history (uuid, id DESC);

        CREATE TABLE IF NOT EXISTS meta (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );",
    )
    .map_err(|e| format!("failed to initialize skinbridge schema: {e}"))
}

fn row_to_player_record(r: &rusqlite::Row<'_>) -> rusqlite::Result<PlayerSkinRecord> {
    let st_raw: String = r.get(2)?;
    let sv_raw: Option<String> = r.get(4)?;
    Ok(PlayerSkinRecord {
        uuid: r.get(0)?,
        last_known_name: r.get(1)?,
        skin_type: SkinType::parse(&st_raw).unwrap_or(SkinType::Player),
        skin_identifier: r.get(3)?,
        skin_variant: sv_raw.as_deref().and_then(SkinVariant::parse_opt),
        updated_at: r.get(5)?,
    })
}

fn row_to_skin_data(r: &rusqlite::Row<'_>) -> rusqlite::Result<SkinData> {
    let st_raw: String = r.get(1)?;
    let sv_raw: Option<String> = r.get(3)?;
    Ok(SkinData {
        skin_key: r.get(0)?,
        skin_type: SkinType::parse(&st_raw).unwrap_or(SkinType::Player),
        display_name: r.get(2)?,
        variant: sv_raw.as_deref().and_then(SkinVariant::parse_opt),
        value: r.get(4)?,
        signature: r.get(5)?,
        fetched_at: r.get(6)?,
    })
}
