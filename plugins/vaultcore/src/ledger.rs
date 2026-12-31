//! Fixed-point `i128` micro-unit (`10^-4`) economy ledger with `DashMap` hot cache,
//! atomic rollback-safe operations, optional per-world balances, leaderboard cache,
//! and `soulshale.services::ECONOMY` provider implementation.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use dashmap::DashMap;
use parking_lot::RwLock;
use soulshale_plugin::abi::Uuid;
use soulshale_plugin::{Error, ErrorCode};
use soulshale_plugin::services::{EconomyProvider, Outcome, Refusal};

use crate::config::{MICRO_SCALE, VaultConfig, format_currency_micros};
use crate::storage::VaultStorage;

/// Key for an account in the hot cache: `(player_uuid, world_key)`.
/// Empty `world_key` (`""`) represents the global economy.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AccountKey {
    /// Player UUID (canonical 128-bit).
    pub uuid: u128,
    /// Canonical lowercase world key, or `""` for global.
    pub world: String,
}

impl AccountKey {
    /// Creates a key for `uuid` in `world`.
    pub fn new(uuid: Uuid, world: &str) -> Self {
        Self {
            uuid: uuid.to_u128(),
            world: world.to_owned(),
        }
    }

    /// Global economy account key.
    pub fn global(uuid: Uuid) -> Self {
        Self::new(uuid, "")
    }
}

/// Leaderboard entry snapshot.
#[derive(Clone, Debug)]
pub struct TopEntry {
    /// Player UUID.
    pub uuid: Uuid,
    /// Cached display name.
    pub name: String,
    /// Exact balance in micro-units (`10^-4`).
    pub balance_micros: i128,
}

impl PartialEq for TopEntry {
    fn eq(&self, other: &Self) -> bool {
        self.uuid.to_u128() == other.uuid.to_u128()
            && self.name == other.name
            && self.balance_micros == other.balance_micros
    }
}

impl Eq for TopEntry {}

/// Ledger error variants.
#[derive(Debug, thiserror::Error)]
pub enum LedgerError {
    /// Invalid or non-finite amount.
    #[error("invalid amount: {0}")]
    InvalidAmount(String),
    /// Negative balance rejected.
    #[error("insufficient funds")]
    InsufficientFunds,
    /// Account missing.
    #[error("account not found")]
    NoAccount,
    /// Numeric overflow / limit reached.
    #[error("balance limit exceeded")]
    LimitExceeded,
    /// Persistence layer failure.
    #[error("storage error: {0}")]
    Storage(String),
}

/// Converts a finite `f64` amount to exact `i128` micro-units (`10^-4`).
pub fn f64_to_micros(amount: f64) -> Result<i128, LedgerError> {
    if !amount.is_finite() {
        return Err(LedgerError::InvalidAmount("non-finite number".to_owned()));
    }
    if amount < 0.0 {
        return Err(LedgerError::InvalidAmount("negative amount".to_owned()));
    }
    let scaled = amount * (MICRO_SCALE as f64);
    if !scaled.is_finite() || scaled > (i128::MAX as f64) / 2.0 {
        return Err(LedgerError::LimitExceeded);
    }
    Ok(scaled.round() as i128)
}

/// Converts `i128` micro-units back to `f64` at the ABI boundary.
#[inline]
pub fn micros_to_f64(micros: i128) -> f64 {
    (micros as f64) / (MICRO_SCALE as f64)
}

/// Parses a decimal or scientific-notation amount string (e.g. `"9.43E8"`, `"1,250.50"`,
/// `"100"`) directly into exact `i128` micro-units (`10^-4`) without intermediate `f64` drift!
pub fn parse_amount_micros(input: &str) -> Result<i128, LedgerError> {
    let cleaned = input.trim().replace([',', '_'], "");
    if cleaned.is_empty() {
        return Err(LedgerError::InvalidAmount("empty".to_owned()));
    }
    let (neg, unsigned) = if let Some(rest) = cleaned.strip_prefix('-') {
        (true, rest)
    } else if let Some(rest) = cleaned.strip_prefix('+') {
        (false, rest)
    } else {
        (false, cleaned.as_str())
    };
    if neg {
        return Err(LedgerError::InvalidAmount("negative amount".to_owned()));
    }
    parse_unsigned_decimal_to_micros(unsigned)
}

/// Parses an unsigned decimal/scientific string into exact `i128` micro-units (`10^-4`),
/// rounding half-up only beyond the 4th fractional digit.
pub fn parse_unsigned_decimal_to_micros(unsigned: &str) -> Result<i128, LedgerError> {
    let s = unsigned.trim();
    if s.is_empty() {
        return Err(LedgerError::InvalidAmount("empty".to_owned()));
    }
    let (mantissa, exp): (&str, i32) = match s.find(['e', 'E']) {
        Some(pos) => {
            let m = &s[..pos];
            let e_str = &s[pos + 1..];
            let e = e_str
                .parse::<i32>()
                .map_err(|_| LedgerError::InvalidAmount(format!("bad exponent: {s}")))?;
            (m, e)
        }
        None => (s, 0),
    };

    let (int_part, frac_part) = match mantissa.split_once('.') {
        Some((i, f)) => (i, f),
        None => (mantissa, ""),
    };
    if int_part.is_empty() && frac_part.is_empty() {
        return Err(LedgerError::InvalidAmount(format!("no digits: {s}")));
    }
    if !int_part.bytes().all(|b| b.is_ascii_digit())
        || !frac_part.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(LedgerError::InvalidAmount(format!("non-digit: {s}")));
    }

    // All mantissa digits concatenated; decimal point is `frac_part.len()` from the right.
    // We want to scale by 10^4, so net shift left is `4 + exp - frac_part.len()`.
    let mut digits = String::with_capacity(int_part.len() + frac_part.len());
    digits.push_str(int_part);
    digits.push_str(frac_part);
    let trimmed = digits.trim_start_matches('0');
    if trimmed.is_empty() {
        return Ok(0);
    }

    let frac_len = i64::try_from(frac_part.len())
        .map_err(|_| LedgerError::InvalidAmount("fraction too long".to_owned()))?;
    let shift = 4i64 + i64::from(exp) - frac_len;

    if shift >= 0 {
        let mut num: i128 = 0;
        for b in trimmed.bytes() {
            let d = i128::from(b - b'0');
            num = num
                .checked_mul(10)
                .and_then(|v| v.checked_add(d))
                .ok_or(LedgerError::LimitExceeded)?;
        }
        let zeros = usize::try_from(shift).map_err(|_| LedgerError::LimitExceeded)?;
        if zeros > 38 {
            return Err(LedgerError::LimitExceeded);
        }
        for _ in 0..zeros {
            num = num.checked_mul(10).ok_or(LedgerError::LimitExceeded)?;
        }
        Ok(num)
    } else {
        let drop = usize::try_from(-shift).map_err(|_| LedgerError::LimitExceeded)?;
        let len = trimmed.len();
        if drop > len {
            // Check half-up rounding if drop == len + 1? Value < 0.1 micro, rounds to 0.
            return Ok(0);
        }
        let keep = len - drop;
        let keep_slice = &trimmed[..keep];
        let mut num: i128 = 0;
        for b in keep_slice.bytes() {
            let d = i128::from(b - b'0');
            num = num
                .checked_mul(10)
                .and_then(|v| v.checked_add(d))
                .ok_or(LedgerError::LimitExceeded)?;
        }
        if let Some(&first_dropped) = trimmed.as_bytes().get(keep)
            && first_dropped >= b'5'
        {
            num = num.checked_add(1).ok_or(LedgerError::LimitExceeded)?;
        }
        Ok(num)
    }
}

/// Core fixed-point economy ledger backed by `DashMap` hot cache and SQLite WAL storage.
#[derive(Debug)]
pub struct Ledger {
    storage: Arc<VaultStorage>,
    config: Arc<RwLock<VaultConfig>>,
    balances: DashMap<AccountKey, i128>,
    names: DashMap<u128, String>,
    name_to_uuid: DashMap<String, u128>,
    top_cache: RwLock<Vec<TopEntry>>,
    top_dirty: AtomicBool,
}

impl Ledger {
    /// Creates a new ledger and warms its hot cache from `storage`.
    pub fn new(storage: Arc<VaultStorage>, config: Arc<RwLock<VaultConfig>>) -> Result<Self, String> {
        let ledger = Self {
            storage,
            config,
            balances: DashMap::new(),
            names: DashMap::new(),
            name_to_uuid: DashMap::new(),
            top_cache: RwLock::new(Vec::new()),
            top_dirty: AtomicBool::new(true),
        };
        ledger.reload_cache()?;
        Ok(ledger)
    }

    /// Reloads all accounts from SQLite into the in-memory `DashMap` hot cache.
    pub fn reload_cache(&self) -> Result<usize, String> {
        let rows = self.storage.load_all_accounts()?;
        self.balances.clear();
        self.names.clear();
        self.name_to_uuid.clear();
        let count = rows.len();
        for row in rows {
            let key = AccountKey {
                uuid: row.uuid.to_u128(),
                world: row.world,
            };
            self.balances.insert(key, row.balance_micros);
            if !row.name.is_empty() {
                self.names.insert(row.uuid.to_u128(), row.name.clone());
                self.name_to_uuid
                    .insert(row.name.to_ascii_lowercase(), row.uuid.to_u128());
            }
        }
        self.top_dirty.store(true, Ordering::Release);
        Ok(count)
    }

    /// Resolves world name to its canonical ledger namespace (`""` for global).
    pub fn resolve_world(&self, world: &str) -> String {
        self.config.read().world_balances.resolve_world(world)
    }

    /// Records/updates the known display name for a player UUID.
    pub fn remember_name(&self, uuid: Uuid, name: &str) {
        if name.is_empty() {
            return;
        }
        self.names.insert(uuid.to_u128(), name.to_owned());
        self.name_to_uuid
            .insert(name.to_ascii_lowercase(), uuid.to_u128());
        let _ = self.storage.update_account_name(uuid, name);
        self.top_dirty.store(true, Ordering::Release);
    }

    /// Looks up cached player name by UUID.
    pub fn name_of(&self, uuid: Uuid) -> Option<String> {
        self.names.get(&uuid.to_u128()).map(|v| v.value().clone())
    }

    /// Looks up cached UUID by player name (case-insensitive).
    pub fn find_uuid_by_name(&self, name: &str) -> Option<Uuid> {
        self.name_to_uuid
            .get(&name.to_ascii_lowercase())
            .map(|v| Uuid::from_u128(*v.value()))
    }

    /// Checks whether an account exists in `world` (`""` = global).
    pub fn has_account(&self, uuid: Uuid, world: &str) -> bool {
        let w = self.resolve_world(world);
        self.balances.contains_key(&AccountKey::new(uuid, &w))
    }

    /// Ensures an account exists with initial balance 0 (idempotent).
    pub fn create_account(&self, uuid: Uuid, name: &str, world: &str) -> Result<(), LedgerError> {
        let w = self.resolve_world(world);
        let key = AccountKey::new(uuid, &w);
        if self.balances.contains_key(&key) {
            if !name.is_empty() {
                self.remember_name(uuid, name);
            }
            return Ok(());
        }
        let known_name = if name.is_empty() {
            self.name_of(uuid).unwrap_or_default()
        } else {
            name.to_owned()
        };
        self.storage
            .upsert_account(uuid, &w, &known_name, 0)
            .map_err(LedgerError::Storage)?;
        self.balances.entry(key).or_insert(0);
        if !known_name.is_empty() {
            self.names.insert(uuid.to_u128(), known_name.clone());
            self.name_to_uuid
                .insert(known_name.to_ascii_lowercase(), uuid.to_u128());
        }
        self.top_dirty.store(true, Ordering::Release);
        Ok(())
    }

    /// Gets the exact balance in micro-units; `None` if no account exists.
    pub fn balance_micros(&self, uuid: Uuid, world: &str) -> Option<i128> {
        let w = self.resolve_world(world);
        self.balances
            .get(&AccountKey::new(uuid, &w))
            .map(|v| *v.value())
    }

    /// Sets the balance explicitly (admin `/eco set` or import). Creates account if missing.
    pub fn set_balance_micros(
        &self,
        uuid: Uuid,
        name: &str,
        world: &str,
        new_balance: i128,
        note: &str,
    ) -> Result<i128, LedgerError> {
        if new_balance < 0 {
            return Err(LedgerError::InvalidAmount("negative balance".to_owned()));
        }
        let w = self.resolve_world(world);
        let key = AccountKey::new(uuid, &w);
        let known_name = if name.is_empty() {
            self.name_of(uuid).unwrap_or_default()
        } else {
            name.to_owned()
        };
        self.storage
            .set_balance_tx_cb(uuid, &w, &known_name, new_balance, note, || {
                self.balances.insert(key, new_balance);
                if !known_name.is_empty() {
                    self.names.insert(uuid.to_u128(), known_name.clone());
                    self.name_to_uuid
                        .insert(known_name.to_ascii_lowercase(), uuid.to_u128());
                }
                self.top_dirty.store(true, Ordering::Release);
            })
            .map_err(LedgerError::Storage)?;
        Ok(new_balance)
    }

    /// Atomically deposits `amount_micros` into `uuid` (creates account if absent).
    pub fn deposit_micros(
        &self,
        uuid: Uuid,
        world: &str,
        amount_micros: i128,
        note: &str,
    ) -> Result<i128, LedgerError> {
        if amount_micros < 0 {
            return Err(LedgerError::InvalidAmount("negative deposit".to_owned()));
        }
        let w = self.resolve_world(world);
        let name = self.name_of(uuid).unwrap_or_default();
        let new_bal = self
            .storage
            .deposit_tx_cb(uuid, &w, &name, amount_micros, note, |bal| {
                self.balances.insert(AccountKey::new(uuid, &w), bal);
                self.top_dirty.store(true, Ordering::Release);
            })
            .map_err(|e| match e {
                StorageTxError::Limit => LedgerError::LimitExceeded,
                StorageTxError::Insufficient => LedgerError::InsufficientFunds,
                StorageTxError::Db(msg) => LedgerError::Storage(msg),
            })?;
        Ok(new_bal)
    }

    /// Atomically withdraws `amount_micros` from `uuid` (guards against negative balances).
    pub fn withdraw_micros(
        &self,
        uuid: Uuid,
        world: &str,
        amount_micros: i128,
        note: &str,
    ) -> Result<i128, LedgerError> {
        if amount_micros < 0 {
            return Err(LedgerError::InvalidAmount("negative withdraw".to_owned()));
        }
        let w = self.resolve_world(world);
        let key = AccountKey::new(uuid, &w);
        if !self.balances.contains_key(&key) {
            return Err(LedgerError::NoAccount);
        }
        let new_bal = self
            .storage
            .withdraw_tx_cb(uuid, &w, amount_micros, note, |bal| {
                self.balances.insert(key, bal);
                self.top_dirty.store(true, Ordering::Release);
            })
            .map_err(|e| match e {
                StorageTxError::Insufficient => LedgerError::InsufficientFunds,
                StorageTxError::Limit => LedgerError::LimitExceeded,
                StorageTxError::Db(msg) => LedgerError::Storage(msg),
            })?;
        Ok(new_bal)
    }

    /// Atomically transfers `amount_micros` from `from` to `to` in a single SQLite
    /// transaction with rollback safety. Returns `(from_new_bal, to_new_bal)`.
    pub fn transfer_micros(
        &self,
        from: Uuid,
        to: Uuid,
        world: &str,
        amount_micros: i128,
        note: &str,
    ) -> Result<(i128, i128), LedgerError> {
        if amount_micros < 0 {
            return Err(LedgerError::InvalidAmount("negative transfer".to_owned()));
        }
        let w = self.resolve_world(world);
        if from.to_u128() == to.to_u128() {
            let bal = self
                .balance_micros(from, &w)
                .ok_or(LedgerError::NoAccount)?;
            if bal < amount_micros {
                return Err(LedgerError::InsufficientFunds);
            }
            return Ok((bal, bal));
        }
        let from_key = AccountKey::new(from, &w);
        if !self.balances.contains_key(&from_key) {
            return Err(LedgerError::NoAccount);
        }
        let to_name = self.name_of(to).unwrap_or_default();
        let (from_bal, to_bal) = self
            .storage
            .transfer_tx_cb(from, to, &w, &to_name, amount_micros, note, |fb, tb| {
                self.balances.insert(from_key, fb);
                self.balances.insert(AccountKey::new(to, &w), tb);
                self.top_dirty.store(true, Ordering::Release);
            })
            .map_err(|e| match e {
                StorageTxError::Insufficient => LedgerError::InsufficientFunds,
                StorageTxError::Limit => LedgerError::LimitExceeded,
                StorageTxError::Db(msg) => LedgerError::Storage(msg),
            })?;
        Ok((from_bal, to_bal))
    }

    /// Atomically transfers `gross_micros` from `from` to `to` applying tiered `pay_tax` rules
    /// when enabled and `!exempt`. Returns `(from_new_bal, to_new_bal, fee_micros)`.
    /// If `tax_cfg.sink_account` is non-empty and differs from `from`, the fee is credited there;
    /// otherwise the fee is burned (anti-inflation sink).
    #[allow(clippy::too_many_arguments)]
    pub fn transfer_with_tax_micros(
        &self,
        from: Uuid,
        to: Uuid,
        world: &str,
        gross_micros: i128,
        tax_cfg: &crate::config::PayTaxConfig,
        exempt: bool,
        note: &str,
    ) -> Result<(i128, i128, i128), LedgerError> {
        if !tax_cfg.enabled || exempt || gross_micros <= 0 || from.to_u128() == to.to_u128() {
            let (f, t) = self.transfer_micros(from, to, world, gross_micros, note)?;
            return Ok((f, t, 0));
        }
        let (net_micros, fee_micros) = crate::config::compute_tax_micros(gross_micros, tax_cfg);
        if fee_micros <= 0 {
            let (f, t) = self.transfer_micros(from, to, world, gross_micros, note)?;
            return Ok((f, t, 0));
        }
        let w = self.resolve_world(world);
        let from_key = AccountKey::new(from, &w);
        if !self.balances.contains_key(&from_key) {
            return Err(LedgerError::NoAccount);
        }
        let to_name = self.name_of(to).unwrap_or_default();
        let sink = tax_cfg.sink_account.trim();
        let (from_bal, to_bal, _) = self
            .storage
            .transfer_with_tax_tx_cb(
                from,
                to,
                &w,
                &to_name,
                gross_micros,
                net_micros,
                fee_micros,
                sink,
                note,
                |fb, tb, sink_upd| {
                    self.balances.insert(from_key, fb);
                    self.balances.insert(AccountKey::new(to, &w), tb);
                    if let Some((su, sb)) = sink_upd {
                        self.balances.insert(AccountKey::new(su, &w), sb);
                        if !sink.is_empty() {
                            self.names.insert(su.to_u128(), sink.to_owned());
                            self.name_to_uuid
                                .insert(sink.to_ascii_lowercase(), su.to_u128());
                        }
                    }
                    self.top_dirty.store(true, Ordering::Release);
                },
            )
            .map_err(|e| match e {
                StorageTxError::Insufficient => LedgerError::InsufficientFunds,
                StorageTxError::Limit => LedgerError::LimitExceeded,
                StorageTxError::Db(msg) => LedgerError::Storage(msg),
            })?;
        Ok((from_bal, to_bal, fee_micros))
    }

    /// Returns the sorted global leaderboard snapshot (recomputed lazily when dirty).
    pub fn top_snapshot(&self) -> Vec<TopEntry> {
        if !self.top_dirty.load(Ordering::Acquire) {
            return self.top_cache.read().clone();
        }
        let mut entries: Vec<TopEntry> = self
            .balances
            .iter()
            .filter(|kv| kv.key().world.is_empty())
            .map(|kv| {
                let uuid_val = kv.key().uuid;
                let name = self
                    .names
                    .get(&uuid_val)
                    .map(|n| n.value().clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "Player".to_owned());
                TopEntry {
                    uuid: Uuid::from_u128(uuid_val),
                    name,
                    balance_micros: *kv.value(),
                }
            })
            .collect();
        entries.sort_by(|a, b| {
            b.balance_micros
                .cmp(&a.balance_micros)
                .then_with(|| a.name.cmp(&b.name))
        });
        let mut cache = self.top_cache.write();
        *cache = entries.clone();
        self.top_dirty.store(false, Ordering::Release);
        entries
    }

    /// Returns the number of cached accounts.
    pub fn account_count(&self) -> usize {
        self.balances.len()
    }

    /// Returns total balance checksum across all global accounts in exact micro-units.
    pub fn total_global_micros(&self) -> i128 {
        self.balances
            .iter()
            .filter(|kv| kv.key().world.is_empty())
            .map(|kv| *kv.value())
            .fold(0i128, i128::saturating_add)
    }

    /// Formats micro-units according to the active currency config.
    pub fn format_amount(&self, micros: i128) -> String {
        format_currency_micros(micros, &self.config.read().currency)
    }

    /// Reference to the underlying config lock.
    pub fn config(&self) -> &Arc<RwLock<VaultConfig>> {
        &self.config
    }

    /// Reference to the underlying storage.
    pub fn storage(&self) -> &Arc<VaultStorage> {
        &self.storage
    }
}

/// Internal storage transaction failure reason.
#[derive(Debug)]
pub enum StorageTxError {
    /// Balance would drop below zero.
    Insufficient,
    /// `i128` overflow.
    Limit,
    /// SQLite error string.
    Db(String),
}

/// `soulshale.services::ECONOMY` adapter wrapping [`Ledger`].
#[derive(Debug)]
pub struct VaultEconomyProvider {
    ledger: Arc<Ledger>,
}

impl VaultEconomyProvider {
    /// Creates a new economy provider backed by `ledger`.
    pub fn new(ledger: Arc<Ledger>) -> Self {
        Self { ledger }
    }
}

impl EconomyProvider for VaultEconomyProvider {
    fn name(&self) -> String {
        "VaultCore".to_owned()
    }

    fn fractional_digits(&self) -> i32 {
        2
    }

    fn currency_name(&self, _currency: &str, plural: bool) -> String {
        let cfg = self.ledger.config().read();
        if plural {
            cfg.currency.plural.clone()
        } else {
            cfg.currency.singular.clone()
        }
    }

    fn format(&self, _currency: &str, amount: f64) -> String {
        match f64_to_micros(amount) {
            Ok(micros) => self.ledger.format_amount(micros),
            Err(_) => format!("{amount:.2}"),
        }
    }

    fn has_account(&self, account: Uuid) -> bool {
        self.ledger.has_account(account, "")
    }

    fn create_account(&self, account: Uuid) -> soulshale_plugin::Result<()> {
        self.ledger
            .create_account(account, "", "")
            .map_err(|e| Error::msg(e.to_string()))
    }

    fn balance(&self, account: Uuid, _currency: &str) -> soulshale_plugin::Result<f64> {
        self.ledger
            .balance_micros(account, "")
            .map(micros_to_f64)
            .ok_or_else(|| Error::new(ErrorCode::NotFound, "account does not exist"))
    }

    fn deposit(
        &self,
        account: Uuid,
        _currency: &str,
        amount: f64,
    ) -> soulshale_plugin::Result<Outcome> {
        let micros = match f64_to_micros(amount) {
            Ok(m) => m,
            Err(LedgerError::LimitExceeded) => {
                return Ok(Outcome::refused(
                    Refusal::Limit,
                    self.ledger.balance_micros(account, "").map(micros_to_f64),
                ));
            }
            Err(_) => {
                return Ok(Outcome::refused(
                    Refusal::InvalidAmount,
                    self.ledger.balance_micros(account, "").map(micros_to_f64),
                ));
            }
        };
        match self.ledger.deposit_micros(account, "", micros, "service:deposit") {
            Ok(new_bal) => Ok(Outcome::done(micros_to_f64(new_bal))),
            Err(LedgerError::LimitExceeded) => Ok(Outcome::refused(
                Refusal::Limit,
                self.ledger.balance_micros(account, "").map(micros_to_f64),
            )),
            Err(LedgerError::InvalidAmount(_)) => Ok(Outcome::refused(
                Refusal::InvalidAmount,
                self.ledger.balance_micros(account, "").map(micros_to_f64),
            )),
            Err(_) => Ok(Outcome::refused(Refusal::Failed, None)),
        }
    }

    fn withdraw(
        &self,
        account: Uuid,
        _currency: &str,
        amount: f64,
    ) -> soulshale_plugin::Result<Outcome> {
        let micros = match f64_to_micros(amount) {
            Ok(m) => m,
            Err(_) => {
                return Ok(Outcome::refused(
                    Refusal::InvalidAmount,
                    self.ledger.balance_micros(account, "").map(micros_to_f64),
                ));
            }
        };
        match self.ledger.withdraw_micros(account, "", micros, "service:withdraw") {
            Ok(new_bal) => Ok(Outcome::done(micros_to_f64(new_bal))),
            Err(LedgerError::NoAccount) => Ok(Outcome::refused(Refusal::NoAccount, Some(0.0))),
            Err(LedgerError::InsufficientFunds) => Ok(Outcome::refused(
                Refusal::InsufficientFunds,
                self.ledger.balance_micros(account, "").map(micros_to_f64),
            )),
            Err(LedgerError::InvalidAmount(_)) => Ok(Outcome::refused(
                Refusal::InvalidAmount,
                self.ledger.balance_micros(account, "").map(micros_to_f64),
            )),
            Err(_) => Ok(Outcome::refused(Refusal::Failed, None)),
        }
    }

    fn transfer(
        &self,
        from: Uuid,
        to: Uuid,
        _currency: &str,
        amount: f64,
    ) -> Option<soulshale_plugin::Result<Outcome>> {
        let micros = match f64_to_micros(amount) {
            Ok(m) => m,
            Err(_) => {
                return Some(Ok(Outcome::refused(
                    Refusal::InvalidAmount,
                    self.ledger.balance_micros(from, "").map(micros_to_f64),
                )));
            }
        };
        let res = match self
            .ledger
            .transfer_micros(from, to, "", micros, "service:transfer")
        {
            Ok((from_bal, _)) => Outcome::done(micros_to_f64(from_bal)),
            Err(LedgerError::NoAccount) => Outcome::refused(Refusal::NoAccount, Some(0.0)),
            Err(LedgerError::InsufficientFunds) => Outcome::refused(
                Refusal::InsufficientFunds,
                self.ledger.balance_micros(from, "").map(micros_to_f64),
            ),
            Err(LedgerError::LimitExceeded) => Outcome::refused(
                Refusal::Limit,
                self.ledger.balance_micros(from, "").map(micros_to_f64),
            ),
            Err(LedgerError::InvalidAmount(_)) => Outcome::refused(
                Refusal::InvalidAmount,
                self.ledger.balance_micros(from, "").map(micros_to_f64),
            ),
            Err(_) => Outcome::refused(Refusal::Failed, None),
        };
        Some(Ok(res))
    }
}
