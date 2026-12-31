//! SQLite WAL storage preserving all 11 exact `EconomyShopGUI-Premium/database.db` tables:
//!
//! - `dynamicStock`
//! - `item_stock_schedules`
//! - `itemstock`
//! - `maxStocks`
//! - `original_limits`
//! - `original_stocks`
//! - `playerSellLimits`
//! - `player_price_modifiers`
//! - `playerstock`
//! - `sellLimits`
//! - `sell_limit_schedules`

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};

use crate::config::DynamicPricingConfig;
use crate::error::ShopResult;

/// Exact list of all 11 tables in `EconomyShopGUI-Premium/database.db`.
pub const ALL_TABLES: &[&str] = &[
    "dynamicStock",
    "item_stock_schedules",
    "itemstock",
    "maxStocks",
    "original_limits",
    "original_stocks",
    "playerSellLimits",
    "player_price_modifiers",
    "playerstock",
    "sellLimits",
    "sell_limit_schedules",
];

/// Thread-safe SQLite WAL storage for `shopgui`.
#[derive(Debug)]
pub struct ShopStorage {
    conn: Mutex<Connection>,
}

impl ShopStorage {
    /// Opens or creates `db_path` in WAL mode and ensures all 11 tables exist.
    pub fn open(db_path: &Path) -> ShopResult<Self> {
        if let Some(parent) = db_path.parent()
            && !parent.as_os_str().is_empty()
        {
            let _ = fs::create_dir_all(parent);
        }
        let conn = Connection::open(db_path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;",
        )?;
        let storage = Self {
            conn: Mutex::new(conn),
        };
        storage.ensure_schema()?;
        Ok(storage)
    }

    /// Opens an in-memory SQLite database with the exact 11-table schema (for tests).
    pub fn open_in_memory() -> ShopResult<Self> {
        let conn = Connection::open_in_memory()?;
        let storage = Self {
            conn: Mutex::new(conn),
        };
        storage.ensure_schema()?;
        Ok(storage)
    }

    /// Ensures all 11 `EconomyShopGUI-Premium` tables exist with identical DDL.
    fn ensure_schema(&self) -> ShopResult<()> {
        let conn = self.conn.lock();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS dynamicStock (item TEXT NOT NULL UNIQUE, stock INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS item_stock_schedules (item TEXT NOT NULL, mode INTEGER NOT NULL, restock TEXT NOT NULL, UNIQUE(item, mode));
             CREATE TABLE IF NOT EXISTS itemstock (item TEXT NOT NULL UNIQUE, amount INTEGER NOT NULL, restock TEXT);
             CREATE TABLE IF NOT EXISTS maxStocks (item TEXT NOT NULL UNIQUE, maxStock INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS original_limits (item TEXT NOT NULL UNIQUE, amount INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS original_stocks (item TEXT NOT NULL UNIQUE, amount INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS playerSellLimits (item TEXT NOT NULL, uuid TEXT NOT NULL, amount INTEGER NOT NULL, restock TEXT, UNIQUE(item, uuid));
             CREATE TABLE IF NOT EXISTS player_price_modifiers (uuid TEXT NOT NULL UNIQUE, data TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS playerstock (item TEXT NOT NULL, uuid TEXT NOT NULL, amount INTEGER NOT NULL, restock TEXT, UNIQUE(item, uuid));
             CREATE TABLE IF NOT EXISTS sellLimits (item TEXT NOT NULL UNIQUE, amount INTEGER NOT NULL, restock TEXT);
             CREATE TABLE IF NOT EXISTS sell_limit_schedules (item TEXT NOT NULL, mode INTEGER NOT NULL, restock TEXT NOT NULL, UNIQUE(item, mode));",
        )?;
        Ok(())
    }

    /// Lists all table names present in the database (sorted).
    pub fn table_names(&self) -> ShopResult<Vec<String>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut names = Vec::new();
        for row in rows {
            names.push(row?);
        }
        Ok(names)
    }

    // --- Dynamic stock & pricing ---

    /// Gets the current virtual stock for dynamic pricing (`default = max_stock / 2`).
    pub fn get_dynamic_stock(&self, item_key: &str, default_stock: i64) -> ShopResult<i64> {
        let conn = self.conn.lock();
        let val: Option<i64> = conn
            .query_row(
                "SELECT stock FROM dynamicStock WHERE item = ?1",
                params![item_key],
                |r| r.get(0),
            )
            .optional()?;
        Ok(val.unwrap_or(default_stock))
    }

    /// Adjusts virtual dynamic stock (`delta < 0` on buy, `delta > 0` on sell) clamped to `[min_stock, max_stock]`.
    pub fn adjust_dynamic_stock(
        &self,
        item_key: &str,
        delta: i64,
        cfg: &DynamicPricingConfig,
    ) -> ShopResult<i64> {
        let conn = self.conn.lock();
        let max_s = cfg.max_stock.max(1);
        let min_s = cfg.min_stock.clamp(0, max_s);
        let default_s = (max_s / 2).max(min_s);
        let cur: i64 = conn
            .query_row(
                "SELECT stock FROM dynamicStock WHERE item = ?1",
                params![item_key],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(default_s);
        let next = cur.saturating_add(delta).clamp(min_s, max_s);
        conn.execute(
            "INSERT INTO dynamicStock (item, stock) VALUES (?1, ?2)
             ON CONFLICT(item) DO UPDATE SET stock = excluded.stock",
            params![item_key, next],
        )?;
        Ok(next)
    }

    /// Resets all dynamic stock records.
    pub fn reset_dynamic_stock(&self) -> ShopResult<usize> {
        let conn = self.conn.lock();
        let affected = conn.execute("DELETE FROM dynamicStock", [])?;
        Ok(affected)
    }

    /// Count of rows in `dynamicStock`.
    pub fn dynamic_stock_count(&self) -> ShopResult<i64> {
        let conn = self.conn.lock();
        Ok(conn.query_row("SELECT COUNT(*) FROM dynamicStock", [], |r| r.get(0))?)
    }

    // --- Item & player stock limits ---

    /// Reads remaining global item stock if tracked in `itemstock`.
    pub fn get_item_stock(&self, item_key: &str) -> ShopResult<Option<i64>> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT amount FROM itemstock WHERE item = ?1",
            params![item_key],
            |r| r.get(0),
        )
        .optional()
        .map_err(Into::into)
    }

    /// Writes remaining global item stock to `itemstock`.
    pub fn set_item_stock(&self, item_key: &str, amount: i64, restock: Option<&str>) -> ShopResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO itemstock (item, amount, restock) VALUES (?1, ?2, ?3)
             ON CONFLICT(item) DO UPDATE SET amount = excluded.amount, restock = excluded.restock",
            params![item_key, amount.max(0), restock],
        )?;
        Ok(())
    }

    /// Reads remaining per-player stock if tracked in `playerstock`.
    pub fn get_player_stock(&self, item_key: &str, uuid: &str) -> ShopResult<Option<i64>> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT amount FROM playerstock WHERE item = ?1 AND uuid = ?2",
            params![item_key, uuid],
            |r| r.get(0),
        )
        .optional()
        .map_err(Into::into)
    }

    /// Writes remaining per-player stock to `playerstock`.
    pub fn set_player_stock(
        &self,
        item_key: &str,
        uuid: &str,
        amount: i64,
        restock: Option<&str>,
    ) -> ShopResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO playerstock (item, uuid, amount, restock) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(item, uuid) DO UPDATE SET amount = excluded.amount, restock = excluded.restock",
            params![item_key, uuid, amount.max(0), restock],
        )?;
        Ok(())
    }

    // --- Global & per-player sell limits ---

    /// Reads remaining global sell limit if tracked in `sellLimits`.
    pub fn get_sell_limit(&self, item_key: &str) -> ShopResult<Option<i64>> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT amount FROM sellLimits WHERE item = ?1",
            params![item_key],
            |r| r.get(0),
        )
        .optional()
        .map_err(Into::into)
    }

    /// Writes remaining global sell limit to `sellLimits`.
    pub fn set_sell_limit(&self, item_key: &str, amount: i64, restock: Option<&str>) -> ShopResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO sellLimits (item, amount, restock) VALUES (?1, ?2, ?3)
             ON CONFLICT(item) DO UPDATE SET amount = excluded.amount, restock = excluded.restock",
            params![item_key, amount.max(0), restock],
        )?;
        Ok(())
    }

    /// Reads remaining per-player sell limit if tracked in `playerSellLimits`.
    pub fn get_player_sell_limit(&self, item_key: &str, uuid: &str) -> ShopResult<Option<i64>> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT amount FROM playerSellLimits WHERE item = ?1 AND uuid = ?2",
            params![item_key, uuid],
            |r| r.get(0),
        )
        .optional()
        .map_err(Into::into)
    }

    /// Writes remaining per-player sell limit to `playerSellLimits`.
    pub fn set_player_sell_limit(
        &self,
        item_key: &str,
        uuid: &str,
        amount: i64,
        restock: Option<&str>,
    ) -> ShopResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO playerSellLimits (item, uuid, amount, restock) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(item, uuid) DO UPDATE SET amount = excluded.amount, restock = excluded.restock",
            params![item_key, uuid, amount.max(0), restock],
        )?;
        Ok(())
    }

    /// Atomically checks and decrements global item stock inside a single SQLite transaction.
    /// Returns `Ok(None)` when reserved, or `Ok(Some(remaining))` when out of stock.
    pub fn try_consume_item_stock(&self, item_key: &str, default_max: i64, qty: i64) -> ShopResult<Option<i64>> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let rem: i64 = tx
            .query_row("SELECT amount FROM itemstock WHERE item = ?1", params![item_key], |r| r.get(0))
            .optional()?
            .unwrap_or(default_max);
        if rem < qty {
            return Ok(Some(rem));
        }
        tx.execute(
            "INSERT INTO itemstock (item, amount, restock) VALUES (?1, ?2, NULL)
             ON CONFLICT(item) DO UPDATE SET amount = excluded.amount",
            params![item_key, rem - qty],
        )?;
        tx.commit()?;
        Ok(None)
    }

    /// Refunds global item stock inside a single SQLite transaction.
    pub fn refund_item_stock(&self, item_key: &str, default_max: i64, qty: i64) -> ShopResult<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let rem: i64 = tx
            .query_row("SELECT amount FROM itemstock WHERE item = ?1", params![item_key], |r| r.get(0))
            .optional()?
            .unwrap_or(default_max);
        tx.execute(
            "INSERT INTO itemstock (item, amount, restock) VALUES (?1, ?2, NULL)
             ON CONFLICT(item) DO UPDATE SET amount = excluded.amount",
            params![item_key, rem.saturating_add(qty)],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Atomically checks and decrements per-player stock.
    pub fn try_consume_player_stock(&self, item_key: &str, uuid: &str, default_max: i64, qty: i64) -> ShopResult<Option<i64>> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let rem: i64 = tx
            .query_row("SELECT amount FROM playerstock WHERE item = ?1 AND uuid = ?2", params![item_key, uuid], |r| r.get(0))
            .optional()?
            .unwrap_or(default_max);
        if rem < qty {
            return Ok(Some(rem));
        }
        tx.execute(
            "INSERT INTO playerstock (item, uuid, amount, restock) VALUES (?1, ?2, ?3, NULL)
             ON CONFLICT(item, uuid) DO UPDATE SET amount = excluded.amount",
            params![item_key, uuid, rem - qty],
        )?;
        tx.commit()?;
        Ok(None)
    }

    /// Refunds per-player stock.
    pub fn refund_player_stock(&self, item_key: &str, uuid: &str, default_max: i64, qty: i64) -> ShopResult<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let rem: i64 = tx
            .query_row("SELECT amount FROM playerstock WHERE item = ?1 AND uuid = ?2", params![item_key, uuid], |r| r.get(0))
            .optional()?
            .unwrap_or(default_max);
        tx.execute(
            "INSERT INTO playerstock (item, uuid, amount, restock) VALUES (?1, ?2, ?3, NULL)
             ON CONFLICT(item, uuid) DO UPDATE SET amount = excluded.amount",
            params![item_key, uuid, rem.saturating_add(qty)],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Atomically checks and decrements global sell limit.
    pub fn try_consume_sell_limit(&self, item_key: &str, default_max: i64, qty: i64) -> ShopResult<Option<i64>> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let rem: i64 = tx
            .query_row("SELECT amount FROM sellLimits WHERE item = ?1", params![item_key], |r| r.get(0))
            .optional()?
            .unwrap_or(default_max);
        if rem < qty {
            return Ok(Some(rem));
        }
        tx.execute(
            "INSERT INTO sellLimits (item, amount, restock) VALUES (?1, ?2, NULL)
             ON CONFLICT(item) DO UPDATE SET amount = excluded.amount",
            params![item_key, rem - qty],
        )?;
        tx.commit()?;
        Ok(None)
    }

    /// Refunds global sell limit.
    pub fn refund_sell_limit(&self, item_key: &str, default_max: i64, qty: i64) -> ShopResult<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let rem: i64 = tx
            .query_row("SELECT amount FROM sellLimits WHERE item = ?1", params![item_key], |r| r.get(0))
            .optional()?
            .unwrap_or(default_max);
        tx.execute(
            "INSERT INTO sellLimits (item, amount, restock) VALUES (?1, ?2, NULL)
             ON CONFLICT(item) DO UPDATE SET amount = excluded.amount",
            params![item_key, rem.saturating_add(qty)],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Atomically checks and decrements per-player sell limit.
    pub fn try_consume_player_sell_limit(&self, item_key: &str, uuid: &str, default_max: i64, qty: i64) -> ShopResult<Option<i64>> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let rem: i64 = tx
            .query_row("SELECT amount FROM playerSellLimits WHERE item = ?1 AND uuid = ?2", params![item_key, uuid], |r| r.get(0))
            .optional()?
            .unwrap_or(default_max);
        if rem < qty {
            return Ok(Some(rem));
        }
        tx.execute(
            "INSERT INTO playerSellLimits (item, uuid, amount, restock) VALUES (?1, ?2, ?3, NULL)
             ON CONFLICT(item, uuid) DO UPDATE SET amount = excluded.amount",
            params![item_key, uuid, rem - qty],
        )?;
        tx.commit()?;
        Ok(None)
    }

    /// Refunds per-player sell limit.
    pub fn refund_player_sell_limit(&self, item_key: &str, uuid: &str, default_max: i64, qty: i64) -> ShopResult<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let rem: i64 = tx
            .query_row("SELECT amount FROM playerSellLimits WHERE item = ?1 AND uuid = ?2", params![item_key, uuid], |r| r.get(0))
            .optional()?
            .unwrap_or(default_max);
        tx.execute(
            "INSERT INTO playerSellLimits (item, uuid, amount, restock) VALUES (?1, ?2, ?3, NULL)
             ON CONFLICT(item, uuid) DO UPDATE SET amount = excluded.amount",
            params![item_key, uuid, rem.saturating_add(qty)],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Clears all stock and sell-limit override rows (`resetstock`).
    pub fn reset_all_stock(&self) -> ShopResult<usize> {
        let conn = self.conn.lock();
        let mut total = 0usize;
        total += conn.execute("DELETE FROM dynamicStock", [])?;
        total += conn.execute("DELETE FROM itemstock", [])?;
        total += conn.execute("DELETE FROM playerstock", [])?;
        total += conn.execute("DELETE FROM sellLimits", [])?;
        total += conn.execute("DELETE FROM playerSellLimits", [])?;
        Ok(total)
    }
}

/// Computes the dynamic unit price given `base_price`, current virtual `stock`, `scaling_percent`, and `cfg`.
///
/// When `stock == max_stock / 2`, returns `base_price`.
/// Lower stock raises price toward `base * (1 + scaling/100)`; higher stock lowers it toward `base * (1 - scaling/100)`.
#[must_use]
pub fn compute_dynamic_price(
    base_price: f64,
    stock: i64,
    scaling_percent: f64,
    cfg: &DynamicPricingConfig,
) -> f64 {
    if base_price <= 0.0 || !base_price.is_finite() {
        return base_price;
    }
    let max_s = cfg.max_stock.max(2) as f64;
    let mid = max_s / 2.0;
    let ratio = ((mid - stock as f64) / mid).clamp(-1.0, 1.0);
    let factor = 1.0 + ratio * (scaling_percent.clamp(0.0, 99.0) / 100.0);
    ((base_price * factor) * 100.0).round() / 100.0
}

/// Appends a single transaction line to `transaction-log.txt`.
pub fn append_transaction_log(
    path: &Path,
    player_name: &str,
    action: &str,
    item_key: &str,
    amount: u32,
    total_price: f64,
) {
    let ts = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S");
    let line = format!("[{ts}] {player_name} {action} x{amount} {item_key} for {total_price:.2}\n");
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(line.as_bytes());
    }
}
