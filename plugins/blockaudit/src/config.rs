//! Configuration and language loading with 1:1 CoreProtect `config.yml` and `language.yml` parity.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Default `config.toml` materialized into `plugins/blockaudit/config.toml`.
pub const DEFAULT_PLUGIN_CONFIG_TOML: &str = r#"# BlockAudit (CoreProtect 1:1 Rust replacement) runtime overrides.
# Leave paths empty to automatically read sibling ../CoreProtect/{config.yml,language.yml,database.db}
# with automatic fallback to this plugin's data directory.

coreprotect_dir = ""
db_path = ""
flush_interval_ms = 500
batch_size = 2000
channel_capacity = 65536
blocks_per_tick = 250
"#;

/// Native plugin-level overrides from `plugins/blockaudit/config.toml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginConfig {
    /// Optional explicit path to the sibling `CoreProtect` directory.
    pub coreprotect_dir: String,
    /// Optional explicit path to `database.db`.
    pub db_path: String,
    /// Async batch consumer flush cadence in milliseconds.
    pub flush_interval_ms: u64,
    /// Maximum audit records written per SQLite transaction batch.
    pub batch_size: usize,
    /// Bounded queue capacity between event listeners and background writer thread.
    pub channel_capacity: usize,
    /// Maximum world block mutations applied per server tick during rollback/restore.
    pub blocks_per_tick: usize,
}

impl Default for PluginConfig {
    fn default() -> Self {
        Self {
            coreprotect_dir: String::new(),
            db_path: String::new(),
            flush_interval_ms: 500,
            batch_size: 2000,
            channel_capacity: 65_536,
            blocks_per_tick: 250,
        }
    }
}

impl PluginConfig {
    /// Loads `config.toml` from disk, falling back to safe defaults if missing or invalid.
    pub fn load_from_path(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        let mut parsed: Self = toml::from_str(&raw).unwrap_or_default();
        parsed.sanitize();
        parsed
    }

    /// Clamps runtime tuning parameters to safe operational bounds.
    pub fn sanitize(&mut self) {
        self.flush_interval_ms = self.flush_interval_ms.clamp(50, 10_000);
        self.batch_size = self.batch_size.clamp(1, 50_000);
        self.channel_capacity = self.channel_capacity.clamp(256, 1_000_000);
        self.blocks_per_tick = self.blocks_per_tick.clamp(1, 10_000);
    }

    /// Resolves the sibling `../CoreProtect` directory if present, otherwise `data_dir`.
    pub fn resolve_coreprotect_dir(&self, data_dir: &Path) -> PathBuf {
        let trimmed = self.coreprotect_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
        if let Some(parent) = data_dir.parent() {
            let sibling = parent.join("CoreProtect");
            if sibling.is_dir() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Resolves the SQLite database path: explicit override > sibling `../CoreProtect/database.db` > `data_dir/database.db`.
    pub fn resolve_db_path(&self, coreprotect_dir: &Path, data_dir: &Path) -> PathBuf {
        let trimmed = self.db_path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
        let sibling_db = coreprotect_dir.join("database.db");
        if sibling_db.exists() || coreprotect_dir != data_dir {
            return sibling_db;
        }
        data_dir.join("database.db")
    }
}

/// CoreProtect `config.yml` representation with 1:1 field parity.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct CoreProtectConfig {
    /// Language code (`en`, etc.).
    pub language: String,
    /// Table prefix (default `co_`).
    pub table_prefix: String,
    /// Whether the external API service is enabled.
    pub api_enabled: bool,
    /// Whether verbose rollback output is enabled by default.
    pub verbose: bool,
    /// Default rollback/restore radius when omitted (`0` disables default radius).
    pub default_radius: i32,
    /// Maximum allowed radius (`0` disables limit).
    pub max_radius: i32,
    /// Include container items during rollback.
    pub rollback_items: bool,
    /// Include entities during rollback.
    pub rollback_entities: bool,
    /// Skip generic non-player data where applicable.
    pub skip_generic_data: bool,
    /// Log player block placements.
    pub block_place: bool,
    /// Log player block breaks.
    pub block_break: bool,
    /// Log natural block breaks.
    pub natural_break: bool,
    /// Log falling block movement.
    pub block_movement: bool,
    /// Log piston movements.
    pub pistons: bool,
    /// Log blocks destroyed by fire.
    pub block_burn: bool,
    /// Log block ignition.
    pub block_ignite: bool,
    /// Log explosions (TNT, Creepers, etc.).
    pub explosions: bool,
    /// Log entity block changes.
    pub entity_change: bool,
    /// Log entity kills.
    pub entity_kills: bool,
    /// Log sign text edits.
    pub sign_text: bool,
    /// Log bucket fills/empties.
    pub buckets: bool,
    /// Log natural leaf decay.
    pub leaf_decay: bool,
    /// Log tree growth.
    pub tree_growth: bool,
    /// Log mushroom growth.
    pub mushroom_growth: bool,
    /// Log vine growth.
    pub vine_growth: bool,
    /// Log sculk spread.
    pub sculk_spread: bool,
    /// Log portal generation.
    pub portals: bool,
    /// Log water flow.
    pub water_flow: bool,
    /// Log lava flow.
    pub lava_flow: bool,
    /// Track liquid sources to players.
    pub liquid_tracking: bool,
    /// Track container item transactions.
    pub item_transactions: bool,
    /// Log player item drops.
    pub item_drops: bool,
    /// Log player item pickups.
    pub item_pickups: bool,
    /// Log hopper transfers.
    pub hopper_transactions: bool,
    /// Log player block interactions (doors, chests, buttons, levers).
    pub player_interactions: bool,
    /// Log player chat messages.
    pub player_messages: bool,
    /// Log player commands.
    pub player_commands: bool,
    /// Log player joins and quits.
    pub player_sessions: bool,
    /// Log player username changes.
    pub username_changes: bool,
}

impl Default for CoreProtectConfig {
    fn default() -> Self {
        Self {
            language: "en".to_owned(),
            table_prefix: "co_".to_owned(),
            api_enabled: true,
            verbose: true,
            default_radius: 10,
            max_radius: 100,
            rollback_items: true,
            rollback_entities: true,
            skip_generic_data: true,
            block_place: true,
            block_break: true,
            natural_break: true,
            block_movement: true,
            pistons: true,
            block_burn: true,
            block_ignite: true,
            explosions: true,
            entity_change: true,
            entity_kills: true,
            sign_text: true,
            buckets: true,
            leaf_decay: true,
            tree_growth: true,
            mushroom_growth: true,
            vine_growth: true,
            sculk_spread: true,
            portals: true,
            water_flow: true,
            lava_flow: true,
            liquid_tracking: true,
            item_transactions: true,
            item_drops: true,
            item_pickups: true,
            hopper_transactions: true,
            player_interactions: true,
            player_messages: true,
            player_commands: true,
            player_sessions: true,
            username_changes: true,
        }
    }
}

impl CoreProtectConfig {
    /// Loads `config.yml` from `coreprotect_dir`, falling back to `data_dir` and then defaults.
    pub fn load_with_fallback(
        coreprotect_dir: &Path,
        data_dir: &Path,
    ) -> (Self, Option<PathBuf>, Option<String>) {
        let candidates = [
            coreprotect_dir.join("config.yml"),
            data_dir.join("config.yml"),
        ];
        for path in candidates {
            if path.is_file() {
                match fs::read_to_string(&path) {
                    Ok(raw) => match serde_yaml::from_str::<Self>(&raw) {
                        Ok(mut cfg) => {
                            cfg.sanitize();
                            return (cfg, Some(path), None);
                        }
                        Err(err) => {
                            return (
                                Self::default(),
                                Some(path.clone()),
                                Some(format!("failed to parse {}: {err}; using defaults", path.display())),
                            );
                        }
                    },
                    Err(err) => {
                        return (
                            Self::default(),
                            Some(path.clone()),
                            Some(format!("failed to read {}: {err}; using defaults", path.display())),
                        );
                    }
                }
            }
        }
        (Self::default(), None, None)
    }

    fn sanitize(&mut self) {
        if self.default_radius < 0 {
            self.default_radius = 10;
        }
        if self.max_radius < 0 {
            self.max_radius = 100;
        }
        if self.language.trim().is_empty() {
            self.language = "en".to_owned();
        }
    }
}

/// CoreProtect `language.yml` message registry.
#[derive(Clone, Debug, Default)]
pub struct LanguagePack {
    entries: HashMap<String, String>,
    source: Option<PathBuf>,
}

impl LanguagePack {
    /// Loads `language.yml` from `coreprotect_dir`, falling back to `data_dir`.
    pub fn load(coreprotect_dir: &Path, data_dir: &Path) -> Self {
        let candidates = [
            coreprotect_dir.join("language.yml"),
            data_dir.join("language.yml"),
        ];
        for path in candidates {
            if path.is_file()
                && let Ok(raw) = fs::read_to_string(&path)
                && let Ok(entries) = serde_yaml::from_str::<HashMap<String, String>>(&raw)
            {
                return Self {
                    entries,
                    source: Some(path),
                };
            }
        }
        Self {
            entries: default_english_phrases(),
            source: None,
        }
    }

    /// Source file path from which phrases were loaded, if any.
    pub fn source(&self) -> Option<&Path> {
        self.source.as_deref()
    }

    /// Looks up a phrase by key, falling back to `fallback` if absent, substituting `{0}`, `{1}`, ...
    pub fn format(&self, key: &str, fallback: &str, args: &[&str]) -> String {
        let template = self
            .entries
            .get(key)
            .map(String::as_str)
            .unwrap_or(fallback);
        let mut rendered = template.to_owned();
        for (idx, val) in args.iter().enumerate() {
            rendered = rendered.replace(&format!("{{{idx}}}"), val);
        }
        rendered
    }

    /// Resolves CoreProtect `{a|b}` selector syntax by choosing branch `choice` (0-indexed).
    pub fn select_variant(template: &str, choice: usize) -> String {
        let mut out = String::with_capacity(template.len());
        let mut rest = template;
        while let Some(open) = rest.find('{') {
            out.push_str(&rest[..open]);
            let after_open = &rest[open + 1..];
            if let Some(close) = after_open.find('}') {
                let inner = &after_open[..close];
                if inner.contains('|') {
                    let parts: Vec<&str> = inner.split('|').collect();
                    let picked = parts.get(choice).or_else(|| parts.first()).copied().unwrap_or("");
                    out.push_str(picked);
                } else {
                    out.push('{');
                    out.push_str(inner);
                    out.push('}');
                }
                rest = &after_open[close + 1..];
            } else {
                out.push_str(&rest[open..]);
                return out;
            }
        }
        out.push_str(rest);
        out
    }

    /// Formats a phrase key with `{0}`, `{1}` arguments and `{a|b}` branch selection.
    pub fn format_variant(&self, key: &str, fallback: &str, choice: usize, args: &[&str]) -> String {
        let base = self.format(key, fallback, args);
        Self::select_variant(&base, choice)
    }
}

fn default_english_phrases() -> HashMap<String, String> {
    let pairs = [
        ("NO_PERMISSION", "You do not have permission to do that."),
        ("INSPECTOR_TOGGLED", "Inspector now {enabled|disabled}."),
        ("NO_RESULTS", "No results found."),
        ("NO_RESULTS_PAGE", "No {results|data} found for that page."),
        ("NO_DATA_LOCATION", "No {data|transactions|interactions|messages} found at this location."),
        ("NO_ROLLBACK", "No {pending|previous} rollback/restore found."),
        ("LOOKUP_HEADER", "{0} Lookup Results"),
        ("LOOKUP_PAGE", "Page {0}"),
        ("LOOKUP_ROWS_FOUND", "{0} {row|rows} found."),
        ("LOOKUP_TIME", "{0} ago"),
        ("ROLLBACK_IN_PROGRESS", "A rollback/restore is already in progress."),
        ("ROLLBACK_STARTED", "{Rollback|Restore|Preview} started on \"{0}\"."),
        ("ROLLBACK_COMPLETED", "{Rollback|Restore|Preview} completed for \"{0}\"."),
        ("PREVIEW_CANCELLED", "Preview cancelled."),
        ("RELOAD_SUCCESS", "Configuration successfully reloaded."),
        ("PURGE_SUCCESS", "Data purge successful."),
        ("PURGE_ROWS", "{0} {row|rows} of data deleted."),
        ("CONSUMER_TOGGLED", "Consumer queue processing has been {paused|resumed}."),
    ];
    pairs
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}
