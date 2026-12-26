//! 1:1 `config.yml` loader matching `AnvilColors-1.0.5.jar`.
//!
//! Config keys:
//! - `require-permissions` (bool, default `false`)
//! - `italics` (`force` | `remove` | `none`, default `force`)
//! - `level-cost` (i32, default `0`)
//! - `cost-per-color` (bool, default `false`)
//! - `debug` (bool, default `false`)

use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Vanilla anvil italics policy matching `AnvilColors/config.yml`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ItalicsMode {
    /// Force italics on all renamed items (default).
    #[default]
    Force,
    /// Remove the vanilla italics (`italic: false`) from renamed items.
    Remove,
    /// Leave italics untouched (do not override `italic` on the root component).
    None,
}

impl ItalicsMode {
    /// Parses the config string case-insensitively.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "force" => Some(Self::Force),
            "remove" => Some(Self::Remove),
            "none" => Some(Self::None),
            _ => None,
        }
    }

    /// Canonical lowercase config representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Force => "force",
            Self::Remove => "remove",
            Self::None => "none",
        }
    }
}

/// Typed representation of `AnvilColors/config.yml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnvilColorConfig {
    /// When `true`, players require `anvilcolors.color.*` / `anvilcolors.format.*` /
    /// `anvilcolors.color.hex` (or `anvilcolors.hex`) permissions.
    pub require_permissions: bool,
    /// How vanilla anvil italics are handled on renamed items.
    pub italics: ItalicsMode,
    /// Extra XP level cost applied when using colors/formatting in anvils (`0` disables).
    pub level_cost: i32,
    /// When `true`, `level-cost` is multiplied by the count of color/formatting codes used.
    pub cost_per_color: bool,
    /// Verbose debug logging flag.
    pub debug: bool,
    /// Optional locale code (`vi`, `en`, ...). Defaults to `"vi"`.
    pub locale: String,
}

impl Default for AnvilColorConfig {
    fn default() -> Self {
        Self {
            require_permissions: false,
            italics: ItalicsMode::Force,
            level_cost: 0,
            cost_per_color: false,
            debug: false,
            locale: "vi".to_owned(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct RawAnvilColorConfig {
    require_permissions: Option<bool>,
    italics: Option<String>,
    level_cost: Option<i32>,
    cost_per_color: Option<bool>,
    debug: Option<bool>,
    #[serde(alias = "lang", alias = "language")]
    locale: Option<String>,
}

/// Result of loading configuration from disk, including non-fatal warnings.
#[derive(Clone, Debug)]
pub struct LoadedConfig {
    /// Parsed configuration.
    pub config: AnvilColorConfig,
    /// Directory from which `config.yml` was loaded.
    pub config_dir: PathBuf,
    /// Non-fatal warnings encountered while reading or validating `config.yml`.
    pub warnings: Vec<String>,
}

/// Resolves the effective config directory: prefers sibling `../AnvilColors/` if it contains
/// `config.yml`, otherwise falls back to the plugin's own `data_dir`.
pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
    if let Some(parent) = data_dir.parent() {
        let sibling = parent.join("AnvilColors");
        if sibling.join("config.yml").is_file() {
            return sibling;
        }
    }
    data_dir.to_path_buf()
}

/// Parses `AnvilColors/config.yml` text into [`AnvilColorConfig`] plus any warnings.
pub fn parse_config_yaml(yaml: &str) -> (AnvilColorConfig, Vec<String>) {
    let mut cfg = AnvilColorConfig::default();
    let mut warnings = Vec::new();

    let raw: RawAnvilColorConfig = match serde_yaml::from_str(yaml) {
        Ok(parsed) => parsed,
        Err(err) => {
            warnings.push(format!("failed to parse config.yml: {err}; using defaults"));
            return (cfg, warnings);
        }
    };

    if let Some(v) = raw.require_permissions {
        cfg.require_permissions = v;
    }
    if let Some(raw_italics) = raw.italics {
        match ItalicsMode::parse(&raw_italics) {
            Some(mode) => cfg.italics = mode,
            None => warnings.push(format!(
                "invalid italics mode '{raw_italics}'; expected force|remove|none (defaulting to force)"
            )),
        }
    }
    if let Some(cost) = raw.level_cost {
        if cost < 0 {
            warnings.push(format!("negative level-cost {cost}; clamping to 0"));
            cfg.level_cost = 0;
        } else {
            cfg.level_cost = cost;
        }
    }
    if let Some(v) = raw.cost_per_color {
        cfg.cost_per_color = v;
    }
    if let Some(v) = raw.debug {
        cfg.debug = v;
    }
    if let Some(v) = raw.locale
        && !v.trim().is_empty()
    {
        cfg.locale = v.trim().to_owned();
    }

    (cfg, warnings)
}

/// Loads `config.yml` from `dir` without modifying the directory.
pub fn load_from_dir(dir: &Path) -> LoadedConfig {
    let path = dir.join("config.yml");
    let mut warnings = Vec::new();

    let config = match fs::read_to_string(&path) {
        Ok(contents) => {
            let (cfg, parse_warnings) = parse_config_yaml(&contents);
            warnings.extend(parse_warnings);
            cfg
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => AnvilColorConfig::default(),
        Err(err) => {
            warnings.push(format!(
                "failed to read {}: {err}; using defaults",
                path.display()
            ));
            AnvilColorConfig::default()
        }
    };

    LoadedConfig {
        config,
        config_dir: dir.to_path_buf(),
        warnings,
    }
}

/// Ensures a default `config.yml` exists in `data_dir` when no sibling `../AnvilColors/config.yml`
/// is present, then loads the active configuration.
pub fn load_or_create(data_dir: &Path) -> LoadedConfig {
    let config_dir = resolve_config_dir(data_dir);
    let config_path = config_dir.join("config.yml");
    if config_dir == data_dir && !config_path.exists() {
        let _ = fs::create_dir_all(data_dir);
        let _ = fs::write(&config_path, DEFAULT_CONFIG_YML);
    }
    load_from_dir(&config_dir)
}

/// Default `config.yml` matching `AnvilColors-1.0.5.jar` 1:1.
pub const DEFAULT_CONFIG_YML: &str = "\
##################
#   AnvilColors  #
##################

# When set to true, players require permissions to use colors and formatting in anvils.
require-permissions: false

# Available options:
#   force: force italics (default)
#   remove: remove italics
#   none: do nothing.
italics: force

# You can apply a cost to using colors and formatting in anvils.
level-cost: 0

# When set to true, the level cost is calculated per color and formatting code.
cost-per-color: false

# Don't enable this
debug: false
";
