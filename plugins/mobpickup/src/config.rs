//! Configuration and `lang/*.json` loader for `mobpickup` (ClickMobs parity).
//!
//! Reads sibling `../ClickMobs/config.yml` and `../ClickMobs/lang/<language>.json` when present,
//! falling back to the plugin's own data directory and embedded `en_US.json` defaults.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Embedded `en_US.json` default messages matching ClickMobs v4.
pub const DEFAULT_EN_US_JSON: &str = r#"{
  "version": 4,
  "credit": ["Clickism"],
  "update": "MobPickup: §a§lNew version available: §f{version}",
  "no_permission": "You don't have permission to do this.",
  "pick_up": "You picked up a {mob}",
  "blacklisted_mob": "You can't pick up this mob",
  "pet_protected": "You can't pick up a pet or owned mob. Use /pets to recall it.",
  "mythic_disabled": "Picking up custom MythicMobs is disabled.",
  "not_owner": "You don't own this mob.",
  "write_error": "Failed to write mob data.",
  "read_error": "Failed to read mob data.",
  "baby_mob": "Baby {mob}",
  "mob.lore": [
    "§8Right click to place the {mob} back."
  ],
  "config_set": "Config option \"&l{option}&a\" set to &l{value}.",
  "config_get": "Config option \"&l{option}&a\" has value &l{value}.",
  "config_path": "The config file is located at: &f{path}",
  "config_reload": "Reloaded the config file."
}"#;

/// Parsed ClickMobs `config.yml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClickMobsConfig {
    /// Config schema version (`_version`).
    #[serde(rename = "_version", default = "default_version")]
    pub version: u32,
    /// Active language code (e.g. `en_US`).
    #[serde(default = "default_language")]
    pub language: String,
    /// Update check flag (preserved for parity; unused at runtime).
    #[serde(default = "default_true")]
    pub check_update: bool,
    /// Require `mobpickup.pickup.<mob>` in addition to `mobpickup.pickup`.
    #[serde(default)]
    pub per_mob_permissions: bool,
    /// Allow dispensers to release picked-up mobs.
    #[serde(default = "default_true")]
    pub enable_dispensers: bool,
    /// Require player to be sneaking (shift) when picking up a mob.
    #[serde(default = "default_true")]
    pub require_shift: bool,
    /// Allow capturing wild, ownerless MythicMobs (full state preserved; pets/owned mobs always blocked).
    #[serde(default = "default_true", alias = "allow-wild-mythicmobs")]
    pub allow_wild_mythicmobs: bool,
    /// Block players from picking up vanilla tamed mobs owned by someone else (always preserves `Owner`).
    #[serde(default = "default_true", alias = "protect-tamed-from-others")]
    pub protect_tamed_from_others: bool,
    /// Optional soft-owner tag on nametagged/released mobs (blocks strangers outside claims).
    #[serde(default, alias = "protect-nametagged-owner")]
    pub protect_nametagged_owner: bool,
    /// Case-insensitive MythicMob ID prefixes blocked from capture (bosses, dungeon mobs, pet templates).
    #[serde(
        default = "default_blocked_mythic_prefixes",
        alias = "blocked-mythic-prefixes"
    )]
    pub blocked_mythic_prefixes: Vec<String>,
    /// Mob whitelist rules (takes precedence over blacklist).
    #[serde(default = "default_whitelist")]
    pub whitelisted_mobs: Vec<String>,
    /// Mob blacklist rules.
    #[serde(default = "default_blacklist")]
    pub blacklisted_mobs: Vec<String>,
    /// World names where pickup/place is disabled.
    #[serde(default)]
    pub blacklisted_worlds: Vec<String>,
    /// Items held in hand that block picking up a mob.
    #[serde(default = "default_blacklisted_items")]
    pub blacklisted_items_in_hand: Vec<String>,
    /// Per-mob `custom_model_data` integer overrides (0 means unchanged).
    #[serde(default)]
    pub custom_model_data: BTreeMap<String, i32>,
    /// Optional custom sound names for pickup and release.
    #[serde(default = "default_sounds")]
    pub sounds: SoundConfig,
    /// Optional inline message overrides (takes precedence over `lang/*.json`).
    #[serde(default)]
    pub messages: BTreeMap<String, String>,
}

/// Optional sound overrides.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SoundConfig {
    /// Sound played when picking up a mob.
    #[serde(default = "default_pickup_sound")]
    pub pickup: String,
    /// Sound played when placing a mob back down.
    #[serde(default = "default_place_sound")]
    pub place: String,
}

impl Default for SoundConfig {
    fn default() -> Self {
        default_sounds()
    }
}

fn default_version() -> u32 {
    8
}
fn default_language() -> String {
    "en_US".to_owned()
}
fn default_true() -> bool {
    true
}
fn default_whitelist() -> Vec<String> {
    vec!["cow".to_owned(), "pig".to_owned(), "sheep".to_owned()]
}
fn default_blacklist() -> Vec<String> {
    vec![
        "?hostile".to_owned(),
        "wither".to_owned(),
        "ender_dragon".to_owned(),
    ]
}
fn default_blacklisted_items() -> Vec<String> {
    vec!["lead".to_owned(), "saddle".to_owned()]
}
fn default_blocked_mythic_prefixes() -> Vec<String> {
    vec![
        "boss_".to_owned(),
        "boss".to_owned(),
        "phoban".to_owned(),
        "pet".to_owned(),
        "mfpet_".to_owned(),
        "mount_".to_owned(),
        "wheelchair".to_owned(),
        "npc_".to_owned(),
    ]
}
fn default_pickup_sound() -> String {
    "minecraft:entity.item.pickup".to_owned()
}
fn default_place_sound() -> String {
    "minecraft:entity.chicken.egg".to_owned()
}
fn default_sounds() -> SoundConfig {
    SoundConfig {
        pickup: default_pickup_sound(),
        place: default_place_sound(),
    }
}

impl Default for ClickMobsConfig {
    fn default() -> Self {
        Self {
            version: default_version(),
            language: default_language(),
            check_update: true,
            per_mob_permissions: false,
            enable_dispensers: true,
            require_shift: true,
            allow_wild_mythicmobs: true,
            protect_tamed_from_others: true,
            protect_nametagged_owner: false,
            blocked_mythic_prefixes: default_blocked_mythic_prefixes(),
            whitelisted_mobs: default_whitelist(),
            blacklisted_mobs: default_blacklist(),
            blacklisted_worlds: Vec::new(),
            blacklisted_items_in_hand: default_blacklisted_items(),
            custom_model_data: BTreeMap::new(),
            sounds: default_sounds(),
            messages: BTreeMap::new(),
        }
    }
}

impl ClickMobsConfig {
    /// Parses YAML text into a [`ClickMobsConfig`].
    pub fn from_yaml(yaml: &str) -> Result<Self, serde_yaml::Error> {
        serde_yaml::from_str(yaml)
    }

    /// Returns whether a world name is allowed (case-insensitive check).
    #[must_use]
    pub fn is_world_allowed(&self, world: &str) -> bool {
        let lower = world.to_ascii_lowercase();
        !self
            .blacklisted_worlds
            .iter()
            .any(|w| w.trim().eq_ignore_ascii_case(&lower))
    }

    /// Returns `custom_model_data` for a mob id if non-zero.
    #[must_use]
    pub fn model_data_for(&self, mob_id: &str) -> Option<i32> {
        let bare = normalize_id(mob_id);
        self.custom_model_data
            .get(&bare)
            .or_else(|| self.custom_model_data.get(mob_id))
            .copied()
            .filter(|&v| v != 0)
    }
}

/// Parsed ClickMobs language bundle (`lang/*.json`).
#[derive(Debug, Clone)]
pub struct LangBundle {
    /// File format version.
    pub version: u32,
    /// Flat string messages.
    pub messages: HashMap<String, String>,
    /// Multi-line lore template (`mob.lore`).
    pub mob_lore: Vec<String>,
}

impl Default for LangBundle {
    fn default() -> Self {
        Self::from_json(DEFAULT_EN_US_JSON).unwrap_or_else(|_| Self {
            version: 4,
            messages: HashMap::new(),
            mob_lore: vec!["§8Right click to place the {mob} back.".to_owned()],
        })
    }
}

impl LangBundle {
    /// Parses a ClickMobs `lang/*.json` file.
    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        let raw: serde_json::Value = serde_json::from_str(json)?;
        let mut messages = HashMap::new();
        // Seed embedded `en_US` defaults so older external `lang/*.json` files never emit raw keys
        // for newly added messages (`not_owner`, `pet_protected`, `mythic_disabled`).
        if json != DEFAULT_EN_US_JSON
            && let Ok(serde_json::Value::Object(def_obj)) =
                serde_json::from_str::<serde_json::Value>(DEFAULT_EN_US_JSON)
        {
            for (dk, dv) in def_obj {
                if let Some(ds) = dv.as_str() {
                    messages.insert(dk, ds.to_owned());
                }
            }
        }
        let mut mob_lore = Vec::new();
        let mut version = 4u32;

        if let Some(obj) = raw.as_object() {
            for (key, value) in obj {
                if key == "version" {
                    if let Some(v) = value.as_u64() {
                        version = u32::try_from(v).unwrap_or(4);
                    }
                    continue;
                }
                if key == "mob.lore" {
                    if let Some(arr) = value.as_array() {
                        mob_lore = arr
                            .iter()
                            .filter_map(|v| v.as_str().map(str::to_owned))
                            .collect();
                    }
                    continue;
                }
                if let Some(s) = value.as_str() {
                    messages.insert(key.clone(), s.to_owned());
                }
            }
        }
        if mob_lore.is_empty() {
            mob_lore.push("§8Right click to place the {mob} back.".to_owned());
        }

        Ok(Self {
            version,
            messages,
            mob_lore,
        })
    }

    /// Formats a message key with `{placeholder}` replacements, falling back to `en_US` or the key.
    #[must_use]
    pub fn get<'a>(&'a self, key: &'a str) -> &'a str {
        self.messages.get(key).map(String::as_str).unwrap_or(key)
    }

    /// Formats a message key replacing `{name}` tokens.
    #[must_use]
    pub fn format(&self, key: &str, vars: &[(&str, &str)]) -> String {
        let mut out = self.get(key).to_owned();
        for (k, v) in vars {
            out = out.replace(&format!("{{{k}}}"), v);
        }
        out
    }

    /// Formats `mob.lore` lines replacing `{mob}`.
    #[must_use]
    pub fn format_lore(&self, mob_display: &str) -> Vec<String> {
        self.mob_lore
            .iter()
            .map(|line| line.replace("{mob}", mob_display))
            .collect()
    }
}

/// Snapshot of loaded config, lang bundle, and resolved source directory.
#[derive(Debug, Clone)]
pub struct LoadedConfig {
    /// Directory where config/lang were loaded from.
    pub source_dir: PathBuf,
    /// Parsed config.
    pub config: ClickMobsConfig,
    /// Parsed language bundle.
    pub lang: LangBundle,
    /// Non-fatal load warnings logged on enable/reload.
    pub warnings: Vec<String>,
}

/// Resolves the ClickMobs configuration directory: prefers sibling `../ClickMobs` when present.
#[must_use]
pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
    if let Some(parent) = data_dir.parent() {
        let sibling = parent.join("ClickMobs");
        if sibling.is_dir() {
            return sibling;
        }
    }
    data_dir.to_path_buf()
}

/// Loads `config.yml` and `lang/<language>.json` from `dir` (read-only).
#[must_use]
pub fn load_from_dir(dir: &Path) -> LoadedConfig {
    let mut warnings = Vec::new();
    let config_path = dir.join("config.yml");
    let config = match std::fs::read_to_string(&config_path) {
        Ok(text) => match ClickMobsConfig::from_yaml(&text) {
            Ok(cfg) => cfg,
            Err(err) => {
                warnings.push(format!(
                    "failed to parse {}: {err}; using defaults",
                    config_path.display()
                ));
                ClickMobsConfig::default()
            }
        },
        Err(_) => ClickMobsConfig::default(),
    };

    let lang_path = dir.join("lang").join(format!("{}.json", config.language));
    let fallback_lang_path = dir.join("lang").join("en_US.json");
    let lang = if let Ok(text) = std::fs::read_to_string(&lang_path) {
        match LangBundle::from_json(&text) {
            Ok(bundle) => bundle,
            Err(err) => {
                warnings.push(format!(
                    "failed to parse {}: {err}; using embedded en_US",
                    lang_path.display()
                ));
                LangBundle::default()
            }
        }
    } else if config.language != "en_US"
        && let Ok(text) = std::fs::read_to_string(&fallback_lang_path)
    {
        LangBundle::from_json(&text).unwrap_or_default()
    } else {
        LangBundle::default()
    };

    LoadedConfig {
        source_dir: dir.to_path_buf(),
        config,
        lang,
        warnings,
    }
}

/// Normalizes a Minecraft namespaced id (`minecraft:cow` -> `cow`, lowercase).
#[must_use]
pub fn normalize_id(id: &str) -> String {
    let trimmed = id.trim().to_ascii_lowercase();
    trimmed
        .strip_prefix("minecraft:")
        .unwrap_or(&trimmed)
        .to_owned()
}
