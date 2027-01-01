//! Direct YAML configuration compatibility with `AxShulkers/config.yml` and `messages.yml`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::text::{normalize_sound_id, strip_color_codes};

/// Entry in `config.yml -> blacklisted-items`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct BlacklistedItem {
    /// Material name (e.g. `barrier` or `minecraft:barrier`).
    #[serde(default)]
    pub material: String,
    /// Case-insensitive substring matched against stripped custom item name.
    #[serde(default, rename = "name-contains")]
    pub name_contains: String,
}

impl BlacklistedItem {
    /// Normalizes the configured material to a lowercase `minecraft:<id>` key.
    #[must_use]
    pub fn normalized_material(&self) -> String {
        let m = self.material.trim().to_ascii_lowercase();
        if m.is_empty() {
            String::new()
        } else if m.contains(':') {
            m
        } else {
            format!("minecraft:{m}")
        }
    }

    /// Returns `true` if the given item ID and optional display name match this blacklist rule.
    #[must_use]
    pub fn matches(&self, item_id: &str, custom_name_plain: Option<&str>) -> bool {
        let mat = self.normalized_material();
        let needle = self.name_contains.trim().to_ascii_lowercase();
        if mat.is_empty() && needle.is_empty() {
            return false;
        }
        let id_lower = item_id.trim().to_ascii_lowercase();
        let id_norm = if id_lower.contains(':') {
            id_lower
        } else {
            format!("minecraft:{id_lower}")
        };
        let mat_ok = mat.is_empty() || mat == id_norm;
        let name_ok = if needle.is_empty() {
            true
        } else {
            custom_name_plain
                .map(|n| strip_color_codes(n).to_ascii_lowercase().contains(&needle))
                .unwrap_or(false)
        };
        mat_ok && name_ok
    }
}

/// `config.yml -> opening-from-inventory` section.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct OpeningFromInventoryConfig {
    /// Allow opening shulkers by right-clicking them inside the player's inventory.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Allow opening shulkers from the player's ender chest view.
    #[serde(default = "default_true", rename = "open-from-enderchest")]
    pub open_from_enderchest: bool,
}

impl Default for OpeningFromInventoryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            open_from_enderchest: true,
        }
    }
}

/// `config.yml -> database` section.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct DatabaseConfig {
    /// Configured backend (`h2` or `sqlite`); native Rust always stores in SQLite WAL.
    #[serde(default = "default_db_type", rename = "type")]
    pub db_type: String,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            db_type: default_db_type(),
        }
    }
}

/// Parsed representation of `AxShulkers/config.yml`.
#[derive(Clone, Debug, Deserialize)]
pub struct ShulkerConfig {
    /// Message prefix.
    #[serde(default = "default_prefix")]
    pub prefix: String,
    /// Auto-save interval in minutes (kept for compatibility).
    #[serde(default = "default_auto_save", rename = "auto-save-minutes")]
    pub auto_save_minutes: u64,
    /// If true, contents are stored only in DB instead of the item's `minecraft:container`.
    #[serde(default, rename = "enable-obfuscation")]
    pub enable_obfuscation: bool,
    /// Per-player cooldown between opening shulkers in milliseconds.
    #[serde(default, rename = "open-cooldown-milliseconds")]
    pub open_cooldown_milliseconds: u64,
    /// Inventory click opening settings.
    #[serde(default, rename = "opening-from-inventory")]
    pub opening_from_inventory: OpeningFromInventoryConfig,
    /// Disable opening shulkers entirely (from hand or inventory).
    #[serde(default, rename = "disable-shulker-opening")]
    pub disable_shulker_opening: bool,
    /// Disable placing shulker boxes as blocks.
    #[serde(default, rename = "disable-shulker-placing")]
    pub disable_shulker_placing: bool,
    /// Disable dispensers from placing shulker boxes.
    #[serde(default, rename = "disable-shulker-dispensing")]
    pub disable_shulker_dispensing: bool,
    /// Close the open shulker GUI when the player moves.
    #[serde(default, rename = "disable-moving-while-open")]
    pub disable_moving_while_open: bool,
    /// Block players from running commands while a shulker is open.
    #[serde(default = "default_true", rename = "disable-commands-while-open")]
    pub disable_commands_while_open: bool,
    /// Protect dropped shulker box items from destruction (cactus, lava, fire, etc.).
    #[serde(default, rename = "undestroyable-shulkers")]
    pub undestroyable_shulkers: bool,
    /// Remove safety UUID tag from shulkers interacted with in creative mode.
    #[serde(default = "default_true", rename = "auto-clear-in-creative")]
    pub auto_clear_in_creative: bool,
    /// Clear contents if a shulker carries an unknown UUID not in the database.
    #[serde(default = "default_true", rename = "delete-invalid-items")]
    pub delete_invalid_items: bool,
    /// Persistent data tag name placed on locked shulker items.
    #[serde(default = "default_nbt_tag", rename = "nbt-tag")]
    pub nbt_tag: String,
    /// Map of blacklisted item rules.
    #[serde(default, rename = "blacklisted-items")]
    pub blacklisted_items: BTreeMap<String, BlacklistedItem>,
    /// World names where non-bypassing players cannot open shulkers.
    #[serde(default, rename = "blacklisted-worlds")]
    pub blacklisted_worlds: Vec<String>,
    /// Database backend settings.
    #[serde(default)]
    pub database: DatabaseConfig,
    /// Automatically remove safety UUID after closing the shulker.
    #[serde(default, rename = "auto-clear-shulkers")]
    pub auto_clear_shulkers: bool,
    /// Safety kill-switch flag.
    #[serde(default = "default_true", rename = "enable-safety")]
    pub enable_safety: bool,
    /// Config schema version.
    #[serde(default)]
    pub version: u32,
}

impl Default for ShulkerConfig {
    fn default() -> Self {
        Self {
            prefix: default_prefix(),
            auto_save_minutes: default_auto_save(),
            enable_obfuscation: false,
            open_cooldown_milliseconds: 0,
            opening_from_inventory: OpeningFromInventoryConfig::default(),
            disable_shulker_opening: false,
            disable_shulker_placing: false,
            disable_shulker_dispensing: false,
            disable_moving_while_open: false,
            disable_commands_while_open: true,
            undestroyable_shulkers: false,
            auto_clear_in_creative: true,
            delete_invalid_items: true,
            nbt_tag: default_nbt_tag(),
            blacklisted_items: BTreeMap::new(),
            blacklisted_worlds: Vec::new(),
            database: DatabaseConfig::default(),
            auto_clear_shulkers: false,
            enable_safety: true,
            version: 13,
        }
    }
}

impl ShulkerConfig {
    /// Returns `true` if `world_name` is listed in `blacklisted-worlds` (case-insensitive).
    #[must_use]
    pub fn is_world_blacklisted(&self, world_name: &str) -> bool {
        let target = world_name.trim().to_ascii_lowercase();
        if target.is_empty() {
            return false;
        }
        self.blacklisted_worlds
            .iter()
            .any(|w| w.trim().eq_ignore_ascii_case(&target))
    }

    /// Returns `true` if `(item_id, custom_name_plain)` matches any `blacklisted-items` rule.
    #[must_use]
    pub fn is_item_blacklisted(&self, item_id: &str, custom_name_plain: Option<&str>) -> bool {
        self.blacklisted_items
            .values()
            .any(|rule| rule.matches(item_id, custom_name_plain))
    }
}

/// Sound + message pair (`open:` and `close:` sections in `messages.yml`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct SoundMessageConfig {
    /// Sound enum name or resource key.
    #[serde(default)]
    pub sound: String,
    /// Chat message sent to player (empty disables).
    #[serde(default)]
    pub message: String,
}

impl SoundMessageConfig {
    /// Returns the normalized Vanilla sound resource key, if enabled.
    #[must_use]
    pub fn sound_id(&self) -> Option<String> {
        normalize_sound_id(&self.sound)
    }
}

/// `messages.yml -> errors` section.
#[derive(Clone, Debug, Deserialize)]
pub struct ErrorMessages {
    /// Missing permission error.
    #[serde(default = "default_err_no_perm", rename = "no-permission")]
    pub no_permission: String,
    /// Player is not holding a shulker box.
    #[serde(default = "default_err_no_shulker", rename = "no-shulker")]
    pub no_shulker: String,
    /// Creative copy detected.
    #[serde(default = "default_err_creative", rename = "creative-copy-item")]
    pub creative_copy_item: String,
    /// Attempted to put a banned item or nested shulker inside.
    #[serde(default = "default_err_banned", rename = "banned-item")]
    pub banned_item: String,
    /// Attempted to open a shulker in a blacklisted world.
    #[serde(default = "default_err_world", rename = "blacklisted-world")]
    pub blacklisted_world: String,
    /// Attempted to run a command while viewing a shulker.
    #[serde(default = "default_err_cmd", rename = "cant-run-commands")]
    pub cant_run_commands: String,
    /// Attempted to move while viewing a shulker.
    #[serde(default = "default_err_move", rename = "moving-disabled")]
    pub moving_disabled: String,
}

impl Default for ErrorMessages {
    fn default() -> Self {
        Self {
            no_permission: default_err_no_perm(),
            no_shulker: default_err_no_shulker(),
            creative_copy_item: default_err_creative(),
            banned_item: default_err_banned(),
            blacklisted_world: default_err_world(),
            cant_run_commands: default_err_cmd(),
            moving_disabled: default_err_move(),
        }
    }
}

/// Parsed representation of `AxShulkers/messages.yml`.
#[derive(Clone, Debug, Deserialize)]
pub struct ShulkerMessages {
    /// Plugin reloaded message.
    #[serde(default = "default_msg_reloaded")]
    pub reloaded: String,
    /// Shulker cleared message.
    #[serde(default = "default_msg_cleared")]
    pub cleared: String,
    /// Cooldown error with `%seconds%`.
    #[serde(default = "default_msg_cooldown")]
    pub cooldown: String,
    /// Open sound & message.
    #[serde(default = "default_open_cfg")]
    pub open: SoundMessageConfig,
    /// Close sound & message.
    #[serde(default = "default_close_cfg")]
    pub close: SoundMessageConfig,
    /// Help lines.
    #[serde(default = "default_help")]
    pub help: Vec<String>,
    /// Default title for unnamed shulker boxes.
    #[serde(default = "default_shulker_title", rename = "shulker-title")]
    pub shulker_title: String,
    /// Error messages.
    #[serde(default)]
    pub errors: ErrorMessages,
    /// Messages schema version.
    #[serde(default)]
    pub version: u32,
}

impl Default for ShulkerMessages {
    fn default() -> Self {
        Self {
            reloaded: default_msg_reloaded(),
            cleared: default_msg_cleared(),
            cooldown: default_msg_cooldown(),
            open: default_open_cfg(),
            close: default_close_cfg(),
            help: default_help(),
            shulker_title: default_shulker_title(),
            errors: ErrorMessages::default(),
            version: 6,
        }
    }
}

/// Combined hot-reloadable configuration bundle.
#[derive(Clone, Debug, Default)]
pub struct LoadedBundle {
    /// Directory configs were loaded from.
    pub config_dir: PathBuf,
    /// Parsed `config.yml`.
    pub config: ShulkerConfig,
    /// Parsed `messages.yml`.
    pub messages: ShulkerMessages,
    /// Non-fatal warnings encountered during loading.
    pub warnings: Vec<String>,
}

impl LoadedBundle {
    /// Resolves the active configuration directory: prefers sibling `../AxShulkers/` when it
    /// contains `config.yml`, otherwise falls back to `data_dir`.
    #[must_use]
    pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
        if let Some(parent) = data_dir.parent() {
            let sibling = parent.join("AxShulkers");
            if sibling.join("config.yml").is_file() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Loads `config.yml` and `messages.yml` from `dir`, falling back to defaults for missing files.
    #[must_use]
    pub fn load_from_dir(dir: &Path) -> Self {
        let mut warnings = Vec::new();
        let config_path = dir.join("config.yml");
        let config = if config_path.is_file() {
            match std::fs::read_to_string(&config_path) {
                Ok(raw) => match serde_yaml::from_str::<ShulkerConfig>(&raw) {
                    Ok(cfg) => cfg,
                    Err(e) => {
                        warnings.push(format!("failed to parse {}: {e}", config_path.display()));
                        ShulkerConfig::default()
                    }
                },
                Err(e) => {
                    warnings.push(format!("failed to read {}: {e}", config_path.display()));
                    ShulkerConfig::default()
                }
            }
        } else {
            warnings.push(format!(
                "missing {}, using defaults",
                config_path.display()
            ));
            ShulkerConfig::default()
        };

        let messages_path = dir.join("messages.yml");
        let messages = if messages_path.is_file() {
            match std::fs::read_to_string(&messages_path) {
                Ok(raw) => match serde_yaml::from_str::<ShulkerMessages>(&raw) {
                    Ok(msg) => msg,
                    Err(e) => {
                        warnings.push(format!("failed to parse {}: {e}", messages_path.display()));
                        ShulkerMessages::default()
                    }
                },
                Err(e) => {
                    warnings.push(format!("failed to read {}: {e}", messages_path.display()));
                    ShulkerMessages::default()
                }
            }
        } else {
            warnings.push(format!(
                "missing {}, using defaults",
                messages_path.display()
            ));
            ShulkerMessages::default()
        };

        Self {
            config_dir: dir.to_path_buf(),
            config,
            messages,
            warnings,
        }
    }

    /// Formats a message with the configured prefix.
    #[must_use]
    pub fn prefixed(&self, body: &str) -> String {
        if body.is_empty() {
            String::new()
        } else {
            format!("{}{body}", self.config.prefix)
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_prefix() -> String {
    "&#CC00FF&lShulkerView &7» ".to_owned()
}

fn default_auto_save() -> u64 {
    5
}

fn default_nbt_tag() -> String {
    "AxShulkers-UUID".to_owned()
}

fn default_db_type() -> String {
    "sqlite".to_owned()
}

fn default_msg_reloaded() -> String {
    "&#33FF33Successfully reloaded plugin!".to_owned()
}

fn default_msg_cleared() -> String {
    "&#33FF33The shulker in your hand have been removed from the database!".to_owned()
}

fn default_msg_cooldown() -> String {
    "&#FF3333You can't open shulkers for another &f%seconds% &#FF3333seconds!".to_owned()
}

fn default_open_cfg() -> SoundMessageConfig {
    SoundMessageConfig {
        sound: "BLOCK_SHULKER_BOX_OPEN".to_owned(),
        message: "&#33FF33You have opened a shulker box!".to_owned(),
    }
}

fn default_close_cfg() -> SoundMessageConfig {
    SoundMessageConfig {
        sound: "BLOCK_SHULKER_BOX_CLOSE".to_owned(),
        message: "&#FF3333You have closed a shulker box!".to_owned(),
    }
}

fn default_help() -> Vec<String> {
    vec![
        " ".to_owned(),
        "&#CC00FF&lShulkerView &7» ".to_owned(),
        " &7- &f/axshulkers reload &7| &#CC00FFReload plugin".to_owned(),
        " &7- &f/axshulkers clear &7| &#CC00FFTurns shulker in hand into a normal one".to_owned(),
        " ".to_owned(),
    ]
}

fn default_shulker_title() -> String {
    "&0Shulker Box".to_owned()
}

fn default_err_no_perm() -> String {
    "&#FF3333You don't have permission to run this command!".to_owned()
}

fn default_err_no_shulker() -> String {
    "&#FF3333You are not holding a shulker box or it is already cleared!".to_owned()
}

fn default_err_creative() -> String {
    "&#FF3333It looks like you have copied a shulker box, but no worries, we fixed it for you!"
        .to_owned()
}

fn default_err_banned() -> String {
    "&#FF3333You can't put this item into shulker boxes!".to_owned()
}

fn default_err_world() -> String {
    "&#FF3333You can't open shulkers in this world!".to_owned()
}

fn default_err_cmd() -> String {
    "&#FF3333You can't run commands while a shulker is open!".to_owned()
}

fn default_err_move() -> String {
    "&#FF3333You can't move while a shulker is open!".to_owned()
}
