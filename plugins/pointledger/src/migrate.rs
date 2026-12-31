//! `storage.yml` export/import and direct read-only `playerpoints.db` migration with checksum parity.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{LedgerResult, PointLedgerError};
use crate::storage::{PointsStorage, open_read_only, total_points_conn, verify_schema};

/// Result summary for export, import, legacy import, or direct DB migration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MigrationReport {
    pub account_count: usize,
    pub username_count: usize,
    pub total_points: i128,
    pub dry_run: bool,
}

/// 1:1 `PlayerPoints` `storage.yml` YAML schema.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StorageYml {
    #[serde(rename = "Points", alias = "points", default)]
    pub points: BTreeMap<String, i64>,
    #[serde(rename = "UUIDs", alias = "uuids", default)]
    pub uuids: BTreeMap<String, String>,
}

/// Exports all accounts and cached usernames from `storage` into `path` (`storage.yml` format).
pub fn export_storage_yml(storage: &PointsStorage, path: &Path) -> LedgerResult<MigrationReport> {
    let rows = storage.all_accounts()?;
    let mut doc = StorageYml::default();
    let mut total: i128 = 0;

    for (uuid, name_opt, points) in &rows {
        let key = uuid.to_string();
        doc.points.insert(key.clone(), *points);
        total += i128::from(*points);
        if let Some(name) = name_opt
            && !name.trim().is_empty()
        {
            doc.uuids.insert(key, name.clone());
        }
    }

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let yaml = serde_yaml::to_string(&doc)?;
    abi_support::write_atomic_str(path, &yaml)?;

    Ok(MigrationReport {
        account_count: doc.points.len(),
        username_count: doc.uuids.len(),
        total_points: total,
        dry_run: false,
    })
}

/// Imports `storage.yml` into `storage` atomically with exact `i128` total-points checksum parity.
/// When `dry_run` is `true`, validates every entry and computes the checksum without mutating the DB.
pub fn import_storage_yml(
    storage: &PointsStorage,
    path: &Path,
    dry_run: bool,
) -> LedgerResult<MigrationReport> {
    if !path.is_file() {
        return Err(PointLedgerError::BackupMissing(path.display().to_string()));
    }
    let raw = fs::read_to_string(path)?;
    import_storage_yml_str(storage, &raw, dry_run)
}

/// Parses and imports `storage.yml` content from a string slice.
pub fn import_storage_yml_str(
    storage: &PointsStorage,
    raw: &str,
    dry_run: bool,
) -> LedgerResult<MigrationReport> {
    let doc: StorageYml = serde_yaml::from_str(raw)?;
    let mut entries = Vec::with_capacity(doc.points.len());
    let mut total: i128 = 0;
    let mut username_count = 0usize;

    for (uuid_str, points) in &doc.points {
        let uuid = Uuid::parse_str(uuid_str.trim())
            .map_err(|_| PointLedgerError::InvalidUuid(uuid_str.clone()))?;
        if *points < 0 {
            return Err(PointLedgerError::NegativeAmount);
        }
        let name = doc
            .uuids
            .get(uuid_str)
            .or_else(|| doc.uuids.get(&uuid.to_string()))
            .filter(|n| !n.trim().is_empty())
            .cloned();
        if name.is_some() {
            username_count += 1;
        }
        total += i128::from(*points);
        entries.push((uuid, name, *points));
    }

    if !dry_run {
        let actual = storage.replace_all_atomic(&entries, total, "Imported from storage.yml")?;
        if actual != total {
            return Err(PointLedgerError::ChecksumMismatch {
                expected: total,
                actual,
            });
        }
    }

    Ok(MigrationReport {
        account_count: entries.len(),
        username_count,
        total_points: total,
        dry_run,
    })
}

/// Migrates directly from a `PlayerPoints` `playerpoints.db` file opened strictly **read-only**,
/// verifying the exact 4-table schema and `i128` total-points checksum parity.
pub fn migrate_sqlite_db(
    source_path: &Path,
    target: &PointsStorage,
    dry_run: bool,
) -> LedgerResult<MigrationReport> {
    if !source_path.is_file() {
        return Err(PointLedgerError::BackupMissing(
            source_path.display().to_string(),
        ));
    }

    let src = open_read_only(source_path)?;
    let _report = verify_schema(&src)?;
    let expected_total = total_points_conn(&src)?;

    let mut stmt = src.prepare(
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

    let mut entries = Vec::new();
    let mut username_count = 0usize;
    let mut collected_total: i128 = 0;

    for row in rows {
        let (uuid_s, name, points) = row?;
        let uuid = Uuid::parse_str(uuid_s.trim())
            .map_err(|_| PointLedgerError::InvalidUuid(uuid_s.clone()))?;
        if points < 0 {
            return Err(PointLedgerError::NegativeAmount);
        }
        if name.as_deref().is_some_and(|n| !n.trim().is_empty()) {
            username_count += 1;
        }
        collected_total += i128::from(points);
        entries.push((uuid, name, points));
    }

    if collected_total != expected_total {
        return Err(PointLedgerError::ChecksumMismatch {
            expected: expected_total,
            actual: collected_total,
        });
    }

    if !dry_run {
        let actual = target.replace_all_atomic(
            &entries,
            expected_total,
            &format!("Migrated from {}", source_path.display()),
        )?;
        if actual != expected_total {
            return Err(PointLedgerError::ChecksumMismatch {
                expected: expected_total,
                actual,
            });
        }
    }

    Ok(MigrationReport {
        account_count: entries.len(),
        username_count,
        total_points: expected_total,
        dry_run,
    })
}

/// Validates a `/points convert <plugin> [currency]` request.
///
/// Only explicit `playerpoints` self-conversion is built in; other external plugins are reported
/// cleanly as unsupported so admins know to export/import via `storage.yml` instead of losing data.
pub fn validate_converter(plugin_name: &str) -> LedgerResult<&'static str> {
    match plugin_name.trim().to_ascii_lowercase().as_str() {
        "playerpoints" => Ok("PlayerPoints"),
        other => Err(PointLedgerError::UnsupportedSource(other.to_owned())),
    }
}
