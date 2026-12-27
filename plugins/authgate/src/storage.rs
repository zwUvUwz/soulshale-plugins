//! 1:1 SQLite WAL storage matching `SparkLogin` (`spark_accounts` + `spark_ip_index`).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use dashmap::DashMap;
use parking_lot::{Mutex, RwLock};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use uuid::Uuid as StdUuid;

use crate::config::CacheConfig;
use crate::error::AuthGateError;

/// Exact DDL matching `SparkLogin 2.0.0` (`database.db`).
pub const SCHEMA_SQL: &str = r"
CREATE TABLE IF NOT EXISTS spark_accounts (
    uuid TEXT PRIMARY KEY,
    username TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    registered_at INTEGER NOT NULL,
    last_login INTEGER NOT NULL,
    session_token TEXT,
    session_last INTEGER,
    requires_registration INTEGER DEFAULT 0,
    last_login_ip TEXT,
    registration_ip TEXT,
    hash_type TEXT DEFAULT 'BCRYPT'
);

CREATE TABLE IF NOT EXISTS spark_ip_index (
    ip TEXT NOT NULL,
    username TEXT NOT NULL,
    registered_at INTEGER NOT NULL,
    PRIMARY KEY (ip, username)
);

CREATE INDEX IF NOT EXISTS idx_spark_ip ON spark_ip_index(ip);
";

/// Row from `spark_accounts`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountRecord {
    /// Hyphenated player UUID string.
    pub uuid: String,
    /// Player username.
    pub username: String,
    /// Stored password hash (`$2a$/$2b$/$2y$` or `$argon2id$`).
    pub password_hash: String,
    /// Registration timestamp in epoch milliseconds.
    pub registered_at: i64,
    /// Last login timestamp in epoch milliseconds.
    pub last_login: i64,
    /// Active session token UUID string, if any.
    pub session_token: Option<String>,
    /// Last session activity timestamp in epoch milliseconds, if any.
    pub session_last: Option<i64>,
    /// Whether an administrator flagged this account as needing re-registration.
    pub requires_registration: bool,
    /// IP address of the most recent successful login.
    pub last_login_ip: Option<String>,
    /// IP address used during initial registration.
    pub registration_ip: Option<String>,
    /// Hash algorithm label (`BCRYPT` or `ARGON2ID`).
    pub hash_type: String,
}

/// Row from `spark_ip_index`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IpAccountEntry {
    /// Client IP address.
    pub ip: String,
    /// Registered username.
    pub username: String,
    /// Registration timestamp in epoch milliseconds.
    pub registered_at: i64,
}

/// Summary produced by `/sparklogin migrate`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MigrationReport {
    /// Source database path inspected.
    pub source_path: PathBuf,
    /// Whether source and active database are already the same file.
    pub already_same_db: bool,
    /// Number of accounts inserted or updated from source.
    pub accounts_imported: usize,
    /// Number of IP index rows imported from source.
    pub ip_entries_imported: usize,
    /// Total accounts currently in active DB.
    pub total_accounts: usize,
    /// Total legacy BCrypt accounts in active DB.
    pub bcrypt_accounts: usize,
    /// Total Argon2id accounts in active DB.
    pub argon2_accounts: usize,
}

#[derive(Clone, Debug)]
struct CachedAccount {
    record: AccountRecord,
    cached_at: Instant,
}

/// Thread-safe SQLite WAL repository with optional TTL account cache.
#[derive(Debug)]
pub struct AuthStorage {
    path: PathBuf,
    conn: Mutex<Connection>,
    cache_cfg: RwLock<CacheConfig>,
    cache_by_uuid: DashMap<String, CachedAccount>,
}

impl AuthStorage {
    /// Opens or creates the SQLite WAL database at `path` with full `SparkLogin` schema parity.
    pub fn open(path: &Path, cache_cfg: CacheConfig) -> Result<Self, AuthGateError> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "busy_timeout", 5000i64)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(SCHEMA_SQL)?;

        Ok(Self {
            path: path.to_path_buf(),
            conn: Mutex::new(conn),
            cache_cfg: RwLock::new(cache_cfg),
            cache_by_uuid: DashMap::new(),
        })
    }

    /// Opens an existing SQLite database strictly read-only without modifying WAL/schema.
    pub fn open_read_only(path: &Path) -> Result<Self, AuthGateError> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        Ok(Self {
            path: path.to_path_buf(),
            conn: Mutex::new(conn),
            cache_cfg: RwLock::new(CacheConfig {
                account_ttl_minutes: 0,
                max_size: 0,
            }),
            cache_by_uuid: DashMap::new(),
        })
    }

    /// Active SQLite file path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Updates cache policy after hot-reload and clears stale entries.
    pub fn update_cache_config(&self, cfg: CacheConfig) {
        *self.cache_cfg.write() = cfg;
        self.cache_by_uuid.clear();
    }

    fn cache_get(&self, uuid_str: &str) -> Option<AccountRecord> {
        let ttl_mins = self.cache_cfg.read().account_ttl_minutes;
        if ttl_mins == 0 {
            return None;
        }
        let ttl = Duration::from_secs(ttl_mins.saturating_mul(60));
        if let Some(entry) = self.cache_by_uuid.get(uuid_str) {
            if entry.cached_at.elapsed() <= ttl {
                return Some(entry.record.clone());
            }
            drop(entry);
            self.cache_by_uuid.remove(uuid_str);
        }
        None
    }

    fn cache_put(&self, record: &AccountRecord) {
        let cfg = self.cache_cfg.read().clone();
        if cfg.account_ttl_minutes == 0 {
            return;
        }
        if cfg.max_size > 0 && self.cache_by_uuid.len() >= cfg.max_size {
            self.cache_by_uuid.clear();
        }
        self.cache_by_uuid.insert(
            record.uuid.clone(),
            CachedAccount {
                record: record.clone(),
                cached_at: Instant::now(),
            },
        );
    }

    fn cache_invalidate_uuid(&self, uuid_str: &str) {
        self.cache_by_uuid.remove(uuid_str);
    }

    /// Fetches an account by UUID.
    pub fn get_by_uuid(&self, uuid: StdUuid) -> Result<Option<AccountRecord>, AuthGateError> {
        let key = uuid.hyphenated().to_string();
        if let Some(hit) = self.cache_get(&key) {
            return Ok(Some(hit));
        }
        let conn = self.conn.lock();
        let rec = conn
            .query_row(
                "SELECT uuid, username, password_hash, registered_at, last_login,
                        session_token, session_last, requires_registration,
                        last_login_ip, registration_ip, hash_type
                 FROM spark_accounts
                 WHERE uuid = ?1",
                params![key],
                row_to_account,
            )
            .optional()?;
        drop(conn);
        if let Some(ref r) = rec {
            self.cache_put(r);
        }
        Ok(rec)
    }

    /// Fetches an account by username (case-insensitive).
    pub fn get_by_username(&self, username: &str) -> Result<Option<AccountRecord>, AuthGateError> {
        let conn = self.conn.lock();
        let rec = conn
            .query_row(
                "SELECT uuid, username, password_hash, registered_at, last_login,
                        session_token, session_last, requires_registration,
                        last_login_ip, registration_ip, hash_type
                 FROM spark_accounts
                 WHERE LOWER(username) = LOWER(?1)
                 LIMIT 1",
                params![username],
                row_to_account,
            )
            .optional()?;
        drop(conn);
        if let Some(ref r) = rec {
            self.cache_put(r);
        }
        Ok(rec)
    }

    /// Registers a new account (or completes registration for a reset account) and updates `spark_ip_index`.
    #[allow(clippy::too_many_arguments)]
    pub fn register_account(
        &self,
        uuid: StdUuid,
        username: &str,
        password_hash: &str,
        hash_type: &str,
        ip: &str,
        now_ms: i64,
        session_token: Option<&str>,
    ) -> Result<AccountRecord, AuthGateError> {
        let uuid_str = uuid.hyphenated().to_string();
        let session_last = session_token.map(|_| now_ms);
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;

        let existing_reset: Option<i64> = tx
            .query_row(
                "SELECT requires_registration FROM spark_accounts WHERE uuid = ?1",
                params![uuid_str],
                |r| r.get(0),
            )
            .optional()?;

        match existing_reset {
            Some(0) => {
                return Err(AuthGateError::AccountAlreadyExists(username.to_owned()));
            }
            Some(_) => {
                tx.execute(
                    "UPDATE spark_accounts
                     SET username = ?2,
                         password_hash = ?3,
                         last_login = ?4,
                         session_token = ?5,
                         session_last = ?6,
                         requires_registration = 0,
                         last_login_ip = ?7,
                         hash_type = ?8
                     WHERE uuid = ?1",
                    params![
                        uuid_str,
                        username,
                        password_hash,
                        now_ms,
                        session_token,
                        session_last,
                        ip,
                        hash_type,
                    ],
                )?;
            }
            None => {
                tx.execute(
                    "INSERT INTO spark_accounts (
                         uuid, username, password_hash, registered_at, last_login,
                         session_token, session_last, requires_registration,
                         last_login_ip, registration_ip, hash_type
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8, ?9, ?10)",
                    params![
                        uuid_str,
                        username,
                        password_hash,
                        now_ms,
                        now_ms,
                        session_token,
                        session_last,
                        ip,
                        ip,
                        hash_type,
                    ],
                )?;
            }
        }

        if !ip.is_empty() && ip != "unknown" {
            tx.execute(
                "INSERT OR IGNORE INTO spark_ip_index (ip, username, registered_at)
                 VALUES (?1, ?2, ?3)",
                params![ip, username, now_ms],
            )?;
        }

        let record = tx.query_row(
            "SELECT uuid, username, password_hash, registered_at, last_login,
                    session_token, session_last, requires_registration,
                    last_login_ip, registration_ip, hash_type
             FROM spark_accounts WHERE uuid = ?1",
            params![uuid_str],
            row_to_account,
        )?;
        tx.commit()?;
        drop(conn);

        self.cache_put(&record);
        Ok(record)
    }

    /// Updates login metadata and session token after successful authentication.
    pub fn record_login(
        &self,
        uuid: StdUuid,
        username: &str,
        ip: &str,
        now_ms: i64,
        session_token: Option<&str>,
    ) -> Result<(), AuthGateError> {
        let uuid_str = uuid.hyphenated().to_string();
        let session_last = session_token.map(|_| now_ms);
        let conn = self.conn.lock();
        let updated = conn.execute(
            "UPDATE spark_accounts
             SET username = ?2,
                 last_login = ?3,
                 session_token = ?4,
                 session_last = ?5,
                 requires_registration = 0,
                 last_login_ip = ?6
             WHERE uuid = ?1",
            params![uuid_str, username, now_ms, session_token, session_last, ip],
        )?;
        drop(conn);
        self.cache_invalidate_uuid(&uuid_str);
        if updated == 0 {
            return Err(AuthGateError::AccountNotFound(username.to_owned()));
        }
        Ok(())
    }

    /// Updates a player's password hash and `hash_type`; optionally invalidates active session.
    pub fn update_password(
        &self,
        uuid_str: &str,
        new_hash: &str,
        hash_type: &str,
        clear_session: bool,
    ) -> Result<(), AuthGateError> {
        let conn = self.conn.lock();
        let updated = if clear_session {
            conn.execute(
                "UPDATE spark_accounts
                 SET password_hash = ?2,
                     hash_type = ?3,
                     requires_registration = 0,
                     session_token = NULL,
                     session_last = NULL
                 WHERE uuid = ?1",
                params![uuid_str, new_hash, hash_type],
            )?
        } else {
            conn.execute(
                "UPDATE spark_accounts
                 SET password_hash = ?2,
                     hash_type = ?3,
                     requires_registration = 0
                 WHERE uuid = ?1",
                params![uuid_str, new_hash, hash_type],
            )?
        };
        drop(conn);
        self.cache_invalidate_uuid(uuid_str);
        if updated == 0 {
            return Err(AuthGateError::AccountNotFound(uuid_str.to_owned()));
        }
        Ok(())
    }

    /// Clears an account's password hash and session and sets `requires_registration = 1`
    /// (1:1 SparkLogin `/sparklogin resetpassword <name>` behavior).
    pub fn reset_account_for_reregistration(
        &self,
        username: &str,
    ) -> Result<Option<AccountRecord>, AuthGateError> {
        let found = self.get_by_username(username)?;
        let Some(record) = found else {
            return Ok(None);
        };
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE spark_accounts
             SET password_hash = '',
                 session_token = NULL,
                 session_last = 0,
                 requires_registration = 1
             WHERE uuid = ?1",
            params![record.uuid],
        )?;
        drop(conn);
        self.cache_invalidate_uuid(&record.uuid);
        Ok(Some(record))
    }

    /// Clears a player's stored session token.
    pub fn clear_session(&self, uuid: StdUuid) -> Result<(), AuthGateError> {
        let uuid_str = uuid.hyphenated().to_string();
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE spark_accounts SET session_token = NULL, session_last = NULL WHERE uuid = ?1",
            params![uuid_str],
        )?;
        drop(conn);
        self.cache_invalidate_uuid(&uuid_str);
        Ok(())
    }

    /// Deletes an account from `spark_accounts` and removes matching rows from `spark_ip_index`.
    pub fn unregister_by_username(
        &self,
        username: &str,
    ) -> Result<Option<AccountRecord>, AuthGateError> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let found = tx
            .query_row(
                "SELECT uuid, username, password_hash, registered_at, last_login,
                        session_token, session_last, requires_registration,
                        last_login_ip, registration_ip, hash_type
                 FROM spark_accounts
                 WHERE LOWER(username) = LOWER(?1)
                 LIMIT 1",
                params![username],
                row_to_account,
            )
            .optional()?;

        let Some(record) = found else {
            return Ok(None);
        };

        tx.execute(
            "DELETE FROM spark_accounts WHERE uuid = ?1",
            params![record.uuid],
        )?;
        tx.execute(
            "DELETE FROM spark_ip_index WHERE LOWER(username) = LOWER(?1)",
            params![record.username],
        )?;
        tx.commit()?;
        drop(conn);

        self.cache_invalidate_uuid(&record.uuid);
        Ok(Some(record))
    }

    /// Counts registered accounts associated with `ip` in `spark_ip_index`.
    pub fn count_accounts_for_ip(&self, ip: &str) -> Result<usize, AuthGateError> {
        if ip.is_empty() || ip == "unknown" {
            return Ok(0);
        }
        let conn = self.conn.lock();
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM spark_ip_index WHERE ip = ?1",
            params![ip],
            |r| r.get(0),
        )?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    /// Lists all accounts associated with `ip` in `spark_ip_index`.
    pub fn list_accounts_for_ip(&self, ip: &str) -> Result<Vec<IpAccountEntry>, AuthGateError> {
        if ip.is_empty() || ip == "unknown" {
            return Ok(Vec::new());
        }
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT ip, username, registered_at
             FROM spark_ip_index
             WHERE ip = ?1
             ORDER BY registered_at ASC",
        )?;
        let rows = stmt
            .query_map(params![ip], |r| {
                Ok(IpAccountEntry {
                    ip: r.get(0)?,
                    username: r.get(1)?,
                    registered_at: r.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Returns total number of rows in `spark_accounts`.
    pub fn account_count(&self) -> Result<usize, AuthGateError> {
        let conn = self.conn.lock();
        let count: i64 =
            conn.query_row("SELECT COUNT(*) FROM spark_accounts", [], |r| r.get(0))?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    /// Returns all accounts in `spark_accounts` (used for diagnostics and tests).
    pub fn list_all_accounts(&self) -> Result<Vec<AccountRecord>, AuthGateError> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT uuid, username, password_hash, registered_at, last_login,
                    session_token, session_last, requires_registration,
                    last_login_ip, registration_ip, hash_type
             FROM spark_accounts
             ORDER BY registered_at ASC",
        )?;
        let rows = stmt
            .query_map([], row_to_account)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Returns `(total, bcrypt_count, argon2_count)` hash breakdown across `spark_accounts`.
    pub fn hash_stats(&self) -> Result<(usize, usize, usize), AuthGateError> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare("SELECT password_hash, hash_type FROM spark_accounts")?;
        let mut total = 0usize;
        let mut bcrypt_n = 0usize;
        let mut argon2_n = 0usize;
        let rows = stmt.query_map([], |r| {
            let hash: String = r.get(0)?;
            let htype: Option<String> = r.get(1)?;
            Ok((hash, htype))
        })?;
        for row in rows {
            let (hash, htype) = row?;
            total += 1;
            if hash.starts_with("$argon2")
                || htype
                    .as_deref()
                    .is_some_and(|t| t.eq_ignore_ascii_case("ARGON2ID"))
            {
                argon2_n += 1;
            } else if hash.starts_with("$2a$")
                || hash.starts_with("$2b$")
                || hash.starts_with("$2y$")
                || htype
                    .as_deref()
                    .is_some_and(|t| t.eq_ignore_ascii_case("BCRYPT"))
            {
                bcrypt_n += 1;
            }
        }
        Ok((total, bcrypt_n, argon2_n))
    }

    /// Imports missing accounts and IP entries non-destructively from an external SparkLogin SQLite file.
    pub fn migrate_from_external(
        &self,
        source_db: &Path,
    ) -> Result<MigrationReport, AuthGateError> {
        let same = match (fs::canonicalize(&self.path), fs::canonicalize(source_db)) {
            (Ok(a), Ok(b)) => a == b,
            _ => self.path == source_db,
        };
        if same || !source_db.is_file() {
            let (total, bcrypt_n, argon2_n) = self.hash_stats()?;
            return Ok(MigrationReport {
                source_path: source_db.to_path_buf(),
                already_same_db: same,
                accounts_imported: 0,
                ip_entries_imported: 0,
                total_accounts: total,
                bcrypt_accounts: bcrypt_n,
                argon2_accounts: argon2_n,
            });
        }

        let src = Connection::open_with_flags(
            source_db,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let src_accounts: Vec<AccountRecord> = {
            let mut stmt = src.prepare(
                "SELECT uuid, username, password_hash, registered_at, last_login,
                        session_token, session_last, requires_registration,
                        last_login_ip, registration_ip, hash_type
                 FROM spark_accounts",
            )?;
            let mapped = stmt.query_map([], row_to_account)?;
            mapped.collect::<Result<Vec<_>, _>>()?
        };
        let src_ips: Vec<IpAccountEntry> = {
            let mut stmt =
                src.prepare("SELECT ip, username, registered_at FROM spark_ip_index")?;
            let mapped = stmt.query_map([], |r| {
                Ok(IpAccountEntry {
                    ip: r.get(0)?,
                    username: r.get(1)?,
                    registered_at: r.get(2)?,
                })
            })?;
            mapped.collect::<Result<Vec<_>, _>>()?
        };
        drop(src);

        let mut accounts_imported = 0usize;
        let mut ip_entries_imported = 0usize;
        {
            let mut dst = self.conn.lock();
            let tx = dst.transaction()?;
            for acc in &src_accounts {
                let changed = tx.execute(
                    "INSERT OR IGNORE INTO spark_accounts (
                         uuid, username, password_hash, registered_at, last_login,
                         session_token, session_last, requires_registration,
                         last_login_ip, registration_ip, hash_type
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                    params![
                        acc.uuid,
                        acc.username,
                        acc.password_hash,
                        acc.registered_at,
                        acc.last_login,
                        acc.session_token,
                        acc.session_last,
                        i64::from(acc.requires_registration),
                        acc.last_login_ip,
                        acc.registration_ip,
                        acc.hash_type,
                    ],
                )?;
                accounts_imported += changed;
            }
            for entry in &src_ips {
                let changed = tx.execute(
                    "INSERT OR IGNORE INTO spark_ip_index (ip, username, registered_at)
                     VALUES (?1, ?2, ?3)",
                    params![entry.ip, entry.username, entry.registered_at],
                )?;
                ip_entries_imported += changed;
            }
            tx.commit()?;
        }
        self.cache_by_uuid.clear();
        let (total, bcrypt_n, argon2_n) = self.hash_stats()?;
        Ok(MigrationReport {
            source_path: source_db.to_path_buf(),
            already_same_db: false,
            accounts_imported,
            ip_entries_imported,
            total_accounts: total,
            bcrypt_accounts: bcrypt_n,
            argon2_accounts: argon2_n,
        })
    }
}

fn row_to_account(row: &rusqlite::Row<'_>) -> rusqlite::Result<AccountRecord> {
    let req_reg: i64 = row.get::<_, Option<i64>>(7)?.unwrap_or(0);
    let hash_type: String = row
        .get::<_, Option<String>>(10)?
        .unwrap_or_else(|| "BCRYPT".to_owned());
    Ok(AccountRecord {
        uuid: row.get(0)?,
        username: row.get(1)?,
        password_hash: row.get(2)?,
        registered_at: row.get(3)?,
        last_login: row.get(4)?,
        session_token: row.get(5)?,
        session_last: row.get(6)?,
        requires_registration: req_reg != 0,
        last_login_ip: row.get(8)?,
        registration_ip: row.get(9)?,
        hash_type,
    })
}
