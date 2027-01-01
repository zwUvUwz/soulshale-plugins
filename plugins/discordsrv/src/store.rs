//! SQLite WAL account-linking store (`discordsrv_links.db`) with read-only
//! importer for legacy DiscordSRV `accounts.aof` (`<discord_id> <mc_uuid>` lines).

use std::fmt;
use std::fs;
use std::path::Path;

use chrono::Utc;
use parking_lot::Mutex;
use rand::Rng;
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid as StdUuid;

/// DDL for `discordsrv_links.db`.
pub const SCHEMA_SQL: &str = r"
CREATE TABLE IF NOT EXISTS discordsrv_links (
    mc_uuid TEXT PRIMARY KEY,
    discord_id TEXT NOT NULL UNIQUE,
    linked_at INTEGER NOT NULL,
    source TEXT NOT NULL DEFAULT 'link'
);

CREATE TABLE IF NOT EXISTS discordsrv_pending_codes (
    code TEXT PRIMARY KEY,
    mc_uuid TEXT NOT NULL UNIQUE,
    player_name TEXT NOT NULL,
    expires_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_discordsrv_discord_id ON discordsrv_links(discord_id);
";

/// Stored Minecraft <-> Discord account link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkRecord {
    /// Hyphenated Minecraft UUID.
    pub mc_uuid: String,
    /// Discord user snowflake ID.
    pub discord_id: String,
    /// Unix timestamp in seconds when linked.
    pub linked_at: i64,
    /// Origin (`"link"`, `"aof"`, `"admin"`).
    pub source: String,
}

/// Pending 4-digit linking code with expiry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingCode {
    /// 4-digit numeric code.
    pub code: String,
    /// Hyphenated Minecraft UUID.
    pub mc_uuid: String,
    /// Player username at code generation time.
    pub player_name: String,
    /// Unix expiry timestamp in seconds.
    pub expires_at: i64,
}

/// Result summary of importing legacy `accounts.aof`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AofImportStats {
    /// Valid entries newly inserted.
    pub imported: usize,
    /// Valid entries skipped because either MC UUID or Discord ID already existed.
    pub skipped_existing: usize,
    /// Malformed or blank lines ignored.
    pub ignored_lines: usize,
}

/// Thread-safe SQLite WAL repository for account links and pending codes.
pub struct LinkStore {
    conn: Mutex<Connection>,
}

impl fmt::Debug for LinkStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LinkStore").finish_non_exhaustive()
    }
}

impl LinkStore {
    /// Opens (or creates) the SQLite WAL database at `path`.
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;",
        )?;
        conn.execute_batch(SCHEMA_SQL)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Opens an in-memory SQLite database (useful for tests).
    pub fn open_in_memory() -> rusqlite::Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(SCHEMA_SQL)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Links a Minecraft UUID with a Discord snowflake ID (inspired by any prior link for either).
    pub fn link(&self, mc_uuid: &str, discord_id: &str, source: &str) -> rusqlite::Result<()> {
        let now = Utc::now().timestamp();
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM discordsrv_links WHERE mc_uuid = ?1 OR discord_id = ?2",
            params![mc_uuid, discord_id],
        )?;
        tx.execute(
            "INSERT INTO discordsrv_links (mc_uuid, discord_id, linked_at, source) VALUES (?1, ?2, ?3, ?4)",
            params![mc_uuid, discord_id, now, source],
        )?;
        tx.execute(
            "DELETE FROM discordsrv_pending_codes WHERE mc_uuid = ?1",
            params![mc_uuid],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Removes the link for a Minecraft UUID. Returns `true` if a row was deleted.
    pub fn unlink_by_mc(&self, mc_uuid: &str) -> rusqlite::Result<bool> {
        let deleted = self
            .conn
            .lock()
            .execute("DELETE FROM discordsrv_links WHERE mc_uuid = ?1", params![mc_uuid])?;
        Ok(deleted > 0)
    }

    /// Removes the link for a Discord user ID. Returns `true` if a row was deleted.
    pub fn unlink_by_discord(&self, discord_id: &str) -> rusqlite::Result<bool> {
        let deleted = self.conn.lock().execute(
            "DELETE FROM discordsrv_links WHERE discord_id = ?1",
            params![discord_id],
        )?;
        Ok(deleted > 0)
    }

    /// Looks up a link by Minecraft UUID.
    pub fn find_by_mc(&self, mc_uuid: &str) -> rusqlite::Result<Option<LinkRecord>> {
        self.conn
            .lock()
            .query_row(
                "SELECT mc_uuid, discord_id, linked_at, source FROM discordsrv_links WHERE mc_uuid = ?1",
                params![mc_uuid],
                |row| {
                    Ok(LinkRecord {
                        mc_uuid: row.get(0)?,
                        discord_id: row.get(1)?,
                        linked_at: row.get(2)?,
                        source: row.get(3)?,
                    })
                },
            )
            .optional()
    }

    /// Looks up a link by Discord snowflake ID.
    pub fn find_by_discord(&self, discord_id: &str) -> rusqlite::Result<Option<LinkRecord>> {
        self.conn
            .lock()
            .query_row(
                "SELECT mc_uuid, discord_id, linked_at, source FROM discordsrv_links WHERE discord_id = ?1",
                params![discord_id],
                |row| {
                    Ok(LinkRecord {
                        mc_uuid: row.get(0)?,
                        discord_id: row.get(1)?,
                        linked_at: row.get(2)?,
                        source: row.get(3)?,
                    })
                },
            )
            .optional()
    }

    /// Returns total count of linked accounts.
    pub fn link_count(&self) -> rusqlite::Result<usize> {
        let count: i64 =
            self.conn
                .lock()
                .query_row("SELECT COUNT(*) FROM discordsrv_links", [], |r| r.get(0))?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    /// Generates and persists a pending link code (default 4-digit numeric) with TTL (in seconds).
    pub fn create_pending_code(
        &self,
        mc_uuid: &str,
        player_name: &str,
        ttl_seconds: i64,
    ) -> rusqlite::Result<PendingCode> {
        self.create_pending_code_with_format(mc_uuid, player_name, ttl_seconds, 4, true)
    }

    /// Generates and persists a pending link code using explicit length and charset settings.
    pub fn create_pending_code_with_format(
        &self,
        mc_uuid: &str,
        player_name: &str,
        ttl_seconds: i64,
        code_length: usize,
        digits_only: bool,
    ) -> rusqlite::Result<PendingCode> {
        self.create_pending_code_at_with_format(
            mc_uuid,
            player_name,
            Utc::now().timestamp(),
            ttl_seconds,
            code_length,
            digits_only,
        )
    }

    /// Generates and persists a pending link code (default 4-digit numeric) relative to an explicit timestamp.
    pub fn create_pending_code_at(
        &self,
        mc_uuid: &str,
        player_name: &str,
        now_secs: i64,
        ttl_seconds: i64,
    ) -> rusqlite::Result<PendingCode> {
        self.create_pending_code_at_with_format(mc_uuid, player_name, now_secs, ttl_seconds, 4, true)
    }

    /// Generates and persists a pending link code relative to an explicit timestamp with custom format.
    pub fn create_pending_code_at_with_format(
        &self,
        mc_uuid: &str,
        player_name: &str,
        now_secs: i64,
        ttl_seconds: i64,
        code_length: usize,
        digits_only: bool,
    ) -> rusqlite::Result<PendingCode> {
        let conn = self.conn.lock();
        conn.execute(
            "DELETE FROM discordsrv_pending_codes WHERE expires_at <= ?1 OR mc_uuid = ?2",
            params![now_secs, mc_uuid],
        )?;

        let mut rng = rand::rng();
        const DIGIT_CHARS: &[u8] = b"0123456789";
        const ALNUM_CHARS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
        let charset = if digits_only { DIGIT_CHARS } else { ALNUM_CHARS };
        let len = code_length.clamp(4, 16);
        let gen_code = |rng: &mut rand::rngs::ThreadRng| -> String {
            (0..len)
                .map(|_| charset[rng.random_range(0..charset.len())] as char)
                .collect()
        };
        let mut chosen = String::new();
        for _ in 0..32 {
            let candidate = gen_code(&mut rng);
            let exists: Option<i64> = conn
                .query_row(
                    "SELECT 1 FROM discordsrv_pending_codes WHERE code = ?1",
                    params![candidate],
                    |r| r.get(0),
                )
                .optional()?;
            if exists.is_none() {
                chosen = candidate;
                break;
            }
        }
        if chosen.is_empty() {
            chosen = gen_code(&mut rng);
        }

        let expires_at = now_secs.saturating_add(ttl_seconds.max(1));
        conn.execute(
            "INSERT OR REPLACE INTO discordsrv_pending_codes (code, mc_uuid, player_name, expires_at) VALUES (?1, ?2, ?3, ?4)",
            params![chosen, mc_uuid, player_name, expires_at],
        )?;
        Ok(PendingCode {
            code: chosen,
            mc_uuid: mc_uuid.to_owned(),
            player_name: player_name.to_owned(),
            expires_at,
        })
    }

    /// Consumes a pending link code if valid and not expired, linking it to `discord_id`.
    pub fn redeem_pending_code(
        &self,
        code: &str,
        discord_id: &str,
    ) -> rusqlite::Result<Option<PendingCode>> {
        self.redeem_pending_code_at(code, discord_id, Utc::now().timestamp())
    }

    /// Consumes a pending link code at an explicit unix timestamp (in seconds).
    pub fn redeem_pending_code_at(
        &self,
        code: &str,
        discord_id: &str,
        now_secs: i64,
    ) -> rusqlite::Result<Option<PendingCode>> {
        let trimmed = code.trim();
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let entry: Option<PendingCode> = tx
            .query_row(
                "SELECT code, mc_uuid, player_name, expires_at FROM discordsrv_pending_codes WHERE code = ?1",
                params![trimmed],
                |row| {
                    Ok(PendingCode {
                        code: row.get(0)?,
                        mc_uuid: row.get(1)?,
                        player_name: row.get(2)?,
                        expires_at: row.get(3)?,
                    })
                },
            )
            .optional()?;

        let Some(pending) = entry else {
            return Ok(None);
        };
        tx.execute(
            "DELETE FROM discordsrv_pending_codes WHERE code = ?1",
            params![trimmed],
        )?;
        if pending.expires_at <= now_secs {
            tx.commit()?;
            return Ok(None);
        }

        tx.execute(
            "DELETE FROM discordsrv_links WHERE mc_uuid = ?1 OR discord_id = ?2",
            params![pending.mc_uuid, discord_id],
        )?;
        tx.execute(
            "INSERT INTO discordsrv_links (mc_uuid, discord_id, linked_at, source) VALUES (?1, ?2, ?3, 'link')",
            params![pending.mc_uuid, discord_id, now_secs],
        )?;
        tx.commit()?;
        Ok(Some(pending))
    }

    /// Imports legacy `accounts.aof` (`<discord_id> <mc_uuid>` lines) in read-only mode.
    pub fn import_aof_file(&self, path: &Path) -> std::io::Result<AofImportStats> {
        let content = fs::read_to_string(path)?;
        self.import_aof_str(&content)
            .map_err(std::io::Error::other)
    }

    /// Imports legacy `accounts.aof` content from a string.
    pub fn import_aof_str(&self, content: &str) -> rusqlite::Result<AofImportStats> {
        let mut stats = AofImportStats::default();
        let now = Utc::now().timestamp();
        let conn = self.conn.lock();

        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let mut parts = trimmed.split_whitespace();
            let (Some(discord_id), Some(raw_uuid)) = (parts.next(), parts.next()) else {
                stats.ignored_lines += 1;
                continue;
            };
            if !discord_id.chars().all(|c| c.is_ascii_digit()) {
                stats.ignored_lines += 1;
                continue;
            }
            let Ok(parsed_uuid) = StdUuid::parse_str(raw_uuid) else {
                stats.ignored_lines += 1;
                continue;
            };
            let canonical_uuid = parsed_uuid.hyphenated().to_string();

            let inserted = conn.execute(
                "INSERT OR IGNORE INTO discordsrv_links (mc_uuid, discord_id, linked_at, source) VALUES (?1, ?2, ?3, 'aof')",
                params![canonical_uuid, discord_id, now],
            )?;
            if inserted > 0 {
                stats.imported += 1;
            } else {
                stats.skipped_existing += 1;
            }
        }
        Ok(stats)
    }
}
