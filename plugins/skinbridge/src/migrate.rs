//! Direct importer for SkinsRestorer 15.x and legacy 14.x flat-file storage:
//! - `players/*.json`, `players/*.player`
//! - `skins/*.json`, `skins/*.playerskin`, `skins/*.customskin`, `skins/*.urlskin`,
//!   `skins/*.legacyskin`, `skins/*.skin`
//! - `cache/*.mojangcache`
//! - `cooldowns/*.json`, `cooldowns/*.cooldown`
//! - `recommendations.json`

use std::fs;
use std::path::Path;

use serde::Deserialize;

use crate::model::{
    PlayerSkinRecord, RecommendedSkin, SkinData, SkinType, SkinVariant, UuidCacheEntry,
    decode_texture_value, make_skin_key, normalize_uuid_str, now_epoch_secs, offline_player_uuid,
};
use crate::storage::{ImportBatch, SkinStorage};

/// Summary counts returned by [`import_from_skinsrestorer_dir`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    /// Player assignment files imported.
    pub players_imported: usize,
    /// Skin texture files imported.
    pub skins_imported: usize,
    /// Mojang UUID cache files imported.
    pub uuid_cache_imported: usize,
    /// Cooldown entries imported.
    pub cooldowns_imported: usize,
    /// Recommended skins loaded from `recommendations.json`.
    pub recommendations_loaded: usize,
    /// Files skipped due to parse/format errors.
    pub skipped: usize,
}

/// Computes a fast metadata-only fingerprint (file count, byte total, latest mtime) across
/// `players/`, `skins/`, `cache/`, and `cooldowns/` so unchanged directories skip re-import on boot.
pub fn compute_sr_dir_fingerprint(sr_dir: &Path) -> String {
    let mut count: u64 = 0;
    let mut total_bytes: u64 = 0;
    let mut max_mtime_secs: u64 = 0;
    for sub in ["players", "skins", "cache", "cooldowns"] {
        let dir = sr_dir.join(sub);
        if !dir.is_dir() {
            continue;
        }
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                if let Ok(meta) = entry.metadata()
                    && meta.is_file()
                {
                    count = count.saturating_add(1);
                    total_bytes = total_bytes.saturating_add(meta.len());
                    if let Ok(mtime) = meta.modified()
                        && let Ok(dur) = mtime.duration_since(std::time::UNIX_EPOCH)
                    {
                        max_mtime_secs = max_mtime_secs.max(dur.as_secs());
                    }
                }
            }
        }
    }
    format!("v2:{count}:{total_bytes}:{max_mtime_secs}")
}

/// Imports all recognized data files from a `SkinsRestorer` plugin directory into `storage`
/// inside a single SQLite write transaction (avoiding hundreds of per-file fsyncs on boot).
pub fn import_from_skinsrestorer_dir(
    sr_dir: &Path,
    storage: &SkinStorage,
    max_history: usize,
) -> Result<(ImportReport, Vec<RecommendedSkin>), String> {
    let mut report = ImportReport::default();
    if !sr_dir.is_dir() {
        return Ok((report, Vec::new()));
    }

    let batch = storage.begin_batch()?;

    // 1. players/
    let players_dir = sr_dir.join("players");
    if players_dir.is_dir()
        && let Ok(entries) = fs::read_dir(&players_dir)
    {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            match import_player_file(&path, &batch, max_history) {
                Ok(true) => report.players_imported += 1,
                Ok(false) => {}
                Err(_) => report.skipped += 1,
            }
        }
    }

    // 2. skins/
    let skins_dir = sr_dir.join("skins");
    if skins_dir.is_dir()
        && let Ok(entries) = fs::read_dir(&skins_dir)
    {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            match import_skin_file(&path, &batch) {
                Ok(true) => report.skins_imported += 1,
                Ok(false) => {}
                Err(_) => report.skipped += 1,
            }
        }
    }

    // 3. cache/*.mojangcache
    let cache_dir = sr_dir.join("cache");
    if cache_dir.is_dir()
        && let Ok(entries) = fs::read_dir(&cache_dir)
    {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            match import_mojang_cache_file(&path, &batch) {
                Ok(true) => report.uuid_cache_imported += 1,
                Ok(false) => {}
                Err(_) => report.skipped += 1,
            }
        }
    }

    // 4. cooldowns/
    let cooldowns_dir = sr_dir.join("cooldowns");
    if cooldowns_dir.is_dir()
        && let Ok(entries) = fs::read_dir(&cooldowns_dir)
    {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            match import_cooldown_file(&path, &batch) {
                Ok(n) => report.cooldowns_imported += n,
                Err(_) => report.skipped += 1,
            }
        }
    }

    batch.commit()?;

    // 5. recommendations.json
    let recs = load_recommendations(&sr_dir.join("recommendations.json")).unwrap_or_default();
    report.recommendations_loaded = recs.len();

    Ok((report, recs))
}

/// Loads `recommendations.json` from SkinsRestorer (if present).
pub fn load_recommendations(path: &Path) -> Result<Vec<RecommendedSkin>, String> {
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let text = fs::read_to_string(path)
        .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    let parsed: RawRecommendationsFile =
        serde_json::from_str(&text).map_err(|e| format!("invalid recommendations.json: {e}"))?;
    Ok(parsed
        .skins
        .into_iter()
        .filter(|s| !s.skin_id.is_empty() && !s.value.is_empty())
        .map(|s| RecommendedSkin {
            skin_name: s.skin_name,
            skin_id: s.skin_id,
            value: s.value,
            signature: s.signature,
        })
        .collect())
}

fn import_player_file(
    path: &Path,
    storage: &ImportBatch<'_>,
    max_history: usize,
) -> Result<bool, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext != "json" && ext != "player" {
        return Ok(false);
    }
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim();
    let content = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return Ok(false);
    }

    // JSON format (SkinsRestorer v15 `.player` or `.json`)
    if trimmed.starts_with('{') {
        let raw: RawPlayerFile = serde_json::from_str(trimmed).map_err(|e| e.to_string())?;
        let uuid = raw
            .unique_id
            .as_deref()
            .and_then(normalize_uuid_str)
            .or_else(|| normalize_uuid_str(stem))
            .ok_or_else(|| "missing player uuid".to_owned())?;

        if let Some(history) = raw.history {
            for h in history {
                if let Some(id) = h.skin_identifier {
                    let st = id
                        .skin_type
                        .as_deref()
                        .and_then(SkinType::parse)
                        .unwrap_or(SkinType::Player);
                    let sv = id.skin_variant.as_deref().and_then(SkinVariant::parse_opt);
                    let _ = storage.push_history(
                        &uuid,
                        st,
                        &id.identifier,
                        sv,
                        h.timestamp.unwrap_or_else(now_epoch_secs),
                        max_history,
                    );
                }
            }
        }

        if let Some(ident) = raw.skin_identifier {
            let st = ident
                .skin_type
                .as_deref()
                .and_then(SkinType::parse)
                .unwrap_or(SkinType::Player);
            let sv = ident
                .skin_variant
                .as_deref()
                .and_then(SkinVariant::parse_opt);
            let rec = PlayerSkinRecord {
                uuid,
                last_known_name: raw.last_known_name.unwrap_or_default(),
                skin_type: st,
                skin_identifier: ident.identifier,
                skin_variant: sv,
                updated_at: now_epoch_secs(),
            };
            storage.set_player_skin(&rec)?;
            return Ok(true);
        }
        return Ok(false);
    }

    // Legacy v14 `.player` plain-text format: single line containing the assigned skin name.
    let first_line = trimmed.lines().next().unwrap_or("").trim();
    if first_line.is_empty() {
        return Ok(false);
    }
    let (uuid, name) = if let Some(u) = normalize_uuid_str(stem) {
        (u, String::new())
    } else {
        // Exact Minecraft OfflinePlayer:<name> UUID v3 fallback for name-keyed legacy `.player` files
        (offline_player_uuid(stem), stem.to_owned())
    };
    let rec = PlayerSkinRecord {
        uuid,
        last_known_name: name,
        skin_type: SkinType::Player,
        skin_identifier: first_line.to_owned(),
        skin_variant: None,
        updated_at: now_epoch_secs(),
    };
    storage.set_player_skin(&rec)?;
    Ok(true)
}

fn import_skin_file(path: &Path, storage: &ImportBatch<'_>) -> Result<bool, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let default_kind = match ext.as_str() {
        "playerskin" => SkinType::Player,
        "customskin" => SkinType::Custom,
        "urlskin" => SkinType::Url,
        "legacyskin" | "skin" => SkinType::Legacy,
        "json" => SkinType::Custom,
        _ => return Ok(false),
    };
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim();
    let content = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return Ok(false);
    }

    if trimmed.starts_with('{') {
        let raw: RawSkinFile = serde_json::from_str(trimmed).map_err(|e| e.to_string())?;
        if raw.value.is_empty() {
            return Ok(false);
        }
        let decoded = decode_texture_value(&raw.value);
        let variant = raw
            .skin_variant
            .as_deref()
            .and_then(SkinVariant::parse_opt)
            .or_else(|| decoded.as_ref().map(|d| d.variant));

        let (kind, display_name) = if let Some(url) = raw.url.filter(|u| !u.is_empty()) {
            (SkinType::Url, url)
        } else if let Some(name) = raw.skin_name.filter(|n| !n.is_empty()) {
            (
                if default_kind == SkinType::Player {
                    SkinType::Custom
                } else {
                    default_kind
                },
                name,
            )
        } else if let Some(name) = raw.last_known_name.filter(|n| !n.is_empty()) {
            (SkinType::Player, name)
        } else if let Some(pname) = decoded.as_ref().and_then(|d| d.profile_name.clone()) {
            (default_kind, pname)
        } else {
            (default_kind, stem.to_owned())
        };

        let ts = normalize_timestamp_secs(raw.timestamp);
        let skin = SkinData {
            skin_key: make_skin_key(kind, &display_name, variant),
            skin_type: kind,
            display_name: display_name.clone(),
            variant,
            value: raw.value,
            signature: raw.signature.unwrap_or_default(),
            fetched_at: ts,
        };
        storage.upsert_skin(&skin)?;

        // Also seed uuid_cache if this `.playerskin` has both `uniqueId` and `lastKnownName`.
        if let (Some(u_raw), Some(pname)) = (raw.unique_id.as_deref(), Some(display_name.as_str()))
            && kind == SkinType::Player
            && let Some(u) = normalize_uuid_str(u_raw)
        {
            let _ = storage.upsert_uuid_cache(&UuidCacheEntry {
                name_lower: pname.to_ascii_lowercase(),
                uuid: u,
                canonical_name: pname.to_owned(),
                fetched_at: ts,
            });
        }
        return Ok(true);
    }

    // Legacy v14 `.skin` 3-line format:
    // line 1: base64 value
    // line 2: base64 signature
    // line 3: timestamp (millis or secs)
    let lines: Vec<&str> = trimmed.lines().map(str::trim).collect();
    if lines.len() < 2 || lines[0].is_empty() {
        return Ok(false);
    }
    let value = lines[0].to_owned();
    let signature = lines[1].to_owned();
    let ts_raw = lines.get(2).and_then(|s| s.parse::<i64>().ok());
    let ts = normalize_timestamp_secs(ts_raw);
    let variant = decode_texture_value(&value).map(|d| d.variant);
    let display_name = stem.to_owned();
    let skin = SkinData {
        skin_key: make_skin_key(default_kind, &display_name, variant),
        skin_type: default_kind,
        display_name,
        variant,
        value,
        signature,
        fetched_at: ts,
    };
    storage.upsert_skin(&skin)?;
    Ok(true)
}

fn import_mojang_cache_file(path: &Path, storage: &ImportBatch<'_>) -> Result<bool, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext != "mojangcache" && ext != "json" {
        return Ok(false);
    }
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim();
    if stem.is_empty() {
        return Ok(false);
    }
    let content = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let raw: RawMojangCacheFile = serde_json::from_str(content.trim()).map_err(|e| e.to_string())?;
    let Some(u_raw) = raw.unique_id.as_deref() else {
        return Ok(false);
    };
    let Some(uuid) = normalize_uuid_str(u_raw) else {
        return Ok(false);
    };
    storage.upsert_uuid_cache(&UuidCacheEntry {
        name_lower: stem.to_ascii_lowercase(),
        uuid,
        canonical_name: stem.to_owned(),
        fetched_at: normalize_timestamp_secs(raw.timestamp),
    })?;
    Ok(true)
}

fn import_cooldown_file(path: &Path, storage: &ImportBatch<'_>) -> Result<usize, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext != "json" && ext != "cooldown" {
        return Ok(0);
    }
    let content = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let raw: RawCooldownFile = serde_json::from_str(content.trim()).map_err(|e| e.to_string())?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim();
    let uuid = raw
        .owner
        .as_deref()
        .and_then(normalize_uuid_str)
        .or_else(|| normalize_uuid_str(stem))
        .ok_or_else(|| "missing cooldown owner uuid".to_owned())?;
    let group = raw.group_name.unwrap_or_else(|| "skin".to_owned());
    let created = normalize_timestamp_secs(raw.creation_time);
    let dur = raw.duration_seconds.unwrap_or(0);
    let expires = created.saturating_add(dur);
    storage.set_cooldown(&uuid, &group, expires)?;
    Ok(1)
}

fn normalize_timestamp_secs(raw: Option<i64>) -> i64 {
    match raw {
        Some(ts) if ts > 10_000_000_000 => ts / 1000, // milliseconds -> seconds
        Some(ts) if ts > 0 => ts,
        _ => now_epoch_secs(),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPlayerFile {
    unique_id: Option<String>,
    last_known_name: Option<String>,
    skin_identifier: Option<RawSkinIdentifier>,
    history: Option<Vec<RawHistoryEntry>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSkinIdentifier {
    identifier: String,
    skin_variant: Option<String>,
    #[serde(alias = "type")]
    skin_type: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawHistoryEntry {
    timestamp: Option<i64>,
    skin_identifier: Option<RawSkinIdentifier>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSkinFile {
    unique_id: Option<String>,
    last_known_name: Option<String>,
    skin_name: Option<String>,
    url: Option<String>,
    skin_variant: Option<String>,
    value: String,
    signature: Option<String>,
    timestamp: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMojangCacheFile {
    unique_id: Option<String>,
    timestamp: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCooldownFile {
    owner: Option<String>,
    group_name: Option<String>,
    creation_time: Option<i64>,
    duration_seconds: Option<i64>,
}

#[derive(Deserialize)]
struct RawRecommendationsFile {
    #[serde(default)]
    skins: Vec<RawRecommendationEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRecommendationEntry {
    skin_name: String,
    skin_id: String,
    value: String,
    signature: String,
}
