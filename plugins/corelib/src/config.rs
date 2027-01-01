//! Configuration loader for `plugins/corelib/config.toml` and `CMILib/config.yml`.

use std::fs;
use std::path::{Path, PathBuf};

use corelib_api::color::{ColorOptions, GlobalColors};
use corelib_api::gui::GlobalGuiConfig;
use serde::{Deserialize, Serialize};

/// Default `plugins/corelib/config.toml` template written on first load.
pub const DEFAULT_PLUGIN_CONFIG_TOML: &str = r#"# CoreLib (1:1 CMILib replacement) runtime settings
# Keep false while CMILib1.5.9.9.jar is still installed in hybrid coexistence mode.
# Flip to true when CMI migrates to adminsuite in Phase 2.
register-cmil-alias = false

# Optional override directory for CMILib files (config.yml, Saves/, Translations/).
# Leave empty to auto-detect <plugins>/CMILib with fallback to <plugins>/corelib.
cmilib-dir = ""

# Fallback language when CMILib/config.yml omits Language (VI or EN).
default-language = "VI"
"#;

/// Plugin-level settings loaded from `plugins/corelib/config.toml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct CorelibPluginConfig {
    /// Whether to register `/cmil` alongside `/corelib`.
    pub register_cmil_alias: bool,
    /// Optional explicit path to a `CMILib` data directory.
    pub cmilib_dir: String,
    /// Default language code when YAML lacks `Language`.
    pub default_language: String,
}

impl Default for CorelibPluginConfig {
    fn default() -> Self {
        Self {
            register_cmil_alias: false,
            cmilib_dir: String::new(),
            default_language: "VI".to_owned(),
        }
    }
}

impl CorelibPluginConfig {
    /// Loads `config.toml` safely (never panics on malformed TOML).
    pub fn load_from_path(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        toml::from_str(&raw).unwrap_or_default()
    }

    /// Resolves the effective `CMILib` directory given this plugin's `data_dir`.
    pub fn resolve_cmilib_dir(&self, data_dir: &Path) -> PathBuf {
        let trimmed = self.cmilib_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
        if let Some(plugins_dir) = data_dir.parent() {
            let sibling = plugins_dir.join("CMILib");
            if sibling.is_dir() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }
}

/// `ExploitPatcher.Placeholders.blocked` YAML subsection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BlockedPlaceholders {
    #[serde(alias = "checkItem")]
    pub check_item: bool,
}

impl Default for BlockedPlaceholders {
    fn default() -> Self {
        Self { check_item: true }
    }
}

/// `ExploitPatcher.Placeholders` YAML subsection.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExploitPlaceholders {
    pub blocked: BlockedPlaceholders,
}

/// `ExploitPatcher` YAML section.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExploitPatcherConfig {
    #[serde(alias = "Placeholders")]
    pub placeholders: ExploitPlaceholders,
}

/// `Skins` YAML section.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SkinsConfig {
    #[serde(alias = "SkinUpdateTimer")]
    pub skin_update_timer: u32,
    #[serde(alias = "SkinRequestFrequency")]
    pub skin_request_frequency: u32,
}

impl Default for SkinsConfig {
    fn default() -> Self {
        Self {
            skin_update_timer: 1320,
            skin_request_frequency: 10,
        }
    }
}

/// `Spawners` YAML section.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpawnersConfig {
    #[serde(alias = "mysterySpawners")]
    pub mystery_spawners: Vec<String>,
}

impl Default for SpawnersConfig {
    fn default() -> Self {
        Self {
            mystery_spawners: vec![
                "skeleton".to_owned(),
                "zombie".to_owned(),
                "silverfish".to_owned(),
                "panda".to_owned(),
                "fox".to_owned(),
            ],
        }
    }
}

/// `RMCCommands` YAML section.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RmcCommandsConfig {
    #[serde(alias = "ConsoleLog")]
    pub console_log: bool,
}

impl Default for RmcCommandsConfig {
    fn default() -> Self {
        Self { console_log: true }
    }
}

/// `Images` YAML section.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImagesConfig {
    #[serde(alias = "Filler")]
    pub filler: String,
    #[serde(alias = "EmptyFiller")]
    pub empty_filler: String,
}

impl Default for ImagesConfig {
    fn default() -> Self {
        Self {
            filler: "⬛".to_owned(),
            empty_filler: "&7_|".to_owned(),
        }
    }
}

/// `Colors` YAML section.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColorsConfig {
    #[serde(alias = "OfficialHex")]
    pub official_hex: bool,
    #[serde(alias = "QuirkyHex")]
    pub quirky_hex: bool,
    #[serde(alias = "Global")]
    pub global: GlobalColors,
}

impl Default for ColorsConfig {
    fn default() -> Self {
        Self {
            official_hex: true,
            quirky_hex: true,
            global: GlobalColors::default(),
        }
    }
}

impl ColorsConfig {
    /// Converts into [`ColorOptions`] for the formatting engine.
    pub fn to_options(&self) -> ColorOptions {
        ColorOptions {
            official_hex: self.official_hex,
            quirky_hex: self.quirky_hex,
            global: self.global.clone(),
        }
    }
}

/// Full Configuration representation matching `CMILib/config.yml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CmiLibConfig {
    #[serde(alias = "Language")]
    pub language: String,
    #[serde(alias = "LanguageDownload")]
    pub language_download: bool,
    #[serde(alias = "AutoUpdate")]
    pub auto_update: bool,
    #[serde(alias = "ExploitPatcher")]
    pub exploit_patcher: ExploitPatcherConfig,
    #[serde(alias = "Skins")]
    pub skins: SkinsConfig,
    #[serde(alias = "GlobalGui")]
    pub global_gui: GlobalGuiConfig,
    #[serde(alias = "Spawners")]
    pub spawners: SpawnersConfig,
    #[serde(alias = "RMCCommands")]
    pub rmc_commands: RmcCommandsConfig,
    #[serde(alias = "Images")]
    pub images: ImagesConfig,
    #[serde(alias = "Colors")]
    pub colors: ColorsConfig,
}

impl Default for CmiLibConfig {
    fn default() -> Self {
        Self {
            language: "VI".to_owned(),
            language_download: false,
            auto_update: false,
            exploit_patcher: ExploitPatcherConfig::default(),
            skins: SkinsConfig::default(),
            global_gui: GlobalGuiConfig::default(),
            spawners: SpawnersConfig::default(),
            rmc_commands: RmcCommandsConfig::default(),
            images: ImagesConfig::default(),
            colors: ColorsConfig::default(),
        }
    }
}

impl CmiLibConfig {
    /// Parses `CMILib/config.yml` from YAML string without panicking.
    pub fn parse_yaml(raw: &str, fallback_lang: &str) -> Result<Self, String> {
        let mut cfg: Self = serde_yaml::from_str(raw).map_err(|e| e.to_string())?;
        if cfg.language.trim().is_empty() {
            cfg.language = fallback_lang.to_owned();
        }
        Ok(cfg)
    }

    /// Loads `config.yml` from `cmilib_dir` with fallback to `plugin_data_dir/config.yml`.
    /// Returns `(config, loaded_path_if_any, warning_if_any)`.
    pub fn load_with_fallback(
        cmilib_dir: &Path,
        plugin_data_dir: &Path,
        fallback_lang: &str,
    ) -> (Self, Option<PathBuf>, Option<String>) {
        let candidates = [
            cmilib_dir.join("config.yml"),
            plugin_data_dir.join("config.yml"),
        ];
        for path in candidates {
            if let Ok(raw) = fs::read_to_string(&path) {
                return match Self::parse_yaml(&raw, fallback_lang) {
                    Ok(cfg) => (cfg, Some(path), None),
                    Err(err) => {
                        let def = Self {
                            language: fallback_lang.to_owned(),
                            ..Self::default()
                        };
                        (
                            def,
                            Some(path.clone()),
                            Some(format!("failed to parse {}: {err}", path.display())),
                        )
                    }
                };
            }
        }
        let def = Self {
            language: fallback_lang.to_owned(),
            ..Self::default()
        };
        (def, None, None)
    }

    /// Returns whether `%checkitem_...%` placeholder blocking is active.
    #[inline]
    pub fn block_check_item(&self) -> bool {
        self.exploit_patcher.placeholders.blocked.check_item
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_cmilib_config_schema_and_handles_bad_yaml() {
        let sample = r#"
Language: VI
LanguageDownload: true
AutoUpdate: false
ExploitPatcher:
  Placeholders:
    blocked:
      checkItem: true
Skins:
  SkinUpdateTimer: 1320
  SkinRequestFrequency: 10
GlobalGui:
  EmptyField: BLACK_STAINED_GLASS_PANE
  Pages:
    Previous: head:abc
    Next: head:def
    Middle: head:ghi
  Close: head:jkl
  Info: head:mno
Spawners:
  mysterySpawners:
  - skeleton
  - fox
RMCCommands:
  ConsoleLog: true
Images:
  Filler: "⬛"
  EmptyFiller: '&7_|'
Colors:
  OfficialHex: true
  QuirkyHex: false
  Global:
    Primary: '{#112233}'
    Secondary: '{#445566}'
    Warning: '{#FF7357}'
    Neutral: '{#gray}'
    Uplift: '{#59C959}'
    Downlift: '{#E89280}'
    Error: '{#red}'
"#;
        let cfg = CmiLibConfig::parse_yaml(sample, "EN").expect("valid yaml");
        assert_eq!(cfg.language, "VI");
        assert!(cfg.block_check_item());
        assert!(cfg.colors.official_hex);
        assert!(!cfg.colors.quirky_hex);
        assert_eq!(cfg.colors.global.primary, "{#112233}");
        assert_eq!(cfg.global_gui.pages.previous, "head:abc");
        assert_eq!(cfg.spawners.mystery_spawners, vec!["skeleton", "fox"]);

        assert!(CmiLibConfig::parse_yaml(":::not: [yaml", "VI").is_err());
    }
}
