//! Atomic task persistence, config storage, live GUI `status.json`, and legacy Chunky importer.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::patterns::{Pattern, Selection};
use crate::shapes::Shape;

/// Plugin configuration stored in `plugins/chunkforge/config.toml`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginConfig {
    pub version: u32,
    pub language: String,
    pub continue_on_restart: bool,
    pub force_load_existing_chunks: bool,
    pub silent: bool,
    pub update_interval: u64,
    pub mspt_threshold: f64,
    pub tps_min_threshold: f64,
    pub max_concurrency: usize,
    pub min_concurrency: usize,
    pub unload_after_gen: bool,
    pub trim_protect_radius: i32,
    pub trim_spawn_radius: i32,
    pub trim_default_max_inhabited: i64,
    pub quiet_interval: u64,
}

impl Default for PluginConfig {
    fn default() -> Self {
        Self {
            version: 2,
            language: "en".to_owned(),
            continue_on_restart: false,
            force_load_existing_chunks: false,
            silent: false,
            update_interval: 1,
            mspt_threshold: 45.0,
            tps_min_threshold: 18.0,
            max_concurrency: 32,
            min_concurrency: 2,
            unload_after_gen: true,
            trim_protect_radius: 2,
            trim_spawn_radius: 4,
            trim_default_max_inhabited: 0,
            quiet_interval: 5,
        }
    }
}

/// Lifecycle state of a pre-generation task.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskLifecycle {
    Running,
    #[default]
    Paused,
    Completed,
    Cancelled,
}

impl TaskLifecycle {
    pub const fn as_str(self) -> &'static str {
        match self {
            TaskLifecycle::Running => "running",
            TaskLifecycle::Paused => "paused",
            TaskLifecycle::Completed => "completed",
            TaskLifecycle::Cancelled => "cancelled",
        }
    }
}

/// Persisted task checkpoint stored at `plugins/chunkforge/tasks/<world>.toml`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TaskRecord {
    pub world: String,
    pub shape: Shape,
    pub pattern: Pattern,
    pub center_x: f64,
    pub center_z: f64,
    pub radius_x: f64,
    pub radius_z: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub csv_path: Option<String>,
    pub state: TaskLifecycle,
    pub current_index: u64,
    pub processed: u64,
    pub total: u64,
    pub elapsed_secs: f64,
    pub rate_cps: f64,
    pub last_cx: i32,
    pub last_cz: i32,
    pub silent: bool,
    pub update_interval: u64,
    pub started_at: String,
    pub updated_at: String,
}

impl TaskRecord {
    /// Builds a fresh task record from a selection.
    pub fn from_selection(sel: &Selection, total: u64, silent: bool, update_interval: u64) -> Self {
        let now = Utc::now().to_rfc3339();
        Self {
            world: sel.world.clone(),
            shape: sel.shape,
            pattern: sel.pattern,
            center_x: sel.center_x,
            center_z: sel.center_z,
            radius_x: sel.radius_x,
            radius_z: sel.radius_z,
            csv_path: sel.csv_path.clone(),
            state: TaskLifecycle::Running,
            current_index: 0,
            processed: 0,
            total,
            elapsed_secs: 0.0,
            rate_cps: 0.0,
            last_cx: (sel.center_x / 16.0).floor() as i32,
            last_cz: (sel.center_z / 16.0).floor() as i32,
            silent,
            update_interval: update_interval.max(1),
            started_at: now.clone(),
            updated_at: now,
        }
    }

    /// Reconstructs the [`Selection`] for resuming this task.
    pub fn to_selection(&self) -> Selection {
        Selection {
            world: self.world.clone(),
            shape: self.shape,
            pattern: self.pattern,
            center_x: self.center_x,
            center_z: self.center_z,
            radius_x: self.radius_x,
            radius_z: self.radius_z,
            csv_path: self.csv_path.clone(),
        }
    }

    /// Progress percentage in `0.0..=100.0`.
    pub fn percent(&self) -> f64 {
        if self.total == 0 {
            return if self.state == TaskLifecycle::Completed { 100.0 } else { 0.0 };
        }
        ((self.processed as f64) / (self.total as f64) * 100.0).clamp(0.0, 100.0)
    }

    /// Estimated remaining seconds, if rate is positive and task is incomplete.
    pub fn eta_secs(&self) -> Option<u64> {
        if self.processed >= self.total || self.rate_cps <= 0.01 {
            return None;
        }
        let remaining = (self.total - self.processed) as f64;
        Some((remaining / self.rate_cps).ceil() as u64)
    }
}

/// Live telemetry snapshot written atomically to `plugins/chunkforge/tasks/status.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StatusSnapshot {
    pub updated_at_epoch_ms: i64,
    pub any_running: bool,
    pub active_world: Option<String>,
    pub server_mspt: f64,
    pub server_tps: f64,
    pub trim_busy: bool,
    pub trim_active: bool,
    pub throttle_reason: Option<String>,
    pub tasks: Vec<TaskStatusJson>,
    pub last_trim: Option<TrimSummaryJson>,
    pub undo_runs: Vec<UndoRunJson>,
}

/// Per-task telemetry record inside `status.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TaskStatusJson {
    pub world: String,
    pub shape: String,
    pub pattern: String,
    pub state: String,
    pub center_x: f64,
    pub center_z: f64,
    pub radius_x: f64,
    pub radius_z: f64,
    pub processed: u64,
    pub total: u64,
    pub percent: f64,
    pub rate_cps: f64,
    pub eta_secs: Option<u64>,
    pub current_cx: i32,
    pub current_cz: i32,
    pub elapsed_secs: f64,
    pub concurrency: usize,
}

/// Summary of the most recent trim run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TrimSummaryJson {
    pub world: String,
    pub run_id: String,
    pub removed: u64,
    pub freed_bytes: u64,
    pub format: String,
    pub timestamp: String,
}

/// Undo store run entry surfaced in both GUIs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UndoRunJson {
    pub world: String,
    pub run_id: String,
    pub created: u64,
    pub bytes: u64,
}

/// Sanitizes a world name into a safe filename stem (blocks traversal & path separators).
pub fn sanitize_world_filename(world: &str) -> String {
    let mut out = String::with_capacity(world.len());
    for ch in world.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "world".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Path to `plugins/chunkforge/config.toml`.
pub fn config_path(data_dir: &Path) -> PathBuf {
    data_dir.join("config.toml")
}

/// Path to `plugins/chunkforge/tasks/`.
pub fn tasks_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("tasks")
}

/// Path to `plugins/chunkforge/tasks/<world>.toml`.
pub fn task_file_path(data_dir: &Path, world: &str) -> PathBuf {
    tasks_dir(data_dir).join(format!("{}.toml", sanitize_world_filename(world)))
}

/// Path to `plugins/chunkforge/tasks/status.json`.
pub fn status_file_path(data_dir: &Path) -> PathBuf {
    tasks_dir(data_dir).join("status.json")
}

/// Writes bytes atomically using a sibling temporary file + rename.
pub fn write_atomic(path: &Path, content: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create dir '{}': {e}", parent.display()))?;
    }
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "tmp".to_owned());
    let tmp = path.with_file_name(format!(".{file_name}.tmp"));
    fs::write(&tmp, content)
        .map_err(|e| format!("Failed to write temp file '{}': {e}", tmp.display()))?;

    // On Windows rename fails if destination already exists; remove old file first safely.
    #[cfg(target_os = "windows")]
    if path.exists() {
        let _ = fs::remove_file(path);
    }

    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Failed to rename '{}' -> '{}': {e}", tmp.display(), path.display())
    })
}

/// Loads `config.toml`, falling back to defaults when missing or invalid.
pub fn load_config(data_dir: &Path) -> PluginConfig {
    let path = config_path(data_dir);
    let Ok(raw) = fs::read_to_string(&path) else {
        let cfg = PluginConfig::default();
        let _ = save_config(data_dir, &cfg);
        return cfg;
    };
    toml::from_str(&raw).unwrap_or_default()
}

/// Saves `config.toml` atomically.
pub fn save_config(data_dir: &Path, cfg: &PluginConfig) -> Result<(), String> {
    let raw = toml::to_string_pretty(cfg)
        .map_err(|e| format!("Failed to serialize config: {e}"))?;
    write_atomic(&config_path(data_dir), raw.as_bytes())
}

/// Saves a task checkpoint atomically to `plugins/chunkforge/tasks/<world>.toml`.
pub fn save_task(data_dir: &Path, task: &TaskRecord) -> Result<(), String> {
    let raw = toml::to_string_pretty(task)
        .map_err(|e| format!("Failed to serialize task '{}': {e}", task.world))?;
    write_atomic(&task_file_path(data_dir, &task.world), raw.as_bytes())
}

/// Deletes a task file from disk if it exists.
pub fn delete_task_file(data_dir: &Path, world: &str) {
    let _ = fs::remove_file(task_file_path(data_dir, world));
}

/// Loads all saved task checkpoints from `plugins/chunkforge/tasks/*.toml`.
pub fn load_all_tasks(data_dir: &Path) -> Vec<TaskRecord> {
    let dir = tasks_dir(data_dir);
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("toml") {
            continue;
        }
        if let Ok(raw) = fs::read_to_string(&p)
            && let Ok(record) = toml::from_str::<TaskRecord>(&raw)
        {
            out.push(record);
        }
    }
    out.sort_by(|a, b| a.world.cmp(&b.world));
    out
}

/// Writes `plugins/chunkforge/tasks/status.json` atomically.
pub fn save_status_json(data_dir: &Path, status: &StatusSnapshot) -> Result<(), String> {
    let json = serde_json::to_string_pretty(status)
        .map_err(|e| format!("Failed to serialize status.json: {e}"))?;
    write_atomic(&status_file_path(data_dir), json.as_bytes())
}

/// Reads `plugins/chunkforge/tasks/status.json` if present and valid.
pub fn load_status_json(data_dir: &Path) -> Option<StatusSnapshot> {
    let raw = fs::read_to_string(status_file_path(data_dir)).ok()?;
    serde_json::from_str(&raw).ok()
}

/// Imports a legacy `Chunky/config.yml` file into [`PluginConfig`].
///
/// Uses a lightweight line parser so no extra YAML dependency is needed.
pub fn import_legacy_chunky_config(content: &str, base: &PluginConfig) -> PluginConfig {
    let mut cfg = base.clone();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((k, v)) = trimmed.split_once(':') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim().trim_matches('"').trim_matches('\'');
        match key {
            "version" => {
                if let Ok(n) = val.parse::<u32>() {
                    cfg.version = n;
                }
            }
            "language" => {
                if !val.is_empty() {
                    cfg.language = val.to_owned();
                }
            }
            "continue-on-restart" => {
                if let Ok(b) = val.parse::<bool>() {
                    cfg.continue_on_restart = b;
                }
            }
            "force-load-existing-chunks" => {
                if let Ok(b) = val.parse::<bool>() {
                    cfg.force_load_existing_chunks = b;
                }
            }
            "silent" => {
                if let Ok(b) = val.parse::<bool>() {
                    cfg.silent = b;
                }
            }
            "update-interval" => {
                if let Ok(n) = val.parse::<u64>() {
                    cfg.update_interval = n.max(1);
                }
            }
            _ => {}
        }
    }
    cfg
}

/// Imports a legacy `Chunky/tasks/*.properties` file into a [`TaskRecord`].
///
/// Handles both Chunky v1 (`center-x`, `radius`) and v2 (`center-x`, `radius-x`, `radius-z`,
/// `shape`, `pattern`, `iterator`, `count`, `chunks`, `cancelled`, `time`, `silent`, `update-interval`).
pub fn import_legacy_chunky_properties(content: &str, fallback_world: &str) -> Result<TaskRecord, String> {
    let mut map: HashMap<String, String> = HashMap::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('!') {
            continue;
        }
        let sep = trimmed.find(['=', ':']);
        let Some(idx) = sep else {
            continue;
        };
        let key = trimmed[..idx].trim().to_ascii_lowercase();
        let val = trimmed[idx + 1..].trim().replace("\\:", ":");
        if !key.is_empty() {
            map.insert(key, val);
        }
    }

    let world = map
        .get("world")
        .filter(|s| !s.is_empty())
        .cloned()
        .unwrap_or_else(|| fallback_world.to_owned());

    let shape = map
        .get("shape")
        .and_then(|s| Shape::from_str(s).ok())
        .unwrap_or(Shape::Square);

    let pattern = map
        .get("pattern")
        .and_then(|s| Pattern::from_str(s).ok())
        .unwrap_or(Pattern::Concentric);

    let center_x = map
        .get("center-x")
        .or_else(|| map.get("center_x"))
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    let center_z = map
        .get("center-z")
        .or_else(|| map.get("center_z"))
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);

    let base_radius = map
        .get("radius")
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(500.0);
    let radius_x = map
        .get("radius-x")
        .or_else(|| map.get("radius_x"))
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(base_radius);
    let radius_z = map
        .get("radius-z")
        .or_else(|| map.get("radius_z"))
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(radius_x);

    let cancelled = map
        .get("cancelled")
        .and_then(|s| s.parse::<bool>().ok())
        .unwrap_or(false);

    let current_index = map
        .get("iterator")
        .or_else(|| map.get("count"))
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let processed = map
        .get("count")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(current_index);

    let sel = Selection {
        world: world.clone(),
        shape,
        pattern,
        center_x,
        center_z,
        radius_x,
        radius_z,
        csv_path: map.get("csv-path").cloned(),
    };
    let total = map
        .get("chunks")
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&n| n > 0)
        .unwrap_or_else(|| sel.count_chunks(0));

    let elapsed_secs = map
        .get("time")
        .and_then(|s| s.parse::<f64>().ok())
        .map(|v| if v > 10_000.0 { v / 1000.0 } else { v })
        .unwrap_or(0.0);

    let silent = map
        .get("silent")
        .and_then(|s| s.parse::<bool>().ok())
        .unwrap_or(false);
    let update_interval = map
        .get("update-interval")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(1)
        .max(1);

    let state = if cancelled {
        TaskLifecycle::Cancelled
    } else if processed >= total && total > 0 {
        TaskLifecycle::Completed
    } else {
        TaskLifecycle::Paused
    };

    let rate_cps = if elapsed_secs > 0.1 {
        (processed as f64) / elapsed_secs
    } else {
        0.0
    };

    let now = Utc::now().to_rfc3339();
    Ok(TaskRecord {
        world,
        shape,
        pattern,
        center_x,
        center_z,
        radius_x,
        radius_z,
        csv_path: sel.csv_path,
        state,
        current_index,
        processed,
        total,
        elapsed_secs,
        rate_cps,
        last_cx: (center_x / 16.0).floor() as i32,
        last_cz: (center_z / 16.0).floor() as i32,
        silent,
        update_interval,
        started_at: now.clone(),
        updated_at: now,
    })
}

/// Scans a sibling `plugins/Chunky/` directory for legacy `config.yml` and `tasks/*.properties`.
pub fn scan_legacy_chunky_dir(legacy_dir: &Path, existing_worlds: &[String]) -> (Option<PluginConfig>, Vec<TaskRecord>) {
    if !legacy_dir.is_dir() {
        return (None, Vec::new());
    }
    let cfg = fs::read_to_string(legacy_dir.join("config.yml"))
        .ok()
        .map(|s| import_legacy_chunky_config(&s, &PluginConfig::default()));

    let mut imported = Vec::new();
    if let Ok(entries) = fs::read_dir(legacy_dir.join("tasks")) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) != Some("properties") {
                continue;
            }
            let fallback_world = p
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "world".to_owned());
            if let Ok(raw) = fs::read_to_string(&p)
                && let Ok(record) = import_legacy_chunky_properties(&raw, &fallback_world)
                && !existing_worlds.iter().any(|w| w == &record.world)
            {
                imported.push(record);
            }
        }
    }
    (cfg, imported)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_world_filename_blocks_traversal() {
        assert_eq!(sanitize_world_filename("world"), "world");
        assert_eq!(sanitize_world_filename("minecraft:overworld"), "minecraft_overworld");
        assert_eq!(sanitize_world_filename("../../etc/passwd"), "etc_passwd");
        assert_eq!(sanitize_world_filename("///"), "world");
    }

    #[test]
    fn legacy_config_and_properties_import_cleanly() {
        let yml = "\
# Chunky Configuration
version: 2
language: vi
continue-on-restart: true
force-load-existing-chunks: false
silent: true
update-interval: 3
";
        let cfg = import_legacy_chunky_config(yml, &PluginConfig::default());
        assert_eq!(cfg.version, 2);
        assert_eq!(cfg.language, "vi");
        assert!(cfg.continue_on_restart);
        assert!(!cfg.force_load_existing_chunks);
        assert!(cfg.silent);
        assert_eq!(cfg.update_interval, 3);

        let props = "\
# Saved Chunky task
world=world_nether
shape=ellipse
pattern=spiral
center-x=128.5
center-z=-64.0
radius-x=1000
radius-z=500
count=1234
iterator=1250
chunks=4000
time=100.0
silent=false
cancelled=false
";
        let rec = import_legacy_chunky_properties(props, "fallback").expect("import ok");
        assert_eq!(rec.world, "world_nether");
        assert_eq!(rec.shape, Shape::Ellipse);
        assert_eq!(rec.pattern, Pattern::Spiral);
        assert_eq!(rec.center_x, 128.5);
        assert_eq!(rec.center_z, -64.0);
        assert_eq!(rec.radius_x, 1000.0);
        assert_eq!(rec.radius_z, 500.0);
        assert_eq!(rec.processed, 1234);
        assert_eq!(rec.current_index, 1250);
        assert_eq!(rec.total, 4000);
        assert_eq!(rec.state, TaskLifecycle::Paused);
        assert!((rec.rate_cps - 12.34).abs() < 0.01);
    }

    #[test]
    fn task_toml_and_status_json_atomic_roundtrip() {
        let dir = std::env::temp_dir().join(format!("chunkforge_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        let sel = Selection {
            world: "minecraft:overworld".to_owned(),
            shape: Shape::Hexagon,
            pattern: Pattern::Region,
            center_x: 16.0,
            center_z: -32.0,
            radius_x: 256.0,
            radius_z: 256.0,
            csv_path: None,
        };
        let mut rec = TaskRecord::from_selection(&sel, 800, false, 2);
        rec.processed = 400;
        rec.current_index = 400;
        rec.rate_cps = 50.0;
        assert_eq!(rec.percent(), 50.0);
        assert_eq!(rec.eta_secs(), Some(8));

        save_task(&dir, &rec).expect("save_task");
        let loaded = load_all_tasks(&dir);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0], rec);

        let status = StatusSnapshot {
            updated_at_epoch_ms: 1_700_000_000_000,
            any_running: true,
            active_world: Some("minecraft:overworld".to_owned()),
            server_mspt: 12.4,
            server_tps: 20.0,
            trim_busy: false,
            trim_active: false,
            throttle_reason: None,
            tasks: vec![TaskStatusJson {
                world: rec.world.clone(),
                shape: rec.shape.as_str().to_owned(),
                pattern: rec.pattern.as_str().to_owned(),
                state: rec.state.as_str().to_owned(),
                center_x: rec.center_x,
                center_z: rec.center_z,
                radius_x: rec.radius_x,
                radius_z: rec.radius_z,
                processed: rec.processed,
                total: rec.total,
                percent: rec.percent(),
                rate_cps: rec.rate_cps,
                eta_secs: rec.eta_secs(),
                current_cx: rec.last_cx,
                current_cz: rec.last_cz,
                elapsed_secs: rec.elapsed_secs,
                concurrency: 16,
            }],
            last_trim: None,
            undo_runs: Vec::new(),
        };
        save_status_json(&dir, &status).expect("save_status_json");
        let loaded_status = load_status_json(&dir).expect("load_status_json");
        assert_eq!(loaded_status, status);

        delete_task_file(&dir, &rec.world);
        assert!(load_all_tasks(&dir).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
