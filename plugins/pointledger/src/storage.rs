//! Exact 4-table SQLite WAL storage layer matching `PlayerPoints-3.3.5` (`playerpoints.db`).
//!
//! Verified schema (migration version 3):
//! - `playerpoints_migrations (migration_version INT NOT NULL)`
//! - `playerpoints_points (id INTEGER PRIMARY KEY, uuid VARCHAR(36) NOT NULL, points INTEGER NOT NULL, UNIQUE (uuid))`
//! - `playerpoints_username_cache (uuid VARCHAR(36) NOT NULL, username VARCHAR(30) NOT NULL, UNIQUE (uuid))`
//!   with `playerpoints_username_cache_username_index` and `playerpoints_username_cache_uuid_index`
//! - `playerpoints_transaction_log (transaction_type VARCHAR(20) NOT NULL, description VARCHAR(100) NOT NULL, source VARCHAR(36) NULL, receiver VARCHAR(36) NOT NULL, amount INT NOT NULL, timestamp TEXT DEFAULT CURRENT_TIMESTAMP)`

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use parking_lot::{Mutex, RwLock};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params};
use uuid::Uuid;

use crate::error::{LedgerResult, PointLedgerError};

/// Latest `PlayerPoints` SQLite schema migration version verified on `playerpoints.db`.
pub const MIGRATION_VERSION: i32 = 3;

/// Exact table names required for 1:1 `playerpoints.db` parity.
pub const REQUIRED_TABLES: [&str; 4] = [
    "playerpoints_migrations",
    "playerpoints_points",
    "playerpoints_username_cache",
    "playerpoints_transaction_log",
];

/// Exact index names required for 1:1 `playerpoints.db` parity.
pub const REQUIRED_INDEXES: [&str; 2] = [
    "playerpoints_username_cache_username_index",
    "playerpoints_username_cache_uuid_index",
];

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS playerpoints_migrations (
    migration_version INT NOT NULL
);
CREATE TABLE IF NOT EXISTS playerpoints_points (
    id INTEGER PRIMARY KEY,
    uuid VARCHAR(36) NOT NULL,
    points INTEGER NOT NULL,
    UNIQUE (uuid)
);
CREATE TABLE IF NOT EXISTS playerpoints_username_cache (
    uuid VARCHAR(36) NOT NULL,
    username VARCHAR(30) NOT NULL,
    UNIQUE (uuid)
);
CREATE INDEX IF NOT EXISTS playerpoints_username_cache_username_index
    ON playerpoints_username_cache (username);
CREATE INDEX IF NOT EXISTS playerpoints_username_cache_uuid_index
    ON playerpoints_username_cache (uuid);
CREATE TABLE IF NOT EXISTS playerpoints_transaction_log (
    transaction_type VARCHAR(20) NOT NULL,
    description VARCHAR(100) NOT NULL,
    source VARCHAR(36) NULL,
    receiver VARCHAR(36) NOT NULL,
    amount INT NOT NULL,
    timestamp TEXT DEFAULT CURRENT_TIMESTAMP
);
"#;

/// Transaction type constants recorded in `playerpoints_transaction_log`.
pub mod tx_type {
    pub const GIVE: &str = "GIVE";
    pub const GIVE_ALL: &str = "GIVEALL";
    pub const TAKE: &str = "TAKE";
    pub const SET: &str = "SET";
    pub const RESET: &str = "RESET";
    pub const PAY: &str = "PAY";
    pub const ACCOUNT_CREATE: &str = "ACCOUNT_CREATE";
    pub const ACCOUNT_DELETE: &str = "ACCOUNT_DELETE";
    pub const IMPORT: &str = "IMPORT";
}

/// A single leaderboard entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeaderboardEntry {
    pub uuid: Uuid,
    pub username: String,
    pub points: i64,
}

/// Recorded transaction row from `playerpoints_transaction_log`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransactionRecord {
    pub transaction_type: String,
    pub description: String,
    pub source: Option<String>,
    pub receiver: String,
    pub amount: i64,
    pub timestamp: String,
}

/// Immutable snapshot of the cached leaderboard.
#[derive(Clone, Debug)]
pub struct LeaderboardSnapshot {
    pub entries: Vec<LeaderboardEntry>,
    pub refreshed_at: Instant,
}

/// Schema verification summary returned by [`verify_schema`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchemaReport {
    pub tables: BTreeSet<String>,
    pub indexes: BTreeSet<String>,
    pub migration_version: Option<i32>,
}

/// Storage options controlling defaults, logging, and leaderboard caching.
#[derive(Clone, Debug)]
pub struct StorageOptions {
    pub starting_balance: i64,
    pub log_transactions: bool,
    pub show_non_player_accounts: bool,
    pub leaderboard_disabled: bool,
    pub leaderboard_refresh_interval: Duration,
    pub minimum_pay_amount: i64,
}

impl Default for StorageOptions {
    fn default() -> Self {
        Self {
            starting_balance: 0,
            log_transactions: true,
            show_non_player_accounts: false,
            leaderboard_disabled: false,
            leaderboard_refresh_interval: Duration::from_secs(15),
            minimum_pay_amount: -1,
        }
    }
}

/// Thread-safe SQLite WAL storage engine with a TTL-cached leaderboard.
#[derive(Debug)]
pub struct PointsStorage {
    conn: Mutex<Connection>,
    options: RwLock<StorageOptions>,
    leaderboard: RwLock<Option<LeaderboardSnapshot>>,
}

/// Validates a non-player account name (`3..=16` ASCII alphanumeric or `_`).
pub fn is_valid_account_name(name: &str) -> bool {
    let len = name.len();
    (3..=16).contains(&len) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Generates a deterministic RFC-9562 v8 UUID for a non-player account name without modifying
/// the 4-table `playerpoints.db` schema.
///
/// The first 8 bytes carry a fixed sentinel prefix (`0x5050_4E50_4143_4354`, ASCII `"PPNPACCT"`)
/// so non-player accounts can be identified reliably across restarts without colliding with
/// Mojang v4 UUIDs or OfflinePlayer v3 UUIDs.
pub fn non_player_account_uuid(name: &str) -> Uuid {
    const PREFIX: [u8; 6] = *b"PPNPAC";
    let lower = name.to_ascii_lowercase();
    let hash = fnv1a_64(lower.as_bytes());
    let mut b = [0u8; 16];
    b[0..6].copy_from_slice(&PREFIX);
    b[6] = (0x80 | ((hash >> 56) & 0x0f)) as u8; // UUID version 8
    b[7] = ((hash >> 48) & 0xff) as u8;
    b[8] = (0x80 | ((hash >> 40) & 0x3f)) as u8; // RFC 4122 variant
    b[9..16].copy_from_slice(&hash.to_le_bytes()[0..7]);
    Uuid::from_bytes(b)
}

/// Returns `true` when `uuid` was generated by [`non_player_account_uuid`].
pub fn is_non_player_account(uuid: Uuid) -> bool {
    let b = uuid.as_bytes();
    b[0..6] == *b"PPNPAC" && (b[6] & 0xf0) == 0x80 && (b[8] & 0xc0) == 0x80
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        s.chars().take(max_chars).collect()
    }
}

/// Opens a SQLite database file strictly read-only (never creates or alters the file).
pub fn open_read_only(path: &Path) -> LedgerResult<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_secs(5))?;
    Ok(conn)
}

/// Inspects `conn` and verifies that all 4 `PlayerPoints` tables and both cache indexes exist.
pub fn verify_schema(conn: &Connection) -> LedgerResult<SchemaReport> {
    let mut tables = BTreeSet::new();
    let mut stmt = conn.prepare("SELECT name FROM sqlite_master WHERE type = 'table'")?;
    let table_rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    for row in table_rows {
        tables.insert(row?);
    }

    let mut indexes = BTreeSet::new();
    let mut stmt = conn.prepare("SELECT name FROM sqlite_master WHERE type = 'index'")?;
    let idx_rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    for row in idx_rows {
        indexes.insert(row?);
    }

    for required in REQUIRED_TABLES {
        if !tables.contains(required) {
            return Err(PointLedgerError::SchemaMismatch(format!(
                "missing required table '{required}'"
            )));
        }
    }
    for required in REQUIRED_INDEXES {
        if !indexes.contains(required) {
            return Err(PointLedgerError::SchemaMismatch(format!(
                "missing required index '{required}'"
            )));
        }
    }

    let migration_version: Option<i32> = conn
        .query_row(
            "SELECT migration_version FROM playerpoints_migrations ORDER BY migration_version DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?;

    Ok(SchemaReport {
        tables,
        indexes,
        migration_version,
    })
}

impl PointsStorage {
    /// Opens (or creates) `path` with SQLite WAL mode and ensures the exact 4-table schema.
    pub fn open(path: &Path, options: StorageOptions) -> LedgerResult<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        Self::init_connection(conn, options)
    }

    /// Creates an in-memory SQLite database initialized with the exact 4-table schema.
    pub fn open_in_memory(options: StorageOptions) -> LedgerResult<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init_connection(conn, options)
    }

    fn init_connection(conn: Connection, options: StorageOptions) -> LedgerResult<Self> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.execute_batch(SCHEMA_SQL)?;

        let mig_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM playerpoints_migrations",
            [],
            |row| row.get(0),
        )?;
        if mig_count == 0 {
            conn.execute(
                "INSERT INTO playerpoints_migrations (migration_version) VALUES (?1)",
                params![MIGRATION_VERSION],
            )?;
        }

        let _ = verify_schema(&conn)?;

        Ok(Self {
            conn: Mutex::new(conn),
            options: RwLock::new(options),
            leaderboard: RwLock::new(None),
        })
    }

    /// Updates runtime options and invalidates the leaderboard cache if visibility changed.
    pub fn update_options(&self, new_opts: StorageOptions) {
        let invalidate = {
            let cur = self.options.read();
            cur.show_non_player_accounts != new_opts.show_non_player_accounts
                || cur.leaderboard_disabled != new_opts.leaderboard_disabled
        };
        *self.options.write() = new_opts;
        if invalidate {
            self.invalidate_leaderboard();
        }
    }

    /// Returns a snapshot of current storage options.
    pub fn options(&self) -> StorageOptions {
        self.options.read().clone()
    }

    /// Verifies the active database schema.
    pub fn verify_schema(&self) -> LedgerResult<SchemaReport> {
        let conn = self.conn.lock();
        verify_schema(&conn)
    }

    /// Invalidates the cached leaderboard so the next read refreshes from SQLite.
    pub fn invalidate_leaderboard(&self) {
        *self.leaderboard.write() = None;
    }

    /// Returns the balance for `uuid` (`starting_balance` if no row exists yet).
    pub fn get_points(&self, uuid: Uuid) -> LedgerResult<i64> {
        let starting = self.options.read().starting_balance;
        let conn = self.conn.lock();
        let row = get_points_conn(&conn, uuid)?;
        Ok(row.unwrap_or(starting))
    }

    /// Returns `true` if `uuid` has an explicit row in `playerpoints_points`.
    pub fn has_account(&self, uuid: Uuid) -> LedgerResult<bool> {
        let conn = self.conn.lock();
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM playerpoints_points WHERE uuid = ?1 LIMIT 1",
                params![uuid.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        Ok(exists.is_some())
    }

    /// Creates a new non-player account (validated name `3..=16`, `[A-Za-z0-9_]`).
    /// Returns the deterministic UUID on success, or [`PointLedgerError::AccountExists`] if taken.
    pub fn create_account(&self, name: &str) -> LedgerResult<Uuid> {
        if !is_valid_account_name(name) {
            return Err(PointLedgerError::InvalidAccountName(name.to_owned()));
        }
        let opts = self.options.read().clone();
        let uuid = non_player_account_uuid(name);
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let uuid_str = uuid.to_string();
        let exists: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM playerpoints_points WHERE uuid = ?1 LIMIT 1",
                params![&uuid_str],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_some() {
            return Err(PointLedgerError::AccountExists(name.to_owned()));
        }
        tx.execute(
            "INSERT INTO playerpoints_points (uuid, points) VALUES (?1, ?2)",
            params![&uuid_str, opts.starting_balance],
        )?;
        upsert_username_tx(&tx, uuid, name)?;
        if opts.log_transactions {
            log_tx(
                &tx,
                tx_type::ACCOUNT_CREATE,
                &format!("Created account {name}"),
                None,
                &uuid_str,
                opts.starting_balance,
            )?;
        }
        tx.commit()?;
        self.invalidate_leaderboard();
        Ok(uuid)
    }

    /// Deletes an account by UUID or cached name from both points and username cache tables.
    pub fn delete_account(&self, target: &str) -> LedgerResult<String> {
        let opts = self.options.read().clone();
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let resolved = if let Ok(uuid) = Uuid::parse_str(target) {
            let name = lookup_name_conn(&tx, uuid)?.unwrap_or_else(|| target.to_owned());
            let exists: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM playerpoints_points WHERE uuid = ?1 LIMIT 1",
                    params![uuid.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            exists.map(|_| (uuid, name))
        } else {
            lookup_uuid_by_name_conn(&tx, target)?
        };

        let Some((uuid, name)) = resolved else {
            return Err(PointLedgerError::AccountNotFound(target.to_owned()));
        };
        let uuid_str = uuid.to_string();
        let removed_points = tx.execute(
            "DELETE FROM playerpoints_points WHERE uuid = ?1",
            params![&uuid_str],
        )?;
        let removed_cache = tx.execute(
            "DELETE FROM playerpoints_username_cache WHERE uuid = ?1",
            params![&uuid_str],
        )?;
        if removed_points == 0 && removed_cache == 0 {
            return Err(PointLedgerError::AccountNotFound(target.to_owned()));
        }
        if opts.log_transactions {
            log_tx(
                &tx,
                tx_type::ACCOUNT_DELETE,
                &format!("Deleted account {name}"),
                None,
                &uuid_str,
                0,
            )?;
        }
        tx.commit()?;
        self.invalidate_leaderboard();
        Ok(name)
    }

    /// Updates `playerpoints_username_cache` for a player UUID.
    pub fn update_username_cache(&self, uuid: Uuid, username: &str) -> LedgerResult<()> {
        if username.trim().is_empty() {
            return Ok(());
        }
        let conn = self.conn.lock();
        upsert_username_conn(&conn, uuid, username)
    }

    /// Looks up `(uuid, canonical_username)` case-insensitively in `playerpoints_username_cache`.
    pub fn lookup_uuid_by_name(&self, username: &str) -> LedgerResult<Option<(Uuid, String)>> {
        let conn = self.conn.lock();
        lookup_uuid_by_name_conn(&conn, username)
    }

    /// Looks up the cached username for `uuid`.
    pub fn lookup_name_by_uuid(&self, uuid: Uuid) -> LedgerResult<Option<String>> {
        let conn = self.conn.lock();
        lookup_name_conn(&conn, uuid)
    }

    /// Lists all cached usernames for tab completion.
    pub fn cached_usernames(&self) -> LedgerResult<Vec<String>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT username FROM playerpoints_username_cache ORDER BY LOWER(username) ASC",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Ensures a player has a row in `playerpoints_points` and updates their cached username.
    pub fn record_player_join(&self, uuid: Uuid, username: &str) -> LedgerResult<()> {
        let starting = self.options.read().starting_balance;
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        upsert_username_tx(&tx, uuid, username)?;
        tx.execute(
            "INSERT OR IGNORE INTO playerpoints_points (uuid, points) VALUES (?1, ?2)",
            params![uuid.to_string(), starting],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Atomically adds `amount > 0` points to `uuid` with overflow protection and logging.
    pub fn give(
        &self,
        uuid: Uuid,
        username: Option<&str>,
        amount: i64,
        source: Option<Uuid>,
        description: &str,
    ) -> LedgerResult<i64> {
        if amount <= 0 {
            return Err(PointLedgerError::InvalidAmount);
        }
        let opts = self.options.read().clone();
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(name) = username {
            upsert_username_tx(&tx, uuid, name)?;
        }
        let current = get_points_conn(&tx, uuid)?.unwrap_or(opts.starting_balance);
        let next = current.checked_add(amount).ok_or(PointLedgerError::Overflow)?;
        set_points_tx(&tx, uuid, next)?;
        if opts.log_transactions {
            log_tx(
                &tx,
                tx_type::GIVE,
                description,
                source.map(|u| u.to_string()).as_deref(),
                &uuid.to_string(),
                amount,
            )?;
        }
        tx.commit()?;
        self.invalidate_leaderboard();
        Ok(next)
    }

    /// Atomically gives `amount > 0` points to every UUID in `targets` inside one transaction.
    pub fn give_all(
        &self,
        targets: &[(Uuid, Option<String>)],
        amount: i64,
        source: Option<Uuid>,
        description: &str,
    ) -> LedgerResult<Vec<(Uuid, i64)>> {
        if amount <= 0 {
            return Err(PointLedgerError::InvalidAmount);
        }
        if targets.is_empty() {
            return Ok(Vec::new());
        }
        let opts = self.options.read().clone();
        let src_str = source.map(|u| u.to_string());
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut results = Vec::with_capacity(targets.len());
        for (uuid, name_opt) in targets {
            if let Some(name) = name_opt.as_deref() {
                upsert_username_tx(&tx, *uuid, name)?;
            }
            let current = get_points_conn(&tx, *uuid)?.unwrap_or(opts.starting_balance);
            let next = current.checked_add(amount).ok_or(PointLedgerError::Overflow)?;
            set_points_tx(&tx, *uuid, next)?;
            if opts.log_transactions {
                log_tx(
                    &tx,
                    tx_type::GIVE_ALL,
                    description,
                    src_str.as_deref(),
                    &uuid.to_string(),
                    amount,
                )?;
            }
            results.push((*uuid, next));
        }
        tx.commit()?;
        self.invalidate_leaderboard();
        Ok(results)
    }

    /// Atomically subtracts `amount > 0` points from `uuid`, rejecting insufficient funds.
    pub fn take(
        &self,
        uuid: Uuid,
        username: Option<&str>,
        amount: i64,
        source: Option<Uuid>,
        description: &str,
    ) -> LedgerResult<i64> {
        if amount <= 0 {
            return Err(PointLedgerError::InvalidAmount);
        }
        let opts = self.options.read().clone();
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(name) = username {
            upsert_username_tx(&tx, uuid, name)?;
        }
        let current = get_points_conn(&tx, uuid)?.unwrap_or(opts.starting_balance);
        if current < amount {
            return Err(PointLedgerError::InsufficientFunds {
                balance: current,
                requested: amount,
            });
        }
        let next = current
            .checked_sub(amount)
            .ok_or(PointLedgerError::InsufficientFunds {
                balance: current,
                requested: amount,
            })?;
        set_points_tx(&tx, uuid, next)?;
        if opts.log_transactions {
            log_tx(
                &tx,
                tx_type::TAKE,
                description,
                source.map(|u| u.to_string()).as_deref(),
                &uuid.to_string(),
                amount,
            )?;
        }
        tx.commit()?;
        self.invalidate_leaderboard();
        Ok(next)
    }

    /// Atomically sets `uuid`'s points to `amount >= 0`.
    pub fn set(
        &self,
        uuid: Uuid,
        username: Option<&str>,
        amount: i64,
        source: Option<Uuid>,
        description: &str,
    ) -> LedgerResult<i64> {
        if amount < 0 {
            return Err(PointLedgerError::NegativeAmount);
        }
        let opts = self.options.read().clone();
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(name) = username {
            upsert_username_tx(&tx, uuid, name)?;
        }
        set_points_tx(&tx, uuid, amount)?;
        if opts.log_transactions {
            log_tx(
                &tx,
                tx_type::SET,
                description,
                source.map(|u| u.to_string()).as_deref(),
                &uuid.to_string(),
                amount,
            )?;
        }
        tx.commit()?;
        self.invalidate_leaderboard();
        Ok(amount)
    }

    /// Atomically resets `uuid`'s points to `0`.
    pub fn reset(
        &self,
        uuid: Uuid,
        username: Option<&str>,
        source: Option<Uuid>,
        description: &str,
    ) -> LedgerResult<i64> {
        let opts = self.options.read().clone();
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(name) = username {
            upsert_username_tx(&tx, uuid, name)?;
        }
        set_points_tx(&tx, uuid, 0)?;
        if opts.log_transactions {
            log_tx(
                &tx,
                tx_type::RESET,
                description,
                source.map(|u| u.to_string()).as_deref(),
                &uuid.to_string(),
                0,
            )?;
        }
        tx.commit()?;
        self.invalidate_leaderboard();
        Ok(0)
    }

    /// Atomically transfers `amount` points from `from` to `to` in a single `IMMEDIATE` transaction.
    /// Returns `(new_sender_balance, new_receiver_balance)`.
    pub fn pay(
        &self,
        from: Uuid,
        from_name: Option<&str>,
        to: Uuid,
        to_name: Option<&str>,
        amount: i64,
    ) -> LedgerResult<(i64, i64)> {
        if from == to {
            return Err(PointLedgerError::SelfPay);
        }
        if amount <= 0 {
            return Err(PointLedgerError::InvalidAmount);
        }
        let opts = self.options.read().clone();
        if opts.minimum_pay_amount > 0 && amount < opts.minimum_pay_amount {
            return Err(PointLedgerError::BelowMinimumPay {
                minimum: opts.minimum_pay_amount,
            });
        }
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(name) = from_name {
            upsert_username_tx(&tx, from, name)?;
        }
        if let Some(name) = to_name {
            upsert_username_tx(&tx, to, name)?;
        }
        let sender_bal = get_points_conn(&tx, from)?.unwrap_or(opts.starting_balance);
        if sender_bal < amount {
            return Err(PointLedgerError::InsufficientFunds {
                balance: sender_bal,
                requested: amount,
            });
        }
        let receiver_bal = get_points_conn(&tx, to)?.unwrap_or(opts.starting_balance);
        let new_receiver = receiver_bal
            .checked_add(amount)
            .ok_or(PointLedgerError::Overflow)?;
        let new_sender = sender_bal - amount;

        set_points_tx(&tx, from, new_sender)?;
        set_points_tx(&tx, to, new_receiver)?;
        if opts.log_transactions {
            let from_str = from.to_string();
            let to_str = to.to_string();
            let desc = format!(
                "{} paid {} {}",
                from_name.unwrap_or(&from_str),
                to_name.unwrap_or(&to_str),
                amount
            );
            log_tx(&tx, tx_type::PAY, &desc, Some(&from_str), &to_str, amount)?;
        }
        tx.commit()?;
        self.invalidate_leaderboard();
        Ok((new_sender, new_receiver))
    }

    /// Returns all accounts `(uuid, username_opt, points)` ordered by UUID.
    pub fn all_accounts(&self) -> LedgerResult<Vec<(Uuid, Option<String>, i64)>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT p.uuid, c.username, p.points
             FROM playerpoints_points p
             LEFT JOIN playerpoints_username_cache c ON c.uuid = p.uuid
             ORDER BY p.uuid ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            let uuid_s: String = row.get(0)?;
            let name: Option<String> = row.get(1)?;
            let points: i64 = row.get(2)?;
            Ok((uuid_s, name, points))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (uuid_s, name, points) = row?;
            if let Ok(uuid) = Uuid::parse_str(&uuid_s) {
                out.push((uuid, name, points));
            }
        }
        Ok(out)
    }

    /// Returns the exact sum of all stored points across `playerpoints_points` as `i128`.
    pub fn total_points(&self) -> LedgerResult<i128> {
        let conn = self.conn.lock();
        total_points_conn(&conn)
    }

    /// Returns the total row count in `playerpoints_points`.
    pub fn account_count(&self) -> LedgerResult<usize> {
        let conn = self.conn.lock();
        let count: i64 =
            conn.query_row("SELECT COUNT(*) FROM playerpoints_points", [], |row| {
                row.get(0)
            })?;
        Ok(count.max(0) as usize)
    }

    /// Returns recent rows from `playerpoints_transaction_log` (newest first).
    pub fn recent_transactions(&self, limit: usize) -> LedgerResult<Vec<TransactionRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT transaction_type, description, source, receiver, amount, COALESCE(timestamp, '')
             FROM playerpoints_transaction_log
             ORDER BY rowid DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |row| {
            Ok(TransactionRecord {
                transaction_type: row.get(0)?,
                description: row.get(1)?,
                source: row.get(2)?,
                receiver: row.get(3)?,
                amount: row.get(4)?,
                timestamp: row.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Replaces the entire points and username cache contents inside one atomic transaction and
    /// verifies the resulting `i128` total-points checksum.
    pub fn replace_all_atomic(
        &self,
        entries: &[(Uuid, Option<String>, i64)],
        expected_total: i128,
        log_description: &str,
    ) -> LedgerResult<i128> {
        let opts = self.options.read().clone();
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM playerpoints_points", [])?;
        tx.execute("DELETE FROM playerpoints_username_cache", [])?;

        for (uuid, name_opt, points) in entries {
            if *points < 0 {
                return Err(PointLedgerError::NegativeAmount);
            }
            tx.execute(
                "INSERT INTO playerpoints_points (uuid, points) VALUES (?1, ?2)",
                params![uuid.to_string(), *points],
            )?;
            if let Some(name) = name_opt.as_deref()
                && !name.trim().is_empty()
            {
                upsert_username_tx(&tx, *uuid, name)?;
            }
        }

        let actual_total = total_points_conn(&tx)?;
        if actual_total != expected_total {
            return Err(PointLedgerError::ChecksumMismatch {
                expected: expected_total,
                actual: actual_total,
            });
        }

        if opts.log_transactions {
            log_tx(
                &tx,
                tx_type::IMPORT,
                log_description,
                None,
                "00000000-0000-0000-0000-000000000000",
                entries.len().min(i64::MAX as usize) as i64,
            )?;
        }

        tx.commit()?;
        self.invalidate_leaderboard();
        Ok(actual_total)
    }

    /// Returns the cached leaderboard snapshot, refreshing if expired or absent.
    pub fn leaderboard(&self) -> LedgerResult<Vec<LeaderboardEntry>> {
        let opts = self.options.read().clone();
        if opts.leaderboard_disabled {
            return Ok(Vec::new());
        }
        {
            let guard = self.leaderboard.read();
            if let Some(snap) = guard.as_ref()
                && snap.refreshed_at.elapsed() < opts.leaderboard_refresh_interval
            {
                return Ok(snap.entries.clone());
            }
        }
        self.refresh_leaderboard_now()
    }

    /// Forces an immediate reload of the leaderboard cache from SQLite.
    pub fn refresh_leaderboard_now(&self) -> LedgerResult<Vec<LeaderboardEntry>> {
        let opts = self.options.read().clone();
        if opts.leaderboard_disabled {
            *self.leaderboard.write() = Some(LeaderboardSnapshot {
                entries: Vec::new(),
                refreshed_at: Instant::now(),
            });
            return Ok(Vec::new());
        }
        let entries = {
            let conn = self.conn.lock();
            load_leaderboard_conn(&conn, opts.show_non_player_accounts)?
        };
        *self.leaderboard.write() = Some(LeaderboardSnapshot {
            entries: entries.clone(),
            refreshed_at: Instant::now(),
        });
        Ok(entries)
    }

    /// Returns one 1-based page of leaderboard entries plus total page count.
    pub fn leaderboard_page(
        &self,
        page: usize,
        per_page: usize,
    ) -> LedgerResult<(Vec<(usize, LeaderboardEntry)>, usize)> {
        let all = self.leaderboard()?;
        let size = per_page.max(1);
        let total_pages = all.len().div_ceil(size).max(1);
        if page == 0 || page > total_pages {
            return Ok((Vec::new(), total_pages));
        }
        let start = (page - 1) * size;
        let slice = all
            .into_iter()
            .skip(start)
            .take(size)
            .enumerate()
            .map(|(offset, entry)| (start + offset + 1, entry))
            .collect();
        Ok((slice, total_pages))
    }

    /// Returns the 1-based rank of `uuid` on the cached leaderboard, or `None` if unranked.
    pub fn leaderboard_position(&self, uuid: Uuid) -> LedgerResult<Option<usize>> {
        let all = self.leaderboard()?;
        Ok(all
            .iter()
            .position(|entry| entry.uuid == uuid)
            .map(|idx| idx + 1))
    }

    /// Returns the 1-based leaderboard entry at `rank`, if present.
    pub fn leaderboard_rank(&self, rank: usize) -> LedgerResult<Option<LeaderboardEntry>> {
        if rank == 0 {
            return Ok(None);
        }
        let all = self.leaderboard()?;
        Ok(all.get(rank - 1).cloned())
    }

    /// Imports rows from a legacy single table `(playername/uuid, points)` inside the same SQLite DB.
    pub fn import_legacy_table(&self, table_name: &str, dry_run: bool) -> LedgerResult<(usize, i128)> {
        if table_name.is_empty()
            || !table_name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err(PointLedgerError::InvalidTableName(table_name.to_owned()));
        }

        let imported = {
            let conn = self.conn.lock();
            let exists: Option<String> = conn
                .query_row(
                    "SELECT name FROM sqlite_master WHERE type='table' AND name = ?1 LIMIT 1",
                    params![table_name],
                    |row| row.get(0),
                )
                .optional()?;
            if exists.is_none() {
                return Err(PointLedgerError::SchemaMismatch(format!(
                    "legacy table '{table_name}' does not exist"
                )));
            }

            let sql = format!("SELECT playername, points FROM \"{table_name}\"");
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], |row| {
                let id_str: String = row.get(0)?;
                let points: i64 = row.get(1)?;
                Ok((id_str, points))
            })?;
            let mut entries = Vec::new();
            let mut total: i128 = 0;
            for r in rows {
                let (id_str, points) = r?;
                if points < 0 {
                    return Err(PointLedgerError::NegativeAmount);
                }
                let uuid = Uuid::parse_str(&id_str)
                    .map_err(|_| PointLedgerError::InvalidUuid(id_str.clone()))?;
                total += i128::from(points);
                entries.push((uuid, None, points));
            }
            (entries, total)
        };

        let (entries, total) = imported;
        if !dry_run {
            self.replace_all_atomic(
                &entries,
                total,
                &format!("Imported legacy table {table_name}"),
            )?;
        }
        Ok((entries.len(), total))
    }

    /// Executes a closure with direct access to the SQLite connection (used in unit tests).
    #[cfg(test)]
    pub(crate) fn with_conn<T>(&self, f: impl FnOnce(&Connection) -> LedgerResult<T>) -> LedgerResult<T> {
        let conn = self.conn.lock();
        f(&conn)
    }
}

fn get_points_conn(conn: &Connection, uuid: Uuid) -> LedgerResult<Option<i64>> {
    let pts = conn
        .query_row(
            "SELECT points FROM playerpoints_points WHERE uuid = ?1 LIMIT 1",
            params![uuid.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(pts)
}

fn set_points_tx(tx: &Transaction<'_>, uuid: Uuid, points: i64) -> LedgerResult<()> {
    tx.execute(
        "INSERT INTO playerpoints_points (uuid, points) VALUES (?1, ?2)
         ON CONFLICT(uuid) DO UPDATE SET points = excluded.points",
        params![uuid.to_string(), points],
    )?;
    Ok(())
}

fn upsert_username_conn(conn: &Connection, uuid: Uuid, username: &str) -> LedgerResult<()> {
    let clean = truncate_chars(username.trim(), 30);
    conn.execute(
        "INSERT INTO playerpoints_username_cache (uuid, username) VALUES (?1, ?2)
         ON CONFLICT(uuid) DO UPDATE SET username = excluded.username",
        params![uuid.to_string(), clean],
    )?;
    Ok(())
}

fn upsert_username_tx(tx: &Transaction<'_>, uuid: Uuid, username: &str) -> LedgerResult<()> {
    let clean = truncate_chars(username.trim(), 30);
    tx.execute(
        "INSERT INTO playerpoints_username_cache (uuid, username) VALUES (?1, ?2)
         ON CONFLICT(uuid) DO UPDATE SET username = excluded.username",
        params![uuid.to_string(), clean],
    )?;
    Ok(())
}

fn lookup_uuid_by_name_conn(conn: &Connection, username: &str) -> LedgerResult<Option<(Uuid, String)>> {
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT uuid, username FROM playerpoints_username_cache
             WHERE LOWER(username) = LOWER(?1)
             LIMIT 1",
            params![username],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match row {
        Some((u, name)) => {
            let uuid = Uuid::parse_str(&u).map_err(|_| PointLedgerError::InvalidUuid(u))?;
            Ok(Some((uuid, name)))
        }
        None => Ok(None),
    }
}

fn lookup_name_conn(conn: &Connection, uuid: Uuid) -> LedgerResult<Option<String>> {
    let name = conn
        .query_row(
            "SELECT username FROM playerpoints_username_cache WHERE uuid = ?1 LIMIT 1",
            params![uuid.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(name)
}

fn log_tx(
    tx: &Transaction<'_>,
    transaction_type: &str,
    description: &str,
    source: Option<&str>,
    receiver: &str,
    amount: i64,
) -> LedgerResult<()> {
    let tx_t = truncate_chars(transaction_type, 20);
    let desc = truncate_chars(description, 100);
    let src = source.map(|s| truncate_chars(s, 36));
    let recv = truncate_chars(receiver, 36);
    tx.execute(
        "INSERT INTO playerpoints_transaction_log
            (transaction_type, description, source, receiver, amount)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![tx_t, desc, src, recv, amount],
    )?;
    Ok(())
}

pub(crate) fn total_points_conn(conn: &Connection) -> LedgerResult<i128> {
    let mut stmt = conn.prepare("SELECT points FROM playerpoints_points")?;
    let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
    let mut sum: i128 = 0;
    for r in rows {
        sum += i128::from(r?);
    }
    Ok(sum)
}

fn load_leaderboard_conn(
    conn: &Connection,
    show_non_player: bool,
) -> LedgerResult<Vec<LeaderboardEntry>> {
    let mut stmt = conn.prepare(
        "SELECT p.uuid, COALESCE(c.username, p.uuid), p.points
         FROM playerpoints_points p
         LEFT JOIN playerpoints_username_cache c ON c.uuid = p.uuid
         ORDER BY p.points DESC, LOWER(COALESCE(c.username, p.uuid)) ASC, p.uuid ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        let u: String = row.get(0)?;
        let name: String = row.get(1)?;
        let points: i64 = row.get(2)?;
        Ok((u, name, points))
    })?;
    let mut out = Vec::new();
    for r in rows {
        let (u, username, points) = r?;
        let Ok(uuid) = Uuid::parse_str(&u) else {
            continue;
        };
        if !show_non_player && is_non_player_account(uuid) {
            continue;
        }
        out.push(LeaderboardEntry {
            uuid,
            username,
            points,
        });
    }
    Ok(out)
}
