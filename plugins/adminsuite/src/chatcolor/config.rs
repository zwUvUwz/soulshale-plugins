//! Configuration loader & serializer with 1:1 parity for `ChatColor2` YAML files:
//! - `config.yml`
//! - `custom-colors.yml`
//! - `groups.yml`
//! - `gui.yml`
//! - `messages.yml`

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::chatcolor::error::{ChatColorError, ChatColorResult};

/// Full loaded configuration bundle for `chatcolor`.
#[derive(Clone, Debug)]
pub struct LoadedBundle {
    /// Directory from which YAML files were loaded (e.g. `plugins/ChatColor2`).
    pub config_dir: PathBuf,
    /// `config.yml` contents.
    pub config: MainConfig,
    /// `custom-colors.yml` mapping (`name` -> raw color string like `&g[...]`).
    pub custom_colors: BTreeMap<String, String>,
    /// `groups.yml` mapping (`group-color-name` -> raw color string).
    pub groups: BTreeMap<String, String>,
    /// `gui.yml` contents.
    pub gui: GuiConfig,
    /// `messages.yml` contents.
    pub messages: MessagesConfig,
    /// Non-fatal warnings encountered during load.
    pub warnings: Vec<String>,
}

impl LoadedBundle {
    /// Resolves the live config directory, preferring sibling `../ChatColor2` when present
    /// so existing lab/production configs & player YAML files are preserved 1:1.
    #[must_use]
    pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
        if let Some(parent) = data_dir.parent() {
            let sibling = parent.join("ChatColor2");
            if sibling.join("config.yml").is_file() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Loads all 5 ChatColor2 YAML files from `dir`. Missing optional files fall back cleanly
    /// to defaults with a warning recorded.
    pub fn load_from_dir(dir: &Path) -> ChatColorResult<Self> {
        let mut warnings = Vec::new();

        let config_path = dir.join("config.yml");
        let config = if config_path.is_file() {
            read_yaml::<MainConfig>(&config_path)?
        } else {
            warnings.push(format!("missing {}; using defaults", config_path.display()));
            MainConfig::default()
        };

        let custom_path = dir.join("custom-colors.yml");
        let custom_colors = if custom_path.is_file() {
            read_yaml_map(&custom_path)?
        } else {
            warnings.push(format!("missing {}; using empty map", custom_path.display()));
            BTreeMap::new()
        };

        let groups_path = dir.join("groups.yml");
        let groups = if groups_path.is_file() {
            read_yaml_map(&groups_path)?
        } else {
            warnings.push(format!("missing {}; using empty map", groups_path.display()));
            BTreeMap::new()
        };

        let gui_path = dir.join("gui.yml");
        let gui = if gui_path.is_file() {
            read_yaml::<GuiConfig>(&gui_path)?
        } else {
            warnings.push(format!("missing {}; using defaults", gui_path.display()));
            GuiConfig::default()
        };

        let messages_path = dir.join("messages.yml");
        let messages = if messages_path.is_file() {
            read_yaml::<MessagesConfig>(&messages_path)?
        } else {
            warnings.push(format!("missing {}; using defaults", messages_path.display()));
            MessagesConfig::default()
        };

        Ok(Self {
            config_dir: dir.to_path_buf(),
            config,
            custom_colors,
            groups,
            gui,
            messages,
            warnings,
        })
    }

    /// Looks up a custom color by name (case-insensitive, ignoring optional leading `%`).
    #[must_use]
    pub fn get_custom_color(&self, name: &str) -> Option<(&str, &str)> {
        let key = name.trim().trim_start_matches('%');
        self.custom_colors
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// Looks up a group color by name (case-insensitive).
    #[must_use]
    pub fn get_group_color(&self, name: &str) -> Option<(&str, &str)> {
        let key = name.trim();
        self.groups
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// Returns the players directory (`<config_dir>/players`).
    #[must_use]
    pub fn players_dir(&self) -> PathBuf {
        self.config_dir.join("players")
    }
}

/// Top-level `config.yml` schema matching ChatColor2 1.16.1.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct MainConfig {
    /// Plugin config version string.
    pub version: String,
    /// Metrics toggle.
    pub stats: bool,
    /// Storage backend section.
    pub storage: StorageConfig,
    /// Behavior settings section.
    pub settings: SettingsConfig,
    /// Chat placeholder tokens (e.g. `["[item]"]`) preserved uncolored or skipped.
    pub placeholders: Vec<String>,
    /// Global default color block.
    pub default: DefaultColorConfig,
}

impl Default for MainConfig {
    fn default() -> Self {
        Self {
            version: "1.16.1".to_owned(),
            stats: true,
            storage: StorageConfig::default(),
            settings: SettingsConfig::default(),
            placeholders: vec![
                "[item]".to_owned(),
                "[inv]".to_owned(),
                "[ender]".to_owned(),
                "[pos]".to_owned(),
            ],
            default: DefaultColorConfig::default(),
        }
    }
}

/// `storage:` section of `config.yml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct StorageConfig {
    /// Storage backend type (`yaml` or `sql`).
    #[serde(rename = "type")]
    pub storage_type: String,
    /// SQL database credentials (kept for 1:1 round-trip parity).
    pub database: DatabaseConfig,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            storage_type: "yaml".to_owned(),
            database: DatabaseConfig::default(),
        }
    }
}

/// `storage.database:` section of `config.yml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct DatabaseConfig {
    /// Hostname or IP.
    pub address: String,
    /// Port number.
    pub port: u16,
    /// Database name.
    pub name: String,
    /// Username.
    pub user: String,
    /// Password.
    pub password: String,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            address: "localhost".to_owned(),
            port: 3306,
            name: "chatcolor_db".to_owned(),
            user: "database_user".to_owned(),
            password: "database_password".to_owned(),
        }
    }
}

/// `settings:` section of `config.yml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct SettingsConfig {
    /// Chat event priority (`LOWEST`, `LOW`, `NORMAL`, `HIGH`, `HIGHEST`).
    pub event_priority: String,
    /// Auto-save toggle.
    pub auto_save: bool,
    /// Auto-save interval in minutes.
    pub save_interval: u64,
    /// Whether player color overrides existing color codes in chat.
    pub color_override: bool,
    /// Notify target player when an admin changes their color.
    pub notify_others: bool,
    /// Send join color message.
    pub join_message: bool,
    /// Confirmation timeout in seconds.
    pub confirm_timeout: u64,
    /// Default color code string (e.g. `&f`).
    pub default_color: String,
    /// Primary command name.
    pub command_name: String,
    /// Force group colors over player-selected color.
    pub force_group_colors: bool,
    /// Enable default color fallback.
    pub default_color_enabled: bool,
    /// Whether bare `/chatcolor` opens GUI instead of printing usage.
    pub command_opens_gui: bool,
    /// Ignore messages beginning with symbol prefixes (`/`, `!`, etc.).
    pub ignore_symbol_prefixes: bool,
    /// Remove inaccessible colors from players automatically.
    pub remove_inaccessible_colors: bool,
}

impl Default for SettingsConfig {
    fn default() -> Self {
        Self {
            event_priority: "LOWEST".to_owned(),
            auto_save: true,
            save_interval: 10,
            color_override: false,
            notify_others: true,
            join_message: true,
            confirm_timeout: 15,
            default_color: "&f".to_owned(),
            command_name: "chatcolor".to_owned(),
            force_group_colors: true,
            default_color_enabled: true,
            command_opens_gui: false,
            ignore_symbol_prefixes: true,
            remove_inaccessible_colors: false,
        }
    }
}

/// `default:` section of `config.yml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct DefaultColorConfig {
    /// Numeric default code stored in player YAML (`default-code`).
    pub code: i64,
    /// Default color string (`&f`).
    pub color: String,
}

impl Default for DefaultColorConfig {
    fn default() -> Self {
        Self {
            code: 1,
            color: "&f".to_owned(),
        }
    }
}

/// Top-level `gui.yml` schema matching ChatColor2 1.16.1.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GuiConfig {
    /// Shared GUI configuration block (`config:`).
    pub config: GuiGeneralConfig,
    /// All named GUI inventories (e.g. `main`, `custom`).
    #[serde(flatten)]
    pub inventories: BTreeMap<String, GuiInventoryDef>,
}

/// `config:` section inside `gui.yml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct GuiGeneralConfig {
    /// Name of the main inventory opened by `/chatcolor gui`.
    pub main_inventory: String,
    /// Sound played on selection.
    pub select_sound: String,
    /// Sound played on error / no permission.
    pub error_sound: String,
    /// Filler glass/item material.
    pub filler_item_material: String,
    /// No-permission replacement item config.
    pub no_permission_item: GuiNoPermItem,
    /// Color item lore status texts.
    pub color: GuiColorText,
    /// Modifier item lore status texts and materials.
    pub modifier: GuiModifierText,
}

impl Default for GuiGeneralConfig {
    fn default() -> Self {
        Self {
            main_inventory: "main".to_owned(),
            select_sound: "ENTITY_EXPERIENCE_ORB_PICKUP".to_owned(),
            error_sound: "ENTITY_BLAZE_HURT".to_owned(),
            filler_item_material: "LIGHT_BLUE_STAINED_GLASS_PANE".to_owned(),
            no_permission_item: GuiNoPermItem::default(),
            color: GuiColorText::default(),
            modifier: GuiModifierText::default(),
        }
    }
}

/// `config.no-permission-item:` in `gui.yml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct GuiNoPermItem {
    /// Material name or `"COPY"` to preserve the original material.
    pub material: String,
    /// Lore lines appended when the player lacks permission.
    pub lore: Vec<String>,
}

impl Default for GuiNoPermItem {
    fn default() -> Self {
        Self {
            material: "BARRIER".to_owned(),
            lore: vec![String::new(), "&cNo permission".to_owned()],
        }
    }
}

/// `config.color:` in `gui.yml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct GuiColorText {
    /// Text shown when the color is currently selected.
    pub selected_text: String,
    /// Text shown when the color is not selected.
    pub unselected_text: String,
}

impl Default for GuiColorText {
    fn default() -> Self {
        Self {
            selected_text: "&aSelected".to_owned(),
            unselected_text: "&eClick to Select".to_owned(),
        }
    }
}

/// `config.modifier:` in `gui.yml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct GuiModifierText {
    /// Text shown when modifier is active.
    pub selected_text: String,
    /// Text shown when modifier is inactive.
    pub unselected_text: String,
    /// Material shown when modifier is active.
    pub selected_material: String,
    /// Material shown when modifier is inactive.
    pub unselected_material: String,
}

impl Default for GuiModifierText {
    fn default() -> Self {
        Self {
            selected_text: "&aActive".to_owned(),
            unselected_text: "&cInactive".to_owned(),
            selected_material: "LIME_DYE".to_owned(),
            unselected_material: "GRAY_DYE".to_owned(),
        }
    }
}

/// A named inventory definition inside `gui.yml` (e.g. `main`, `custom`).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct GuiInventoryDef {
    /// Inventory title (supports `&` color codes).
    pub title: String,
    /// Inventory size (multiple of 9, 9..=54).
    pub size: u32,
    /// Whether empty slots are filled with `filler-item-material`.
    pub fill_empty_slots: bool,
    /// `STATIC` or `DYNAMIC`.
    pub inventory_type: String,
    /// Slot -> item definitions.
    pub items: BTreeMap<u32, GuiItemDef>,
}

impl Default for GuiInventoryDef {
    fn default() -> Self {
        Self {
            title: "&9Color Picker GUI".to_owned(),
            size: 45,
            fill_empty_slots: true,
            inventory_type: "STATIC".to_owned(),
            items: BTreeMap::new(),
        }
    }
}

impl GuiInventoryDef {
    /// Returns row count clamped to Minecraft's valid chest range `1..=6`.
    #[must_use]
    pub fn rows(&self) -> u32 {
        (self.size / 9).clamp(1, 6)
    }

    /// Returns `true` when `inventory-type` is `DYNAMIC`.
    #[must_use]
    pub fn is_dynamic(&self) -> bool {
        self.inventory_type.eq_ignore_ascii_case("DYNAMIC")
    }
}

/// An item entry under `<inventory>.items.<slot>` in `gui.yml`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct GuiItemDef {
    /// `COLOUR`, `MODIFIER`, `INVENTORY`, or `FILLER`.
    #[serde(rename = "type")]
    pub item_type: String,
    /// Color code / `%custom-name` / modifier char / target inventory name.
    #[serde(deserialize_with = "deserialize_scalar_to_string")]
    pub data: String,
    /// Optional explicit display name.
    pub name: Option<String>,
    /// Optional material name.
    pub material: Option<String>,
    /// Optional always-shown lore lines.
    pub lore: Vec<String>,
    /// Optional lore shown when player lacks permission.
    pub no_permission_lore: Vec<String>,
}

fn deserialize_scalar_to_string<'de, D>(deserializer: D) -> std::result::Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let val = serde_yaml::Value::deserialize(deserializer)?;
    Ok(match val {
        serde_yaml::Value::Null => String::new(),
        serde_yaml::Value::String(s) => s,
        serde_yaml::Value::Number(n) => n.to_string(),
        serde_yaml::Value::Bool(b) => b.to_string(),
        other => format!("{other:?}"),
    })
}

/// Full `messages.yml` schema matching ChatColor2 1.16.1 key-for-key.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct MessagesConfig {
    /// Startup log lines.
    pub startup: Vec<String>,
    /// Shutdown log line.
    pub shutdown: String,
    /// Metrics enabled message.
    pub metrics_enabled: String,
    /// Metrics disabled message.
    pub metrics_disabled: String,
    /// Placeholder hook enabled message.
    pub placeholders_enabled: String,
    /// Placeholder hook disabled message.
    pub placeholders_disabled: String,
    /// Legacy MC detected message.
    pub legacy_detected: String,

    /// General message prefix.
    pub prefix: String,
    /// Command exists message.
    pub command_exists: String,
    /// Label for "Colors".
    pub colors: String,
    /// Label for "Modifiers".
    pub modifiers: String,

    /// Not enough arguments.
    pub not_enough_args: String,
    /// Too many arguments.
    pub too_many_args: String,
    /// Player not joined.
    pub player_not_joined: String,
    /// No permissions.
    pub no_permissions: String,
    /// No permission for specific color.
    pub no_color_perms: String,
    /// No permission for specific modifier.
    pub no_mod_perms: String,
    /// Invalid color message.
    pub invalid_color: String,
    /// Invalid modifier message.
    pub invalid_modifier: String,
    /// Invalid command message.
    pub invalid_command: String,
    /// Invalid setting message.
    pub invalid_setting: String,
    /// Needs boolean message.
    pub needs_boolean: String,
    /// Needs number message.
    pub needs_number: String,
    /// Current color message.
    pub current_color: String,
    /// Set own color message.
    pub set_own_color: String,
    /// Set others color message.
    pub set_others_color: String,
    /// Target notification when someone else sets their color.
    pub player_set_your_color: String,
    /// Reloaded configs message.
    pub reloaded_messages: String,
    /// Available colors header.
    pub available_colors: String,
    /// Modifier not present message.
    pub modifier_not_in_color: String,
    /// Modifier already present message.
    pub modifier_already_in_color: String,
    /// No hex permission message.
    pub no_hex_permissions: String,
    /// Hex access message.
    pub hex_access: String,
    /// No hex support message.
    pub no_hex_support: String,
    /// Cannot modify custom color message.
    pub cannot_modify_custom_color: String,
    /// No custom color permission message.
    pub no_custom_color_permissions: String,
    /// Invalid custom color message.
    pub invalid_custom_color: String,
    /// Custom color exists message.
    pub custom_color_exists: String,
    /// Custom colors list header.
    pub custom_colors_list: String,
    /// Custom color list line format.
    pub custom_color_format: String,
    /// Custom color added message.
    pub custom_color_added: String,
    /// Custom color removed message.
    pub custom_color_removed: String,
    /// Color cleared message.
    pub color_cleared: String,
    /// Reset warning message.
    pub reset_warning: String,
    /// Help info header.
    pub help_info_message: String,
    /// Help plugin page link.
    pub help_plugin_page: String,
    /// Help wiki link.
    pub help_wiki_link: String,
    /// Player paused message.
    pub player_paused: String,
    /// Player unpaused message.
    pub player_unpaused: String,

    /// Group color exists.
    pub group_color_exists: String,
    /// Group color not exists.
    pub group_color_not_exists: String,
    /// Using group color message.
    pub using_group_color: String,
    /// Added group color message.
    pub added_group_color: String,
    /// Removed group color message.
    pub removed_group_color: String,
    /// Group color list header.
    pub group_color_list: String,
    /// Group color list line format.
    pub group_color_format: String,

    /// Confirmation prompt.
    pub confirm_are_you_sure: String,
    /// Confirmation finalise line.
    pub confirm_finalise: String,
    /// Did not confirm in time.
    pub did_not_confirm: String,
    /// Already confirming.
    pub already_confirming: String,
    /// Nothing to confirm.
    pub nothing_to_confirm: String,
    /// Already set value.
    pub already_set: String,
    /// Setting current value display.
    pub is_currently: String,
    /// Setting new value display.
    pub to_change: String,
    /// Setting change success.
    pub change_success: String,
    /// Configs reset success.
    pub configs_reset: String,

    /// Invalid GUI message.
    pub invalid_gui: String,
    /// GUI error message.
    pub gui_error: String,
    /// GUI unavailable label.
    pub gui_unavailable: String,
    /// GUI available label.
    pub gui_available: String,
    /// Click to run command label.
    pub click_to_run: String,

    /// Color display names.
    pub black: String,
    /// Dark Blue display name.
    pub dark_blue: String,
    /// Dark Green display name.
    pub dark_green: String,
    /// Dark Aqua display name.
    pub dark_aqua: String,
    /// Dark Red display name.
    pub dark_red: String,
    /// Dark Purple display name.
    pub dark_purple: String,
    /// Gold display name.
    pub gold: String,
    /// Gray display name.
    pub gray: String,
    /// Dark Gray display name.
    pub dark_gray: String,
    /// Blue display name.
    pub blue: String,
    /// Green display name.
    pub green: String,
    /// Aqua display name.
    pub aqua: String,
    /// Red display name.
    pub red: String,
    /// Light Purple display name.
    pub light_purple: String,
    /// Yellow display name.
    pub yellow: String,
    /// White display name.
    pub white: String,
    /// Default display name.
    pub default: String,

    /// Modifier display names.
    pub obfuscated: String,
    /// Bold display name.
    pub bold: String,
    /// Strikethrough display name.
    pub strikethrough: String,
    /// Underlined display name.
    pub underlined: String,
    /// Italic display name.
    pub italic: String,

    /// Database messages kept for 1:1 translation parity.
    pub failed_to_initialise_db: String,
    /// DB connect failure.
    pub failed_to_connect_to_db: String,
    /// DB create failure.
    pub failed_to_create_db: String,
    /// Table create failure.
    pub failed_to_create_table: String,
    /// Player load failure.
    pub failed_to_load_player_data: String,
    /// Player create failure.
    pub failed_to_create_new_player: String,
    /// Player save failure.
    pub failed_to_save_player_data: String,
    /// DB close failure.
    pub failed_to_close_connection: String,
    /// DB initialised message.
    pub db_initialised_successfully: String,
    /// Missing DB section message.
    pub missing_db_config_section: String,
    /// DB still connecting message.
    pub db_still_connecting: String,
    /// Player YAML load failure.
    pub failed_to_load_player_file: String,
}

impl Default for MessagesConfig {
    fn default() -> Self {
        Self {
            startup: vec![
                "ChatColor 2 Version &b[version] &ehas been &aenabled&e.".to_owned(),
                "Current update: &b[version-description]".to_owned(),
            ],
            shutdown: "ChatColor 2 Version &b[version] &ehas been &cdisabled&e.".to_owned(),
            metrics_enabled: "&bMetrics &eis &aenabled &efor this plugin.".to_owned(),
            metrics_disabled: "&bMetrics &eis &cdisabled &efor this plugin.".to_owned(),
            placeholders_enabled: "&bPlaceholderAPI has been &ahooked&b.".to_owned(),
            placeholders_disabled: "&bPlaceholderAPI not found, placeholders &cwill not be available&b.".to_owned(),
            legacy_detected: "&bLegacy Minecraft version detected, hex colours &cwill not be available&b.".to_owned(),
            prefix: "&g[#ffadad,#ffd6a5,#fdffb6,#caffbf,#9bf6ff,#a0c4ff,#bdb2ff,#ffc6ff]ChatColor &7&l> &e".to_owned(),
            command_exists: "&cThat command already exists!".to_owned(),
            colors: "Colors".to_owned(),
            modifiers: "Modifiers".to_owned(),
            not_enough_args: "&cNot enough arguments!".to_owned(),
            too_many_args: "&cToo many arguments!".to_owned(),
            player_not_joined: "&cThat player has not joined yet!".to_owned(),
            no_permissions: "&cYou don't have permission to use that command.".to_owned(),
            no_color_perms: "&cYou don't have permissions for: &f[color]&e.".to_owned(),
            no_mod_perms: "&cYou don't have permissions for: &f[modifier]&r&e.".to_owned(),
            invalid_color: "&cInvalid color: &e[color]&c.".to_owned(),
            invalid_modifier: "&cInvalid modifier: &e[modifier]&r&c.".to_owned(),
            invalid_command: "&cThat is an invalid command!".to_owned(),
            invalid_setting: "&cInvalid setting: &e[setting].".to_owned(),
            needs_boolean: "&cThat setting requires a boolean! &eUse either &atrue &eor &cfalse".to_owned(),
            needs_number: "&cThat setting requires a number!".to_owned(),
            current_color: "Your color is currently: [color-name]&e!".to_owned(),
            set_own_color: "Set your color to: [color-name]&e!".to_owned(),
            set_others_color: "Set &c[player]'s &ecolor to: [color-name]&e!".to_owned(),
            player_set_your_color: "&c[player] &eset your color to: [color-name]&e!".to_owned(),
            reloaded_messages: "Reloaded configs!".to_owned(),
            available_colors: "Available colors and modifiers:".to_owned(),
            modifier_not_in_color: "&cThat modifier is not in your color.".to_owned(),
            modifier_already_in_color: "&cThat modifier is already in your color.".to_owned(),
            no_hex_permissions: "&cYou don't have permission to use hex codes.".to_owned(),
            hex_access: "&eYou have access to hex codes.".to_owned(),
            no_hex_support: "&cHex colours are not supported on Minecraft versions less than 1.16.".to_owned(),
            cannot_modify_custom_color: "&cYou cannot modify a custom color.".to_owned(),
            no_custom_color_permissions: "&cYou don't have permission to use that custom color.".to_owned(),
            invalid_custom_color: "&cThat custom color does not exist.".to_owned(),
            custom_color_exists: "&cThat custom color already exists.".to_owned(),
            custom_colors_list: "&eValid custom colors:".to_owned(),
            custom_color_format: " &7- [color][color-name]".to_owned(),
            custom_color_added: "Added a custom color, [color][color-name]&e.".to_owned(),
            custom_color_removed: "Removed a custom color, [color][color-name]&e.".to_owned(),
            color_cleared: "Your color has been cleared.".to_owned(),
            reset_warning: "&c&lWarning: This will reset all ChatColor configs.".to_owned(),
            help_info_message: "Please see the following links for plugin support:".to_owned(),
            help_plugin_page: " &7- &eSpigot: &bhttps://www.spigotmc.org/resources/chatcolor.22692/".to_owned(),
            help_wiki_link: " &7- &eWiki: &bhttps://github.com/MCSulphate/ChatColor2/wiki".to_owned(),
            player_paused: "Your chat colour has been paused. Run the command again to unpause.".to_owned(),
            player_unpaused: "Your chat colour has been unpaused.".to_owned(),
            group_color_exists: "&cThat group color already exists!".to_owned(),
            group_color_not_exists: "&cThat group color does not exist!".to_owned(),
            using_group_color: "&cYou have been set to a group chat color, and cannot change it.".to_owned(),
            added_group_color: "Added the group color &bchatcolor.group.[color-name]&e, it looks like this: [color]Message&e.".to_owned(),
            removed_group_color: "Removed the group color &bchatcolor.group.[color-name]&e.".to_owned(),
            group_color_list: "Here is a list of all group colors:".to_owned(),
            group_color_format: " &7- &echatcolor.group.[color][color-name]".to_owned(),
            confirm_are_you_sure: "Are you sure you want to do that?".to_owned(),
            confirm_finalise: "Type &c/chatcolor confirm &eto confirm.".to_owned(),
            did_not_confirm: "&cYou did not confirm in time. &eNothing has been changed.".to_owned(),
            already_confirming: "&cYou already have a pending confirmation.".to_owned(),
            nothing_to_confirm: "&cYou have nothing to confirm!".to_owned(),
            already_set: "&cThat value is already set!".to_owned(),
            is_currently: "&c[setting] &eis currently: &c[value]".to_owned(),
            to_change: "You are changing it to: &c[value]".to_owned(),
            change_success: "Success! &b[setting] &ehas been set to &b[value]&e.".to_owned(),
            configs_reset: "Configs reset!".to_owned(),
            invalid_gui: "&cTried to open a non-existent GUI ([name]), please report this to an admin.".to_owned(),
            gui_error: "&cAn error occurred trying to open GUI [name], please report this to an admin.".to_owned(),
            gui_unavailable: "&cUnavailable".to_owned(),
            gui_available: "&aAvailable".to_owned(),
            click_to_run: "&eClick to run command".to_owned(),
            black: "Black".to_owned(),
            dark_blue: "Dark Blue".to_owned(),
            dark_green: "Dark Green".to_owned(),
            dark_aqua: "Dark Aqua".to_owned(),
            dark_red: "Dark Red".to_owned(),
            dark_purple: "Dark Purple".to_owned(),
            gold: "Gold".to_owned(),
            gray: "Gray".to_owned(),
            dark_gray: "Dark Gray".to_owned(),
            blue: "Blue".to_owned(),
            green: "Green".to_owned(),
            aqua: "Aqua".to_owned(),
            red: "Red".to_owned(),
            light_purple: "Light Purple".to_owned(),
            yellow: "Yellow".to_owned(),
            white: "White".to_owned(),
            default: "Default".to_owned(),
            obfuscated: "Obfuscated".to_owned(),
            bold: "Bold".to_owned(),
            strikethrough: "Strikethrough".to_owned(),
            underlined: "Underlined".to_owned(),
            italic: "Italic".to_owned(),
            failed_to_initialise_db: "&cFailed to initialise the database. Colors will not be saved.".to_owned(),
            failed_to_connect_to_db: "&cFailed to connect to the database, please check your settings: [error]".to_owned(),
            failed_to_create_db: "&cFailed to create the CC2 database: [error]".to_owned(),
            failed_to_create_table: "&cFailed to create the data table: [error]".to_owned(),
            failed_to_load_player_data: "&cFailed to fetch player data from the database: [error]".to_owned(),
            failed_to_create_new_player: "&cFailed to create new player data for [player], their color may not save.".to_owned(),
            failed_to_save_player_data: "&cFailed to save player data: [error]".to_owned(),
            failed_to_close_connection: "&cFailed to close database connection: [error]".to_owned(),
            db_initialised_successfully: "Successfully initialised SQL database.".to_owned(),
            missing_db_config_section: "The database config section is missing, please delete config.yml and restart the server.".to_owned(),
            db_still_connecting: "Tried to fetch player data whilst the database is connecting.".to_owned(),
            failed_to_load_player_file: "Failed to load player data from file.".to_owned(),
        }
    }
}

impl MessagesConfig {
    /// Prepends the configured prefix to a message body.
    #[must_use]
    pub fn with_prefix(&self, body: &str) -> String {
        format!("{}{body}", self.prefix)
    }

    /// Returns the localized display name for a standard legacy color code (`0`..`f`).
    #[must_use]
    pub fn color_name(&self, code: char) -> &str {
        match code.to_ascii_lowercase() {
            '0' => &self.black,
            '1' => &self.dark_blue,
            '2' => &self.dark_green,
            '3' => &self.dark_aqua,
            '4' => &self.dark_red,
            '5' => &self.dark_purple,
            '6' => &self.gold,
            '7' => &self.gray,
            '8' => &self.dark_gray,
            '9' => &self.blue,
            'a' => &self.green,
            'b' => &self.aqua,
            'c' => &self.red,
            'd' => &self.light_purple,
            'e' => &self.yellow,
            'f' => &self.white,
            _ => &self.default,
        }
    }

    /// Returns the localized display name for a modifier code (`k`..`o`).
    #[must_use]
    pub fn modifier_name(&self, code: char) -> &str {
        match code.to_ascii_lowercase() {
            'k' => &self.obfuscated,
            'l' => &self.bold,
            'm' => &self.strikethrough,
            'n' => &self.underlined,
            'o' => &self.italic,
            _ => "",
        }
    }
}

fn read_yaml<T: for<'de> Deserialize<'de>>(path: &Path) -> ChatColorResult<T> {
    let raw = fs::read_to_string(path).map_err(|source| ChatColorError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    serde_yaml::from_str(&raw).map_err(|source| ChatColorError::Yaml {
        path: path.to_path_buf(),
        source,
    })
}

fn read_yaml_map(path: &Path) -> ChatColorResult<BTreeMap<String, String>> {
    let raw = fs::read_to_string(path).map_err(|source| ChatColorError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.lines().all(|l| l.trim().is_empty() || l.trim_start().starts_with('#')) {
        return Ok(BTreeMap::new());
    }
    let val: serde_yaml::Value = serde_yaml::from_str(trimmed).map_err(|source| ChatColorError::Yaml {
        path: path.to_path_buf(),
        source,
    })?;
    match val {
        serde_yaml::Value::Null => Ok(BTreeMap::new()),
        serde_yaml::Value::Mapping(map) => {
            let mut out = BTreeMap::new();
            for (k, v) in map {
                if let (Some(key), Some(val_s)) = (k.as_str(), v.as_str()) {
                    out.insert(key.to_owned(), val_s.to_owned());
                }
            }
            Ok(out)
        }
        _ => Err(ChatColorError::Config(format!(
            "expected YAML mapping in {}",
            path.display()
        ))),
    }
}
