//! SQLite WAL persistence layer for `vaultcore` (`plugins/vaultcore/vaultcore.db`).
//!
//! Stores fixed-point `i128` micro-units as decimal `TEXT` to preserve full 128-bit precision.

use std::path::Path;

use chrono::Utc;
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};
use soulshale_plugin::abi::Uuid;

use crate::ledger::StorageTxError;

/// Persisted account row.
#[derive(Clone, Debug)]
pub struct AccountRow {
    /// Player UUID.
    pub uuid: Uuid,
    /// World key (`""` = global).
    pub world: String,
    /// Cached player name.
    pub name: String,
    /// Exact balance in micro-units (`10^-4`).
    pub balance_micros: i128,
}

/// Persisted offline charge request row.
#[derive(Clone, Debug)]
pub struct PendingChargeRow {
    /// Auto-increment id.
    pub id: i64,
    /// Target player UUID.
    pub target_uuid: Uuid,
    /// Target player name.
    pub target_name: String,
    /// Requester player UUID.
    pub requester_uuid: Uuid,
    /// Requester player name.
    pub requester_name: String,
    /// Requested amount in micro-units (`10^-4`).
    pub amount_micros: i128,
    /// World key (`""` = global).
    pub world: String,
    /// Creation timestamp (epoch seconds).
    pub created_at: i64,
}

/// Persisted loan row.
#[derive(Clone, Debug)]
pub struct LoanRow {
    /// Auto-increment id.
    pub id: i64,
    /// Borrower player UUID.
    pub borrower_uuid: Uuid,
    /// Borrower display name.
    pub borrower_name: String,
    /// Original principal in micro-units (`10^-4`).
    pub principal_micros: i128,
    /// Remaining balance owed in micro-units (`10^-4`).
    pub remaining_micros: i128,
    /// Per-installment charge in micro-units (`10^-4`).
    pub installment_micros: i128,
    /// Interval between installments in seconds.
    pub interval_seconds: i64,
    /// Next automatic charge timestamp (epoch seconds).
    pub next_charge_at: i64,
    /// Consecutive missed payment count.
    pub missed_payments: u32,
    /// Missed payment limit before defaulting.
    pub max_missed_payments: u32,
    /// Status string: `"ACTIVE"`, `"PAID"`, `"DEFAULTED"`, or `"CANCELLED"`.
    pub status: String,
    /// Creation timestamp (epoch seconds).
    pub created_at: i64,
    /// Last update timestamp (epoch seconds).
    pub updated_at: i64,
}

impl PartialEq for LoanRow {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.borrower_uuid.to_u128() == other.borrower_uuid.to_u128()
            && self.borrower_name == other.borrower_name
            && self.principal_micros == other.principal_micros
            && self.remaining_micros == other.remaining_micros
            && self.installment_micros == other.installment_micros
            && self.interval_seconds == other.interval_seconds
            && self.next_charge_at == other.next_charge_at
            && self.missed_payments == other.missed_payments
            && self.max_missed_payments == other.max_missed_payments
            && self.status == other.status
            && self.created_at == other.created_at
            && self.updated_at == other.updated_at
    }
}

impl Eq for LoanRow {}

/// Thread-safe SQLite WAL database wrapper.
#[derive(Debug)]
pub struct VaultStorage {
    conn: Mutex<Connection>,
}

fn uuid_to_str(u: Uuid) -> String {
    uuid::Uuid::from_u128(u.to_u128()).hyphenated().to_string()
}

fn str_to_uuid(s: &str) -> Result<Uuid, String> {
    let parsed = uuid::Uuid::parse_str(s.trim()).map_err(|e| format!("invalid uuid '{s}': {e}"))?;
    Ok(Uuid::from_u128(parsed.as_u128()))
}

fn parse_i128(s: &str) -> Result<i128, String> {
    s.trim()
        .parse::<i128>()
        .map_err(|e| format!("invalid i128 '{s}': {e}"))
}

fn now_secs() -> i64 {
    Utc::now().timestamp()
}

impl VaultStorage {
    /// Opens or creates the SQLite WAL database at `path`.
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create db dir {}: {e}", parent.display()))?;
        }
        let conn = Connection::open(path)
            .map_err(|e| format!("failed to open sqlite {}: {e}", path.display()))?;
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA busy_timeout = 5000;")
            .map_err(|e| format!("failed to configure WAL: {e}"))?;
        let storage = Self {
            conn: Mutex::new(conn),
        };
        storage.init_schema()?;
        Ok(storage)
    }

    /// Creates an in-memory SQLite database (for unit tests).
    pub fn in_memory() -> Result<Self, String> {
        let conn =
            Connection::open_in_memory().map_err(|e| format!("in-memory sqlite failed: {e}"))?;
        let storage = Self {
            conn: Mutex::new(conn),
        };
        storage.init_schema()?;
        Ok(storage)
    }

    fn init_schema(&self) -> Result<(), String> {
        let conn = self.conn.lock();
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS accounts (
                uuid TEXT NOT NULL,
                world TEXT NOT NULL DEFAULT '',
                name TEXT NOT NULL DEFAULT '',
                balance_micros TEXT NOT NULL,
                updated_at INTEGER NOT NULL,
                PRIMARY KEY (uuid, world)
            );
            CREATE TABLE IF NOT EXISTS pending_charges (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                target_uuid TEXT NOT NULL,
                target_name TEXT NOT NULL DEFAULT '',
                requester_uuid TEXT NOT NULL,
                requester_name TEXT NOT NULL DEFAULT '',
                amount_micros TEXT NOT NULL,
                world TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL,
                delivered INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_pending_target ON pending_charges (target_uuid, delivered);
            CREATE TABLE IF NOT EXISTS loans (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                borrower_uuid TEXT NOT NULL,
                borrower_name TEXT NOT NULL DEFAULT '',
                principal_micros TEXT NOT NULL,
                remaining_micros TEXT NOT NULL,
                installment_micros TEXT NOT NULL,
                interval_seconds INTEGER NOT NULL,
                next_charge_at INTEGER NOT NULL,
                missed_payments INTEGER NOT NULL DEFAULT 0,
                max_missed_payments INTEGER NOT NULL,
                status TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_loans_borrower ON loans (borrower_uuid, status);
            CREATE INDEX IF NOT EXISTS idx_loans_due ON loans (status, next_charge_at);
            CREATE TABLE IF NOT EXISTS transactions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                kind TEXT NOT NULL,
                from_uuid TEXT,
                to_uuid TEXT,
                world TEXT NOT NULL DEFAULT '',
                amount_micros TEXT NOT NULL,
                balance_after_micros TEXT,
                note TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            "#,
        )
        .map_err(|e| format!("failed to initialize schema: {e}"))?;
        Ok(())
    }

    /// Loads every account row.
    pub fn load_all_accounts(&self) -> Result<Vec<AccountRow>, String> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare("SELECT uuid, world, name, balance_micros FROM accounts")
            .map_err(|e| e.to_string())?;
        let iter = stmt
            .query_map([], |row| {
                let u: String = row.get(0)?;
                let w: String = row.get(1)?;
                let n: String = row.get(2)?;
                let b: String = row.get(3)?;
                Ok((u, w, n, b))
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for item in iter {
            let (u, w, n, b) = item.map_err(|e| e.to_string())?;
            out.push(AccountRow {
                uuid: str_to_uuid(&u)?,
                world: w,
                name: n,
                balance_micros: parse_i128(&b)?,
            });
        }
        Ok(out)
    }

    /// Inserts or updates an account row with an exact balance.
    pub fn upsert_account(
        &self,
        uuid: Uuid,
        world: &str,
        name: &str,
        balance_micros: i128,
    ) -> Result<(), String> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO accounts (uuid, world, name, balance_micros, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(uuid, world) DO UPDATE SET
                name = CASE WHEN excluded.name != '' THEN excluded.name ELSE accounts.name END,
                balance_micros = excluded.balance_micros,
                updated_at = excluded.updated_at",
            params![
                uuid_to_str(uuid),
                world,
                name,
                balance_micros.to_string(),
                now_secs()
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Updates cached player name across all world rows for `uuid`.
    pub fn update_account_name(&self, uuid: Uuid, name: &str) -> Result<(), String> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE accounts SET name = ?1, updated_at = ?2 WHERE uuid = ?3",
            params![name, now_secs(), uuid_to_str(uuid)],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Explicitly sets an account balance inside a transaction and logs the change.
    pub fn set_balance_tx(
        &self,
        uuid: Uuid,
        world: &str,
        name: &str,
        new_balance: i128,
        note: &str,
    ) -> Result<(), String> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let now = now_secs();
        let u_str = uuid_to_str(uuid);
        let bal_str = new_balance.to_string();
        tx.execute(
            "INSERT INTO accounts (uuid, world, name, balance_micros, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(uuid, world) DO UPDATE SET
                name = CASE WHEN excluded.name != '' THEN excluded.name ELSE accounts.name END,
                balance_micros = excluded.balance_micros,
                updated_at = excluded.updated_at",
            params![&u_str, world, name, &bal_str, now],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO transactions (kind, from_uuid, to_uuid, world, amount_micros, balance_after_micros, note, created_at)
             VALUES ('SET', NULL, ?1, ?2, ?3, ?4, ?5, ?6)",
            params![&u_str, world, &bal_str, &bal_str, note, now],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }

    /// Atomically deposits `amount_micros` inside a SQLite transaction.
    pub fn deposit_tx(
        &self,
        uuid: Uuid,
        world: &str,
        name: &str,
        amount_micros: i128,
        note: &str,
    ) -> Result<i128, StorageTxError> {
        let mut conn = self.conn.lock();
        let tx = conn
            .transaction()
            .map_err(|e| StorageTxError::Db(e.to_string()))?;
        let u_str = uuid_to_str(uuid);
        let current: i128 = tx
            .query_row(
                "SELECT balance_micros FROM accounts WHERE uuid = ?1 AND world = ?2",
                params![&u_str, world],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| StorageTxError::Db(e.to_string()))?
            .map(|s| parse_i128(&s).map_err(StorageTxError::Db))
            .transpose()?
            .unwrap_or(0);
        let new_bal = current
            .checked_add(amount_micros)
            .ok_or(StorageTxError::Limit)?;
        let now = now_secs();
        tx.execute(
            "INSERT INTO accounts (uuid, world, name, balance_micros, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(uuid, world) DO UPDATE SET
                name = CASE WHEN excluded.name != '' THEN excluded.name ELSE accounts.name END,
                balance_micros = excluded.balance_micros,
                updated_at = excluded.updated_at",
            params![&u_str, world, name, new_bal.to_string(), now],
        )
        .map_err(|e| StorageTxError::Db(e.to_string()))?;
        tx.execute(
            "INSERT INTO transactions (kind, from_uuid, to_uuid, world, amount_micros, balance_after_micros, note, created_at)
             VALUES ('DEPOSIT', NULL, ?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                &u_str,
                world,
                amount_micros.to_string(),
                new_bal.to_string(),
                note,
                now
            ],
        )
        .map_err(|e| StorageTxError::Db(e.to_string()))?;
        tx.commit()
            .map_err(|e| StorageTxError::Db(e.to_string()))?;
        Ok(new_bal)
    }

    /// Atomically withdraws `amount_micros` inside a SQLite transaction.
    pub fn withdraw_tx(
        &self,
        uuid: Uuid,
        world: &str,
        amount_micros: i128,
        note: &str,
    ) -> Result<i128, StorageTxError> {
        let mut conn = self.conn.lock();
        let tx = conn
            .transaction()
            .map_err(|e| StorageTxError::Db(e.to_string()))?;
        let u_str = uuid_to_str(uuid);
        let current: i128 = tx
            .query_row(
                "SELECT balance_micros FROM accounts WHERE uuid = ?1 AND world = ?2",
                params![&u_str, world],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| StorageTxError::Db(e.to_string()))?
            .map(|s| parse_i128(&s).map_err(StorageTxError::Db))
            .transpose()?
            .ok_or(StorageTxError::Insufficient)?;
        let new_bal = current
            .checked_sub(amount_micros)
            .filter(|v| *v >= 0)
            .ok_or(StorageTxError::Insufficient)?;
        let now = now_secs();
        tx.execute(
            "UPDATE accounts SET balance_micros = ?1, updated_at = ?2 WHERE uuid = ?3 AND world = ?4",
            params![new_bal.to_string(), now, &u_str, world],
        )
        .map_err(|e| StorageTxError::Db(e.to_string()))?;
        tx.execute(
            "INSERT INTO transactions (kind, from_uuid, to_uuid, world, amount_micros, balance_after_micros, note, created_at)
             VALUES ('WITHDRAW', ?1, NULL, ?2, ?3, ?4, ?5, ?6)",
            params![
                &u_str,
                world,
                amount_micros.to_string(),
                new_bal.to_string(),
                note,
                now
            ],
        )
        .map_err(|e| StorageTxError::Db(e.to_string()))?;
        tx.commit()
            .map_err(|e| StorageTxError::Db(e.to_string()))?;
        Ok(new_bal)
    }

    /// Atomically transfers `amount_micros` from `from` to `to` in a single transaction.
    pub fn transfer_tx(
        &self,
        from: Uuid,
        to: Uuid,
        world: &str,
        to_name: &str,
        amount_micros: i128,
        note: &str,
    ) -> Result<(i128, i128), StorageTxError> {
        let mut conn = self.conn.lock();
        let tx = conn
            .transaction()
            .map_err(|e| StorageTxError::Db(e.to_string()))?;
        let from_str = uuid_to_str(from);
        let to_str = uuid_to_str(to);
        let from_cur: i128 = tx
            .query_row(
                "SELECT balance_micros FROM accounts WHERE uuid = ?1 AND world = ?2",
                params![&from_str, world],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| StorageTxError::Db(e.to_string()))?
            .map(|s| parse_i128(&s).map_err(StorageTxError::Db))
            .transpose()?
            .ok_or(StorageTxError::Insufficient)?;
        let from_new = from_cur
            .checked_sub(amount_micros)
            .filter(|v| *v >= 0)
            .ok_or(StorageTxError::Insufficient)?;
        let to_cur: i128 = tx
            .query_row(
                "SELECT balance_micros FROM accounts WHERE uuid = ?1 AND world = ?2",
                params![&to_str, world],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| StorageTxError::Db(e.to_string()))?
            .map(|s| parse_i128(&s).map_err(StorageTxError::Db))
            .transpose()?
            .unwrap_or(0);
        let to_new = to_cur
            .checked_add(amount_micros)
            .ok_or(StorageTxError::Limit)?;
        let now = now_secs();
        tx.execute(
            "UPDATE accounts SET balance_micros = ?1, updated_at = ?2 WHERE uuid = ?3 AND world = ?4",
            params![from_new.to_string(), now, &from_str, world],
        )
        .map_err(|e| StorageTxError::Db(e.to_string()))?;
        tx.execute(
            "INSERT INTO accounts (uuid, world, name, balance_micros, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(uuid, world) DO UPDATE SET
                name = CASE WHEN excluded.name != '' THEN excluded.name ELSE accounts.name END,
                balance_micros = excluded.balance_micros,
                updated_at = excluded.updated_at",
            params![&to_str, world, to_name, to_new.to_string(), now],
        )
        .map_err(|e| StorageTxError::Db(e.to_string()))?;
        tx.execute(
            "INSERT INTO transactions (kind, from_uuid, to_uuid, world, amount_micros, balance_after_micros, note, created_at)
             VALUES ('TRANSFER', ?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                &from_str,
                &to_str,
                world,
                amount_micros.to_string(),
                from_new.to_string(),
                note,
                now
            ],
        )
        .map_err(|e| StorageTxError::Db(e.to_string()))?;
        tx.commit()
            .map_err(|e| StorageTxError::Db(e.to_string()))?;
        Ok((from_new, to_new))
    }

    // -- Pending offline charge queue --

    /// Enqueues an offline charge request.
    #[allow(clippy::too_many_arguments)]
    pub fn insert_pending_charge(
        &self,
        target_uuid: Uuid,
        target_name: &str,
        requester_uuid: Uuid,
        requester_name: &str,
        amount_micros: i128,
        world: &str,
    ) -> Result<i64, String> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO pending_charges (target_uuid, target_name, requester_uuid, requester_name, amount_micros, world, created_at, delivered)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0)",
            params![
                uuid_to_str(target_uuid),
                target_name,
                uuid_to_str(requester_uuid),
                requester_name,
                amount_micros.to_string(),
                world,
                now_secs()
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(conn.last_insert_rowid())
    }

    /// Returns `(shown, total_pending)` undelivered charges for `target_uuid`, marking up to
    /// `limit` rows as delivered atomically.
    pub fn drain_pending_charges(
        &self,
        target_uuid: Uuid,
        limit: usize,
    ) -> Result<(Vec<PendingChargeRow>, usize), String> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let t_str = uuid_to_str(target_uuid);
        let total: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM pending_charges WHERE target_uuid = ?1 AND delivered = 0",
                params![&t_str],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        let mut stmt = tx
            .prepare(
                "SELECT id, target_uuid, target_name, requester_uuid, requester_name, amount_micros, world, created_at
                 FROM pending_charges
                 WHERE target_uuid = ?1 AND delivered = 0
                 ORDER BY id ASC
                 LIMIT ?2",
            )
            .map_err(|e| e.to_string())?;
        #[allow(clippy::type_complexity)]
        let rows_raw: Vec<(i64, String, String, String, String, String, String, i64)> = stmt
            .query_map(params![&t_str, limit as i64], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        drop(stmt);
        let mut out = Vec::with_capacity(rows_raw.len());
        for (id, tu, tn, ru, rn, am, w, ca) in rows_raw {
            tx.execute(
                "UPDATE pending_charges SET delivered = 1 WHERE id = ?1",
                params![id],
            )
            .map_err(|e| e.to_string())?;
            out.push(PendingChargeRow {
                id,
                target_uuid: str_to_uuid(&tu)?,
                target_name: tn,
                requester_uuid: str_to_uuid(&ru)?,
                requester_name: rn,
                amount_micros: parse_i128(&am)?,
                world: w,
                created_at: ca,
            });
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok((out, usize::try_from(total).unwrap_or(0)))
    }

    // -- Loans --

    /// Inserts a new loan record and returns its generated id.
    #[allow(clippy::too_many_arguments)]
    pub fn insert_loan(
        &self,
        borrower_uuid: Uuid,
        borrower_name: &str,
        principal_micros: i128,
        remaining_micros: i128,
        installment_micros: i128,
        interval_seconds: i64,
        next_charge_at: i64,
        missed_payments: u32,
        max_missed_payments: u32,
        status: &str,
    ) -> Result<i64, String> {
        let conn = self.conn.lock();
        let now = now_secs();
        conn.execute(
            "INSERT INTO loans (borrower_uuid, borrower_name, principal_micros, remaining_micros, installment_micros, interval_seconds, next_charge_at, missed_payments, max_missed_payments, status, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                uuid_to_str(borrower_uuid),
                borrower_name,
                principal_micros.to_string(),
                remaining_micros.to_string(),
                installment_micros.to_string(),
                interval_seconds,
                next_charge_at,
                missed_payments,
                max_missed_payments,
                status,
                now,
                now
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(conn.last_insert_rowid())
    }

    /// Deletes a loan row (used for rollback if initial deposit fails).
    pub fn delete_loan(&self, id: i64) -> Result<(), String> {
        let conn = self.conn.lock();
        conn.execute("DELETE FROM loans WHERE id = ?1", params![id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Updates a loan's remaining balance, next charge time, missed count, and status.
    pub fn update_loan(
        &self,
        id: i64,
        remaining_micros: i128,
        next_charge_at: i64,
        missed_payments: u32,
        status: &str,
    ) -> Result<(), String> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE loans SET remaining_micros = ?1, next_charge_at = ?2, missed_payments = ?3, status = ?4, updated_at = ?5 WHERE id = ?6",
            params![
                remaining_micros.to_string(),
                next_charge_at,
                missed_payments,
                status,
                now_secs(),
                id
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    #[allow(clippy::type_complexity)]
    fn map_loan_row(
        raw: (i64, String, String, String, String, String, i64, i64, u32, u32, String, i64, i64),
    ) -> Result<LoanRow, String> {
        Ok(LoanRow {
            id: raw.0,
            borrower_uuid: str_to_uuid(&raw.1)?,
            borrower_name: raw.2,
            principal_micros: parse_i128(&raw.3)?,
            remaining_micros: parse_i128(&raw.4)?,
            installment_micros: parse_i128(&raw.5)?,
            interval_seconds: raw.6,
            next_charge_at: raw.7,
            missed_payments: raw.8,
            max_missed_payments: raw.9,
            status: raw.10,
            created_at: raw.11,
            updated_at: raw.12,
        })
    }

    /// Lists loans for `borrower_uuid`.
    pub fn loans_for_player(&self, borrower_uuid: Uuid) -> Result<Vec<LoanRow>, String> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT id, borrower_uuid, borrower_name, principal_micros, remaining_micros, installment_micros,
                        interval_seconds, next_charge_at, missed_payments, max_missed_payments, status, created_at, updated_at
                 FROM loans WHERE borrower_uuid = ?1 ORDER BY id DESC",
            )
            .map_err(|e| e.to_string())?;
        let raw_rows = stmt
            .query_map(params![uuid_to_str(borrower_uuid)], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    r.get(10)?,
                    r.get(11)?,
                    r.get(12)?,
                ))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        raw_rows.into_iter().map(Self::map_loan_row).collect()
    }

    /// Lists all `ACTIVE` loans due at or before `now_secs`.
    pub fn due_active_loans(&self, now: i64) -> Result<Vec<LoanRow>, String> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT id, borrower_uuid, borrower_name, principal_micros, remaining_micros, installment_micros,
                        interval_seconds, next_charge_at, missed_payments, max_missed_payments, status, created_at, updated_at
                 FROM loans WHERE status = 'ACTIVE' AND next_charge_at <= ?1 ORDER BY next_charge_at ASC",
            )
            .map_err(|e| e.to_string())?;
        let raw_rows = stmt
            .query_map(params![now], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    r.get(10)?,
                    r.get(11)?,
                    r.get(12)?,
                ))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        raw_rows.into_iter().map(Self::map_loan_row).collect()
    }

    /// Lists all loans across all players.
    pub fn all_loans(&self) -> Result<Vec<LoanRow>, String> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT id, borrower_uuid, borrower_name, principal_micros, remaining_micros, installment_micros,
                        interval_seconds, next_charge_at, missed_payments, max_missed_payments, status, created_at, updated_at
                 FROM loans ORDER BY id DESC",
            )
            .map_err(|e| e.to_string())?;
        let raw_rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    r.get(10)?,
                    r.get(11)?,
                    r.get(12)?,
                ))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        raw_rows.into_iter().map(Self::map_loan_row).collect()
    }

    /// Returns distinct UUIDs of players with at least one `DEFAULTED` loan.
    pub fn defaulted_borrowers(&self) -> Result<Vec<Uuid>, String> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare("SELECT DISTINCT borrower_uuid FROM loans WHERE status = 'DEFAULTED'")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        rows.into_iter().map(|s| str_to_uuid(&s)).collect()
    }

    /// Stores a metadata key-value entry.
    pub fn set_meta(&self, key: &str, value: &str) -> Result<(), String> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Reads a metadata value by key.
    pub fn get_meta(&self, key: &str) -> Result<Option<String>, String> {
        let conn = self.conn.lock();
        conn.query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| {
            r.get::<_, String>(0)
        })
        .optional()
        .map_err(|e| e.to_string())
    }
}
