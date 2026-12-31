//! Idempotent importer for legacy `Vault/balances.yml` and `Vault/loans.yml`
//! with `--dry-run` support and SHA-256 + exact `i128` balance checksum parity reporting.

use std::fs;
use std::path::Path;

use chrono::Utc;
use serde_yaml::Value as YamlValue;
use sha2::{Digest, Sha256};
use soulshale_plugin::abi::Uuid;

use crate::ledger::{Ledger, parse_unsigned_decimal_to_micros};
use crate::storage::VaultStorage;

/// Parsed account entry from `Vault/balances.yml`.
#[derive(Clone, Debug)]
pub struct ImportedAccount {
    /// Player UUID.
    pub uuid: Uuid,
    /// Optional world namespace (`""` for global).
    pub world: String,
    /// Optional cached player name.
    pub name: String,
    /// Exact balance in micro-units (`10^-4`).
    pub balance_micros: i128,
}

impl PartialEq for ImportedAccount {
    fn eq(&self, other: &Self) -> bool {
        self.uuid.to_u128() == other.uuid.to_u128()
            && self.world == other.world
            && self.name == other.name
            && self.balance_micros == other.balance_micros
    }
}

impl Eq for ImportedAccount {}

/// Parsed loan entry from `Vault/loans.yml`.
#[derive(Clone, Debug)]
pub struct ImportedLoan {
    /// Borrower UUID.
    pub borrower_uuid: Uuid,
    /// Borrower display name.
    pub borrower_name: String,
    /// Original principal in micro-units (`10^-4`).
    pub principal_micros: i128,
    /// Remaining balance owed in micro-units (`10^-4`).
    pub remaining_micros: i128,
    /// Installment amount in micro-units (`10^-4`).
    pub installment_micros: i128,
    /// Interval between installments in seconds.
    pub interval_seconds: i64,
    /// Next charge epoch seconds.
    pub next_charge_at: i64,
    /// Missed payments count.
    pub missed_payments: u32,
    /// Max missed payments before default.
    pub max_missed_payments: u32,
    /// Loan status (`"ACTIVE"`, `"PAID"`, `"DEFAULTED"`, `"CANCELLED"`).
    pub status: String,
}

impl PartialEq for ImportedLoan {
    fn eq(&self, other: &Self) -> bool {
        self.borrower_uuid.to_u128() == other.borrower_uuid.to_u128()
            && self.borrower_name == other.borrower_name
            && self.principal_micros == other.principal_micros
            && self.remaining_micros == other.remaining_micros
            && self.installment_micros == other.installment_micros
            && self.interval_seconds == other.interval_seconds
            && self.next_charge_at == other.next_charge_at
            && self.missed_payments == other.missed_payments
            && self.max_missed_payments == other.max_missed_payments
            && self.status == other.status
    }
}

impl Eq for ImportedLoan {}

/// Parity report produced by [`import_vault_dir`] (for both `--dry-run` and live import).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportReport {
    /// Whether this run was a dry-run (no database writes).
    pub dry_run: bool,
    /// Number of accounts parsed from `balances.yml`.
    pub accounts_parsed: usize,
    /// Number of accounts written into SQLite (0 on dry-run).
    pub accounts_imported: usize,
    /// Exact sum of all parsed balances in micro-units (`10^-4`).
    pub total_balance_micros: i128,
    /// Canonical SHA-256 hex digest over sorted `(uuid, world, balance_micros)`.
    pub checksum_sha256: String,
    /// Number of loans parsed from `loans.yml`.
    pub loans_parsed: usize,
    /// Number of loans inserted into SQLite (0 on dry-run).
    pub loans_imported: usize,
    /// Warnings for skipped malformed entries.
    pub warnings: Vec<String>,
}

/// Parses a YAML scalar (integer, float, scientific notation, or string) into exact
/// `i128` micro-units (`10^-4`).
pub fn yaml_value_to_micros(value: &YamlValue) -> Result<i128, String> {
    match value {
        YamlValue::Number(n) => {
            let s = n.to_string();
            let unsigned = s.strip_prefix('-').map_or(s.as_str(), |_| "");
            if unsigned.is_empty() {
                return Err(format!("negative balance rejected: {s}"));
            }
            parse_unsigned_decimal_to_micros(unsigned).map_err(|e| e.to_string())
        }
        YamlValue::String(s) => {
            let cleaned = s.trim().replace([',', '_'], "");
            if cleaned.starts_with('-') {
                return Err(format!("negative balance rejected: {cleaned}"));
            }
            parse_unsigned_decimal_to_micros(&cleaned).map_err(|e| e.to_string())
        }
        other => Err(format!("unsupported balance YAML value: {other:?}")),
    }
}

fn parse_uuid(s: &str) -> Result<Uuid, String> {
    let parsed = uuid::Uuid::parse_str(s.trim()).map_err(|e| format!("bad uuid '{s}': {e}"))?;
    Ok(Uuid::from_u128(parsed.as_u128()))
}

/// Parses `Vault/balances.yml` contents into `(accounts, warnings)`.
///
/// Supports:
/// - flat `uuid: amount` (including scientific notation like `9.43E8`)
/// - nested `balances: { uuid: amount }`
/// - nested `accounts: { uuid: { balance: amount, name: ... } }`
/// - per-world maps `worlds: { world_name: { uuid: amount } }`
pub fn parse_balances_yaml(raw: &str) -> Result<(Vec<ImportedAccount>, Vec<String>), String> {
    if raw.trim().is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let doc: YamlValue =
        serde_yaml::from_str(raw).map_err(|e| format!("balances.yml parse error: {e}"))?;
    let mut accounts = Vec::new();
    let mut warnings = Vec::new();

    let Some(root) = doc.as_mapping() else {
        if doc.is_null() {
            return Ok((accounts, warnings));
        }
        return Err("balances.yml root must be a YAML mapping".to_owned());
    };

    for (k, v) in root {
        let Some(key_str) = k.as_str() else {
            warnings.push(format!("skipped non-string key: {k:?}"));
            continue;
        };
        if key_str.eq_ignore_ascii_case("balances")
            || key_str.eq_ignore_ascii_case("accounts")
        {
            if let Some(sub) = v.as_mapping() {
                parse_account_map(sub, "", &mut accounts, &mut warnings);
            }
            continue;
        }
        if key_str.eq_ignore_ascii_case("worlds") || key_str.eq_ignore_ascii_case("world_balances")
        {
            if let Some(worlds) = v.as_mapping() {
                for (wk, wv) in worlds {
                    if let (Some(wname), Some(sub)) = (wk.as_str(), wv.as_mapping()) {
                        parse_account_map(
                            sub,
                            &wname.to_ascii_lowercase(),
                            &mut accounts,
                            &mut warnings,
                        );
                    }
                }
            }
            continue;
        }
        parse_single_account_entry(key_str, v, "", &mut accounts, &mut warnings);
    }

    Ok((accounts, warnings))
}

fn parse_account_map(
    map: &serde_yaml::Mapping,
    world: &str,
    accounts: &mut Vec<ImportedAccount>,
    warnings: &mut Vec<String>,
) {
    for (k, v) in map {
        if let Some(key_str) = k.as_str() {
            parse_single_account_entry(key_str, v, world, accounts, warnings);
        } else {
            warnings.push(format!("skipped non-string account key in world '{world}': {k:?}"));
        }
    }
}

fn parse_single_account_entry(
    uuid_str: &str,
    value: &YamlValue,
    world: &str,
    accounts: &mut Vec<ImportedAccount>,
    warnings: &mut Vec<String>,
) {
    let uuid = match parse_uuid(uuid_str) {
        Ok(u) => u,
        Err(e) => {
            warnings.push(format!("skipped account '{uuid_str}': {e}"));
            return;
        }
    };
    if let Some(obj) = value.as_mapping() {
        let name = obj
            .get(YamlValue::String("name".to_owned()))
            .and_then(YamlValue::as_str)
            .unwrap_or("")
            .to_owned();
        let bal_val = obj
            .get(YamlValue::String("balance".to_owned()))
            .or_else(|| obj.get(YamlValue::String("amount".to_owned())));
        match bal_val.map(yaml_value_to_micros) {
            Some(Ok(balance_micros)) => accounts.push(ImportedAccount {
                uuid,
                world: world.to_owned(),
                name,
                balance_micros,
            }),
            Some(Err(e)) => warnings.push(format!("skipped account '{uuid_str}': {e}")),
            None => warnings.push(format!("skipped account '{uuid_str}': missing balance field")),
        }
    } else {
        match yaml_value_to_micros(value) {
            Ok(balance_micros) => accounts.push(ImportedAccount {
                uuid,
                world: world.to_owned(),
                name: String::new(),
                balance_micros,
            }),
            Err(e) => warnings.push(format!("skipped account '{uuid_str}': {e}")),
        }
    }
}

/// Parses `Vault/loans.yml` contents into `(loans, warnings)`.
pub fn parse_loans_yaml(raw: &str) -> Result<(Vec<ImportedLoan>, Vec<String>), String> {
    if raw.trim().is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let doc: YamlValue =
        serde_yaml::from_str(raw).map_err(|e| format!("loans.yml parse error: {e}"))?;
    let mut loans = Vec::new();
    let mut warnings = Vec::new();

    if doc.is_null() {
        return Ok((loans, warnings));
    }

    let entries: Vec<(Option<String>, &YamlValue)> = match &doc {
        YamlValue::Mapping(root) => {
            if let Some(inner) = root.get(YamlValue::String("loans".to_owned())) {
                match inner {
                    YamlValue::Mapping(m) => m
                        .iter()
                        .map(|(k, v)| (k.as_str().map(str::to_owned), v))
                        .collect(),
                    YamlValue::Sequence(seq) => seq.iter().map(|v| (None, v)).collect(),
                    YamlValue::Null => Vec::new(),
                    _ => Vec::new(),
                }
            } else {
                root.iter()
                    .map(|(k, v)| (k.as_str().map(str::to_owned), v))
                    .collect()
            }
        }
        YamlValue::Sequence(seq) => seq.iter().map(|v| (None, v)).collect(),
        _ => return Err("loans.yml root must be a YAML mapping or list".to_owned()),
    };

    for (key_hint, val) in entries {
        let Some(map) = val.as_mapping() else {
            warnings.push(format!("skipped non-mapping loan entry: {val:?}"));
            continue;
        };
        let get_str = |keys: &[&str]| -> Option<String> {
            for k in keys {
                if let Some(v) = map.get(YamlValue::String((*k).to_owned())) {
                    if let Some(s) = v.as_str() {
                        return Some(s.to_owned());
                    }
                    if let Some(n) = v.as_i64() {
                        return Some(n.to_string());
                    }
                }
            }
            None
        };
        let get_micros = |keys: &[&str]| -> Option<Result<i128, String>> {
            for k in keys {
                if let Some(v) = map.get(YamlValue::String((*k).to_owned())) {
                    return Some(yaml_value_to_micros(v));
                }
            }
            None
        };
        let get_i64 = |keys: &[&str]| -> Option<i64> {
            for k in keys {
                if let Some(v) = map.get(YamlValue::String((*k).to_owned())) {
                    if let Some(n) = v.as_i64() {
                        return Some(n);
                    }
                    if let Some(s) = v.as_str()
                        && let Ok(n) = s.trim().parse::<i64>()
                    {
                        return Some(n);
                    }
                }
            }
            None
        };

        let uuid_str = get_str(&["borrower_uuid", "borrower", "uuid", "player_uuid", "owner"])
            .or(key_hint.clone());
        let Some(uuid_str) = uuid_str else {
            warnings.push("skipped loan entry without borrower UUID".to_owned());
            continue;
        };
        let borrower_uuid = match parse_uuid(&uuid_str) {
            Ok(u) => u,
            Err(e) => {
                warnings.push(format!("skipped loan '{uuid_str}': {e}"));
                continue;
            }
        };
        let principal_micros = match get_micros(&["principal", "amount", "total"]) {
            Some(Ok(m)) => m,
            Some(Err(e)) => {
                warnings.push(format!("skipped loan '{uuid_str}': bad principal: {e}"));
                continue;
            }
            None => {
                warnings.push(format!("skipped loan '{uuid_str}': missing principal"));
                continue;
            }
        };
        let remaining_micros = match get_micros(&["remaining", "balance_left", "owed"]) {
            Some(Ok(m)) => m,
            _ => principal_micros,
        };
        let installment_micros = match get_micros(&["installment", "installment_amount"]) {
            Some(Ok(m)) if m > 0 => m,
            _ => remaining_micros.max(1),
        };
        let interval_seconds = get_i64(&["interval_seconds", "intervalSeconds"])
            .or_else(|| get_i64(&["interval_ms", "intervalMs"]).map(|ms| ms / 1000))
            .or_else(|| {
                get_i64(&["interval_hours", "intervalHours"]).map(|h| h.saturating_mul(3600))
            })
            .unwrap_or(86_400)
            .max(60);
        let raw_next =
            get_i64(&["next_charge_at", "nextChargeAt", "next_charge", "next_charge_at_ms", "nextChargeAtMs"])
                .unwrap_or_else(|| Utc::now().timestamp() + interval_seconds);
        // Convert millisecond epoch timestamps if encountered (Java System.currentTimeMillis).
        let next_charge_at = if raw_next > 10_000_000_000 {
            raw_next / 1000
        } else {
            raw_next
        };
        let missed_payments = get_i64(&["missed_payments", "missed", "missedPayments"])
            .and_then(|v| u32::try_from(v.max(0)).ok())
            .unwrap_or(0);
        let max_missed_payments = get_i64(&["max_missed_payments", "max_missed", "maxMissed"])
            .and_then(|v| u32::try_from(v.max(1)).ok())
            .unwrap_or(3);
        let status = get_str(&["status", "state"])
            .unwrap_or_else(|| "ACTIVE".to_owned())
            .to_ascii_uppercase();
        let borrower_name =
            get_str(&["borrower_name", "name", "player_name"]).unwrap_or_default();

        loans.push(ImportedLoan {
            borrower_uuid,
            borrower_name,
            principal_micros,
            remaining_micros,
            installment_micros,
            interval_seconds,
            next_charge_at,
            missed_payments,
            max_missed_payments,
            status,
        });
    }

    Ok((loans, warnings))
}

/// Computes canonical SHA-256 hex digest and exact total micro-unit sum over `accounts`.
pub fn compute_accounts_checksum(accounts: &[ImportedAccount]) -> (i128, String) {
    let mut sorted: Vec<&ImportedAccount> = accounts.iter().collect();
    sorted.sort_by(|a, b| {
        a.uuid
            .to_u128()
            .cmp(&b.uuid.to_u128())
            .then_with(|| a.world.cmp(&b.world))
    });
    let mut hasher = Sha256::new();
    let mut total: i128 = 0;
    for acc in sorted {
        total = total.saturating_add(acc.balance_micros);
        let line = format!(
            "{:032x}|{}|{}\n",
            acc.uuid.to_u128(),
            acc.world,
            acc.balance_micros
        );
        hasher.update(line.as_bytes());
    }
    let digest = hex::encode(hasher.finalize());
    (total, digest)
}

/// Runs the idempotent Vault -> `vaultcore.db` importer on `vault_dir`.
///
/// When `dry_run` is `true`, no database writes are performed and the full checksum parity
/// report is returned. When `dry_run` is `false`, balances are upserted idempotently
/// (exact replacement per `(uuid, world)`) and loans are inserted only if no matching
/// `(borrower_uuid, principal, status, next_charge_at)` row exists.
pub fn import_vault_dir(
    vault_dir: &Path,
    storage: &VaultStorage,
    ledger: &Ledger,
    dry_run: bool,
) -> Result<ImportReport, String> {
    let balances_path = vault_dir.join("balances.yml");
    let loans_path = vault_dir.join("loans.yml");

    let mut warnings = Vec::new();
    let accounts = if balances_path.is_file() {
        let raw = fs::read_to_string(&balances_path)
            .map_err(|e| format!("failed to read {}: {e}", balances_path.display()))?;
        let (parsed, w) = parse_balances_yaml(&raw)?;
        warnings.extend(w);
        parsed
    } else {
        Vec::new()
    };

    let loans = if loans_path.is_file() {
        let raw = fs::read_to_string(&loans_path)
            .map_err(|e| format!("failed to read {}: {e}", loans_path.display()))?;
        let (parsed, w) = parse_loans_yaml(&raw)?;
        warnings.extend(w);
        parsed
    } else {
        Vec::new()
    };

    let (total_balance_micros, checksum_sha256) = compute_accounts_checksum(&accounts);
    let mut accounts_imported = 0usize;
    let mut loans_imported = 0usize;

    if !dry_run {
        storage.with_conn_lock(|conn| -> Result<(), String> {
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            let now = chrono::Utc::now().timestamp();
            for acc in &accounts {
                let u_str = uuid::Uuid::from_u128(acc.uuid.to_u128()).hyphenated().to_string();
                tx.execute(
                    "INSERT INTO accounts (uuid, world, name, balance_micros, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(uuid, world) DO UPDATE SET
                        name = CASE WHEN excluded.name != '' THEN excluded.name ELSE accounts.name END,
                        balance_micros = excluded.balance_micros,
                        updated_at = excluded.updated_at",
                    rusqlite::params![&u_str, &acc.world, &acc.name, acc.balance_micros.to_string(), now],
                )
                .map_err(|e| e.to_string())?;
                accounts_imported += 1;
            }
            let existing_loans: Vec<(String, String, i64, String)> = {
                let mut stmt = tx
                    .prepare("SELECT borrower_uuid, principal_micros, next_charge_at, status FROM loans")
                    .map_err(|e| e.to_string())?;
                stmt
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                    .map_err(|e| e.to_string())?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| e.to_string())?
            };
            for loan in &loans {
                let b_str = uuid::Uuid::from_u128(loan.borrower_uuid.to_u128()).hyphenated().to_string();
                let p_str = loan.principal_micros.to_string();
                let duplicate = existing_loans.iter().any(|(bu, pm, nc, st)| {
                    bu == &b_str && pm == &p_str && *nc == loan.next_charge_at && st == &loan.status
                });
                if !duplicate {
                    tx.execute(
                        "INSERT INTO loans (borrower_uuid, borrower_name, principal_micros, remaining_micros, installment_micros, interval_seconds, next_charge_at, missed_payments, max_missed_payments, status, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
                        rusqlite::params![
                            &b_str,
                            &loan.borrower_name,
                            &p_str,
                            loan.remaining_micros.to_string(),
                            loan.installment_micros.to_string(),
                            loan.interval_seconds,
                            loan.next_charge_at,
                            i64::from(loan.missed_payments),
                            i64::from(loan.max_missed_payments),
                            &loan.status,
                            now,
                        ],
                    )
                    .map_err(|e| e.to_string())?;
                    loans_imported += 1;
                }
            }
            for (k, v) in [
                ("last_import_checksum", checksum_sha256.as_str()),
                ("last_import_total_micros", &total_balance_micros.to_string()),
                ("last_import_accounts", &accounts_imported.to_string()),
            ] {
                tx.execute(
                    "INSERT INTO meta (key, value) VALUES (?1, ?2)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    rusqlite::params![k, v],
                )
                .map_err(|e| e.to_string())?;
            }
            tx.commit().map_err(|e| e.to_string())
        })?;
        ledger.reload_cache()?;
    }

    Ok(ImportReport {
        dry_run,
        accounts_parsed: accounts.len(),
        accounts_imported,
        total_balance_micros,
        checksum_sha256,
        loans_parsed: loans.len(),
        loans_imported,
        warnings,
    })
}
