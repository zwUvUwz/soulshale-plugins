//! 1:1 FancyGlow `config.yml` loader with sibling `../FancyGlow/` discovery and fallback to
//! `data_dir()`.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use soulshale_plugin::Text;

use crate::color::GlowColor;

/// Complete parsed configuration matching `FancyGlow-2.10.3` `config.yml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlowConfig {
    /// Config schema version (`config-version`, default 6).
    pub config_version: u32,
    /// Persist active glow mode across disconnects/relogs (`Persistent_Mode`).
    pub persistent_mode: bool,
    /// Rainbow color step period in server ticks (`Rainbow_Update_Interval`, min 1).
    pub rainbow_update_interval: u64,
    /// Flashing visibility toggle period in server ticks (`Flashing_Update_Interval`, min 1).
    pub flashing_update_interval: u64,
    /// Whether bare `/glow` opens the built-in GUI (`Open_Glow_Menu`).
    pub open_glow_menu: bool,
    /// Whether flashing and rainbow modes may be combined (`Flash_Rainbow`).
    pub flash_rainbow: bool,
    /// Update notification flag (`Notify_Updates`).
    pub notify_updates: bool,
    /// Auto-tag compatibility toggle (`Auto_Tag`).
    pub auto_tag: bool,
    /// Worlds where glowing is forbidden (`Disabled_Worlds`).
    pub disabled_worlds: Vec<String>,
    /// All localized MiniMessage strings (`Messages`).
    pub messages: MessagesConfig,
    /// Built-in chest GUI configuration (`Inventory`).
    pub inventory: InventoryConfig,
    /// Command usage formatting (`COMMAND_MANAGER.USAGE`).
    pub command_usage: CommandUsageConfig,
}

impl Default for GlowConfig {
    fn default() -> Self {
        Self {
            config_version: 6,
            persistent_mode: true,
            rainbow_update_interval: 10,
            flashing_update_interval: 6,
            open_glow_menu: true,
            flash_rainbow: false,
            notify_updates: true,
            auto_tag: false,
            disabled_worlds: Vec::new(),
            messages: MessagesConfig::default(),
            inventory: InventoryConfig::default(),
            command_usage: CommandUsageConfig::default(),
        }
    }
}

impl GlowConfig {
    /// Returns `true` if `world_name` matches any entry in `disabled_worlds` (case-insensitive).
    #[must_use]
    pub fn is_world_disabled(&self, world_name: &str) -> bool {
        if world_name.is_empty() {
            return false;
        }
        self.disabled_worlds
            .iter()
            .any(|w| w.eq_ignore_ascii_case(world_name))
    }

    /// Returns the configured MiniMessage display name for `color` from `Inventory.Items`.
    #[must_use]
    pub fn color_display_mini(&self, color: GlowColor) -> &str {
        self.inventory.items.name_for(color)
    }
}

/// All message strings under `Messages:` in `FancyGlow/config.yml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessagesConfig {
    pub no_permission: String,
    pub reload_message: String,
    pub enable_glow: String,
    pub disable_glow: String,
    pub enable_flashing: String,
    pub disable_flashing: String,
    pub enable_rainbow: String,
    pub disable_rainbow: String,
    pub disable_usage: String,
    pub disable_glow_others: String,
    pub disable_glow_everyone: String,
    pub not_glowing: String,
    pub not_valid_color: String,
    pub color_command_usage: String,
    pub color_set_command_usage: String,
    pub unknown_target: String,
    pub target_not_glowing: String,
    pub invalid_sub_command: String,
    pub color_already_selected: String,
    pub flashing_with_rainbow: String,
    pub disabled_world_message: String,
    pub glow_status_false: String,
    pub glow_status_true: String,
    pub glow_status_none: String,
    pub message_not_found: String,
}

impl Default for MessagesConfig {
    fn default() -> Self {
        Self {
            no_permission: "<red>You do not have permission to perform this!".to_owned(),
            reload_message: "<blue>Plugin configuration file reloaded successfully!".to_owned(),
            enable_glow: "<green>Glow successfully enabled!".to_owned(),
            disable_glow: "<red>Glow successfully disabled!".to_owned(),
            enable_flashing: "<green>Flashing mode has been enabled!".to_owned(),
            disable_flashing: "<red>Flashing has been disabled!".to_owned(),
            enable_rainbow: "<green>Rainbow mode has been enabled!".to_owned(),
            disable_rainbow: "<red>Rainbow mode has been disabled!".to_owned(),
            disable_usage: "<red>Incorrect command usage! Use /glow disable <player>.".to_owned(),
            disable_glow_others: "<red>Disabled glow of %player_name%!".to_owned(),
            disable_glow_everyone: "<red>Disabled glow of everyone online!".to_owned(),
            not_glowing: "<red>You are not currently glowing!".to_owned(),
            not_valid_color: "<red>Not a valid glow color!".to_owned(),
            color_command_usage: "<red>Incorrect command usage! Use /glow color <color>."
                .to_owned(),
            color_set_command_usage:
                "<red>Incorrect command usage! Use /glow set <player> <color>.".to_owned(),
            unknown_target: "<red>Player %player_name% is not online!".to_owned(),
            target_not_glowing: "<red>Target is not glowing!".to_owned(),
            invalid_sub_command: "<red>Unknown sub-command \"%sub_command%\".".to_owned(),
            color_already_selected: "<red>You already have selected that color.".to_owned(),
            flashing_with_rainbow: "<red>Rainbow and Flashing combined is disabled.".to_owned(),
            disabled_world_message: "<red>Glow is disabled in this world!".to_owned(),
            glow_status_false: "<red>Not glowing! ❌".to_owned(),
            glow_status_true: "<green>Glowing! ✔</green>".to_owned(),
            glow_status_none: "NONE".to_owned(),
            message_not_found: "Message not found in messages enum.".to_owned(),
        }
    }
}

/// GUI inventory configuration under `Inventory:` in `FancyGlow/config.yml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InventoryConfig {
    /// Menu title (MiniMessage).
    pub title: String,
    /// Display names and lore for all 16 color buttons.
    pub items: InventoryItemsConfig,
    /// Filler background pane settings.
    pub filler: FillerConfig,
    /// Status / disable button settings.
    pub status: StatusItemConfig,
    /// Rainbow mode button settings.
    pub rainbow: SpecialItemConfig,
    /// Flashing mode button settings.
    pub flashing: SpecialItemConfig,
}

impl Default for InventoryConfig {
    fn default() -> Self {
        Self {
            title: "<dark_red>Select a glow color!".to_owned(),
            items: InventoryItemsConfig::default(),
            filler: FillerConfig::default(),
            status: StatusItemConfig::default(),
            rainbow: SpecialItemConfig {
                slot: 39,
                name: "<rainbow>Rainbow Mode!</rainbow>".to_owned(),
                lore: vec!["<#9e8fff>Click to enable rainbow mode!</#9e8fff>".to_owned()],
                texture: String::new(),
            },
            flashing: SpecialItemConfig {
                slot: 40,
                name: "<gradient:#d6d6d6:#b6b6b6:#9f9f9f:#ececec>Flashing Mode!</gradient>"
                    .to_owned(),
                lore: vec!["<#9e8fff>Click to enable flashing mode!</#9e8fff>".to_owned()],
                texture: String::new(),
            },
        }
    }
}

/// Configured display names for all 16 colors in `Inventory.Items`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InventoryItemsConfig {
    pub red: String,
    pub gold: String,
    pub blue: String,
    pub aqua: String,
    pub green: String,
    pub white: String,
    pub yellow: String,
    pub gray: String,
    pub black: String,
    pub dark_red: String,
    pub pink: String,
    pub purple: String,
    pub dark_aqua: String,
    pub dark_blue: String,
    pub dark_gray: String,
    pub dark_green: String,
    pub color_lore: String,
}

impl Default for InventoryItemsConfig {
    fn default() -> Self {
        Self {
            red: "<red>Red</red>".to_owned(),
            gold: "<gold>Gold</gold>".to_owned(),
            blue: "<blue>Blue</blue>".to_owned(),
            aqua: "<aqua>Aqua</aqua>".to_owned(),
            green: "<green>Green</green>".to_owned(),
            white: "<white>White</white>".to_owned(),
            yellow: "<yellow>Yellow</yellow>".to_owned(),
            gray: "<color:#bdbdbd>Gray</color>".to_owned(),
            black: "<color:#454545>Black</color>".to_owned(),
            dark_red: "<dark_red>Dark Red</dark_red>".to_owned(),
            pink: "<light_purple>Pink</light_purple>".to_owned(),
            purple: "<dark_purple>Purple</dark_purple>".to_owned(),
            dark_aqua: "<dark_aqua>Dark Aqua</dark_aqua>".to_owned(),
            dark_blue: "<dark_blue>Dark Blue</dark_blue>".to_owned(),
            dark_gray: "<color:#919191>Dark Gray</color>".to_owned(),
            dark_green: "<dark_green>Dark Green</dark_green>".to_owned(),
            color_lore: "<color:#737373>Click to select!</color>".to_owned(),
        }
    }
}

impl InventoryItemsConfig {
    /// Returns the configured MiniMessage label for `color`.
    #[must_use]
    pub fn name_for(&self, color: GlowColor) -> &str {
        match color {
            GlowColor::Red => &self.red,
            GlowColor::Gold => &self.gold,
            GlowColor::Blue => &self.blue,
            GlowColor::Aqua => &self.aqua,
            GlowColor::Green => &self.green,
            GlowColor::White => &self.white,
            GlowColor::Yellow => &self.yellow,
            GlowColor::Gray => &self.gray,
            GlowColor::Black => &self.black,
            GlowColor::DarkRed => &self.dark_red,
            GlowColor::LightPurple => &self.pink,
            GlowColor::DarkPurple => &self.purple,
            GlowColor::DarkAqua => &self.dark_aqua,
            GlowColor::DarkBlue => &self.dark_blue,
            GlowColor::DarkGray => &self.dark_gray,
            GlowColor::DarkGreen => &self.dark_green,
        }
    }
}

/// GUI background filler pane configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FillerConfig {
    pub enabled: bool,
    pub material: String,
    pub name: String,
}

impl Default for FillerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            material: "GRAY_STAINED_GLASS_PANE".to_owned(),
            name: "<rainbow>Click on a color!</rainbow>".to_owned(),
        }
    }
}

/// GUI status / disable button configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusItemConfig {
    pub slot: u32,
    pub name: String,
    pub lore_selected: Vec<String>,
    pub lore_click: Vec<String>,
}

impl Default for StatusItemConfig {
    fn default() -> Self {
        Self {
            slot: 41,
            name: "<color:#6effa3>Your glowing status:</color>".to_owned(),
            lore_selected: vec![
                "<white>You currently have selected %mode% <white>glow.".to_owned(),
                "<gray>Click to disable!".to_owned(),
            ],
            lore_click: vec!["<white>Select a glow color!".to_owned()],
        }
    }
}

/// GUI special animated button (Rainbow / Flashing) configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpecialItemConfig {
    pub slot: u32,
    pub name: String,
    pub lore: Vec<String>,
    pub texture: String,
}

/// Command usage formatting under `COMMAND_MANAGER.USAGE`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandUsageConfig {
    pub header: String,
    pub message: String,
    pub prefix: String,
}

impl Default for CommandUsageConfig {
    fn default() -> Self {
        Self {
            header: "<color:#9042f5> <bold>FancyGlow</bold> <gray>‣ <white><required> [optional]"
                .to_owned(),
            message: "<red>Invalid usage of command!".to_owned(),
            prefix: "<red> ".to_owned(),
        }
    }
}

/// Result of loading configuration from disk.
#[derive(Clone, Debug)]
pub struct LoadedConfig {
    /// Parsed configuration (falls back to defaults on missing file or partial YAML).
    pub config: GlowConfig,
    /// Active config directory (`../FancyGlow` if present, else `data_dir`).
    pub config_dir: PathBuf,
    /// Non-fatal parse/load warnings.
    pub warnings: Vec<String>,
}

/// Resolves the FancyGlow configuration directory: prefers sibling `../FancyGlow` when present,
/// falling back to `data_dir`.
#[must_use]
pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
    if let Some(parent) = data_dir.parent() {
        let sibling = parent.join("FancyGlow");
        if sibling.join("config.yml").is_file() || sibling.is_dir() {
            return sibling;
        }
    }
    data_dir.to_path_buf()
}

/// Loads `config.yml` from sibling `../FancyGlow/` (fallback `data_dir`).
#[must_use]
pub fn load_from_disk(data_dir: &Path) -> LoadedConfig {
    let config_dir = resolve_config_dir(data_dir);
    load_from_dir(&config_dir)
}

/// Loads `config.yml` directly from `config_dir` (read-only).
#[must_use]
pub fn load_from_dir(config_dir: &Path) -> LoadedConfig {
    let mut warnings = Vec::new();
    let cfg_path = config_dir.join("config.yml");
    let config = match fs::read_to_string(&cfg_path) {
        Ok(raw) => match parse_config_yaml(&raw) {
            Ok(cfg) => cfg,
            Err(err) => {
                warnings.push(format!("failed to parse {}: {err}", cfg_path.display()));
                GlowConfig::default()
            }
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => GlowConfig::default(),
        Err(err) => {
            warnings.push(format!("failed to read {}: {err}", cfg_path.display()));
            GlowConfig::default()
        }
    };
    LoadedConfig {
        config,
        config_dir: config_dir.to_path_buf(),
        warnings,
    }
}

/// Renders a configured FancyGlow string (MiniMessage by default, with legacy fallback).
#[must_use]
pub fn render_text(raw: &str) -> Text {
    if raw.contains('§') {
        Text::legacy_section(raw)
    } else if raw.contains('<') && raw.contains('>') {
        Text::mini(raw)
    } else if raw.contains('&') {
        Text::legacy(raw)
    } else {
        Text::plain(raw)
    }
}

/// Parses raw `FancyGlow/config.yml` YAML text into [`GlowConfig`].
pub fn parse_config_yaml(raw: &str) -> Result<GlowConfig, serde_yaml::Error> {
    let parsed: RawGlowConfig = serde_yaml::from_str(raw)?;
    Ok(parsed.into_config())
}

// --- Serde raw schema matching FancyGlow-2.10.3 config.yml ---

#[derive(Deserialize, Default)]
struct RawGlowConfig {
    #[serde(rename = "config-version")]
    config_version: Option<u32>,
    #[serde(rename = "Persistent_Mode")]
    persistent_mode: Option<bool>,
    #[serde(rename = "Rainbow_Update_Interval")]
    rainbow_update_interval: Option<u64>,
    #[serde(rename = "Flashing_Update_Interval")]
    flashing_update_interval: Option<u64>,
    #[serde(rename = "Open_Glow_Menu")]
    open_glow_menu: Option<bool>,
    #[serde(rename = "Flash_Rainbow")]
    flash_rainbow: Option<bool>,
    #[serde(rename = "Notify_Updates")]
    notify_updates: Option<bool>,
    #[serde(rename = "Auto_Tag")]
    auto_tag: Option<bool>,
    #[serde(rename = "Disabled_Worlds")]
    disabled_worlds: Option<Vec<String>>,
    #[serde(rename = "Messages")]
    messages: Option<RawMessages>,
    #[serde(rename = "Inventory")]
    inventory: Option<RawInventory>,
    #[serde(rename = "COMMAND_MANAGER")]
    command_manager: Option<RawCommandManager>,
}

#[derive(Deserialize, Default)]
struct RawMessages {
    #[serde(rename = "No_Permission")]
    no_permission: Option<String>,
    #[serde(rename = "Reload_Message")]
    reload_message: Option<String>,
    #[serde(rename = "Enable_Glow")]
    enable_glow: Option<String>,
    #[serde(rename = "Disable_Glow")]
    disable_glow: Option<String>,
    #[serde(rename = "Enable_Flashing")]
    enable_flashing: Option<String>,
    #[serde(rename = "Disable_Flashing")]
    disable_flashing: Option<String>,
    #[serde(rename = "Enable_Rainbow")]
    enable_rainbow: Option<String>,
    #[serde(rename = "Disable_Rainbow")]
    disable_rainbow: Option<String>,
    #[serde(rename = "Disable_Usage")]
    disable_usage: Option<String>,
    #[serde(rename = "Disable_Glow_Others")]
    disable_glow_others: Option<String>,
    #[serde(rename = "Disable_Glow_Everyone")]
    disable_glow_everyone: Option<String>,
    #[serde(rename = "Not_Glowing")]
    not_glowing: Option<String>,
    #[serde(rename = "Not_Valid_Color")]
    not_valid_color: Option<String>,
    #[serde(rename = "Color_Command_Usage")]
    color_command_usage: Option<String>,
    #[serde(rename = "Color_Set_Command_Usage")]
    color_set_command_usage: Option<String>,
    #[serde(rename = "Unknown_Target")]
    unknown_target: Option<String>,
    #[serde(rename = "Target_Not_Glowing")]
    target_not_glowing: Option<String>,
    #[serde(rename = "Invalid_Sub_Command")]
    invalid_sub_command: Option<String>,
    #[serde(rename = "Color_Already_Selected")]
    color_already_selected: Option<String>,
    #[serde(rename = "Flashing_With_Rainbow")]
    flashing_with_rainbow: Option<String>,
    #[serde(rename = "Disabled_World_Message")]
    disabled_world_message: Option<String>,
    #[serde(rename = "Glow_Status_False")]
    glow_status_false: Option<String>,
    #[serde(rename = "Glow_Status_True")]
    glow_status_true: Option<String>,
    #[serde(rename = "Glow_Status_None")]
    glow_status_none: Option<String>,
    #[serde(rename = "Message_Not_Found")]
    message_not_found: Option<String>,
}

#[derive(Deserialize, Default)]
struct RawInventory {
    #[serde(rename = "Title")]
    title: Option<String>,
    #[serde(rename = "Items")]
    items: Option<RawInventoryItems>,
    #[serde(rename = "Filler")]
    filler: Option<RawFiller>,
    #[serde(rename = "Status")]
    status: Option<RawStatusItem>,
    #[serde(rename = "Rainbow")]
    rainbow: Option<RawSpecialItem>,
    #[serde(rename = "Flashing")]
    flashing: Option<RawSpecialItem>,
}

#[derive(Deserialize, Default)]
struct RawInventoryItems {
    #[serde(rename = "Red_Glow_Name")]
    red: Option<String>,
    #[serde(rename = "Gold_Glow_Name")]
    gold: Option<String>,
    #[serde(rename = "Blue_Glow_Name")]
    blue: Option<String>,
    #[serde(rename = "Aqua_Glow_Name")]
    aqua: Option<String>,
    #[serde(rename = "Green_Glow_Name")]
    green: Option<String>,
    #[serde(rename = "White_Glow_Name")]
    white: Option<String>,
    #[serde(rename = "Yellow_Glow_Name")]
    yellow: Option<String>,
    #[serde(rename = "Gray_Glow_Name")]
    gray: Option<String>,
    #[serde(rename = "Black_Glow_Name")]
    black: Option<String>,
    #[serde(rename = "Dark_Red_Glow_Name")]
    dark_red: Option<String>,
    #[serde(rename = "Pink_Glow_Name")]
    pink: Option<String>,
    #[serde(rename = "Purple_Glow_Name")]
    purple: Option<String>,
    #[serde(rename = "Dark_Aqua_Glow_Name")]
    dark_aqua: Option<String>,
    #[serde(rename = "Dark_Blue_Glow_Name")]
    dark_blue: Option<String>,
    #[serde(rename = "Dark_Gray_Glow_Name")]
    dark_gray: Option<String>,
    #[serde(rename = "Dark_Green_Glow_Name")]
    dark_green: Option<String>,
    #[serde(rename = "Color_Lore")]
    color_lore: Option<String>,
}

#[derive(Deserialize, Default)]
struct RawFiller {
    #[serde(rename = "Enabled")]
    enabled: Option<bool>,
    #[serde(rename = "Material")]
    material: Option<String>,
    #[serde(rename = "Name")]
    name: Option<String>,
}

#[derive(Deserialize, Default)]
struct RawStatusItem {
    #[serde(rename = "Slot")]
    slot: Option<u32>,
    #[serde(rename = "Name")]
    name: Option<String>,
    #[serde(rename = "Lore")]
    lore: Option<RawStatusLore>,
}

#[derive(Deserialize, Default)]
struct RawStatusLore {
    #[serde(rename = "Selected")]
    selected: Option<Vec<String>>,
    #[serde(rename = "Click")]
    click: Option<Vec<String>>,
}

#[derive(Deserialize, Default)]
struct RawSpecialItem {
    #[serde(rename = "Slot")]
    slot: Option<u32>,
    #[serde(rename = "Name")]
    name: Option<String>,
    #[serde(rename = "Lore")]
    lore: Option<Vec<String>>,
    #[serde(rename = "Texture")]
    texture: Option<String>,
}

#[derive(Deserialize, Default)]
struct RawCommandManager {
    #[serde(rename = "USAGE")]
    usage: Option<RawCommandUsage>,
}

#[derive(Deserialize, Default)]
struct RawCommandUsage {
    #[serde(rename = "HEADER")]
    header: Option<String>,
    #[serde(rename = "MESSAGE")]
    message: Option<String>,
    #[serde(rename = "PREFIX")]
    prefix: Option<String>,
}

impl RawGlowConfig {
    fn into_config(self) -> GlowConfig {
        let mut cfg = GlowConfig::default();
        if let Some(v) = self.config_version {
            cfg.config_version = v;
        }
        if let Some(v) = self.persistent_mode {
            cfg.persistent_mode = v;
        }
        if let Some(v) = self.rainbow_update_interval {
            cfg.rainbow_update_interval = v.max(1);
        }
        if let Some(v) = self.flashing_update_interval {
            cfg.flashing_update_interval = v.max(1);
        }
        if let Some(v) = self.open_glow_menu {
            cfg.open_glow_menu = v;
        }
        if let Some(v) = self.flash_rainbow {
            cfg.flash_rainbow = v;
        }
        if let Some(v) = self.notify_updates {
            cfg.notify_updates = v;
        }
        if let Some(v) = self.auto_tag {
            cfg.auto_tag = v;
        }
        if let Some(v) = self.disabled_worlds {
            cfg.disabled_worlds = v;
        }
        if let Some(m) = self.messages {
            apply_opt(&mut cfg.messages.no_permission, m.no_permission);
            apply_opt(&mut cfg.messages.reload_message, m.reload_message);
            apply_opt(&mut cfg.messages.enable_glow, m.enable_glow);
            apply_opt(&mut cfg.messages.disable_glow, m.disable_glow);
            apply_opt(&mut cfg.messages.enable_flashing, m.enable_flashing);
            apply_opt(&mut cfg.messages.disable_flashing, m.disable_flashing);
            apply_opt(&mut cfg.messages.enable_rainbow, m.enable_rainbow);
            apply_opt(&mut cfg.messages.disable_rainbow, m.disable_rainbow);
            apply_opt(&mut cfg.messages.disable_usage, m.disable_usage);
            apply_opt(&mut cfg.messages.disable_glow_others, m.disable_glow_others);
            apply_opt(
                &mut cfg.messages.disable_glow_everyone,
                m.disable_glow_everyone,
            );
            apply_opt(&mut cfg.messages.not_glowing, m.not_glowing);
            apply_opt(&mut cfg.messages.not_valid_color, m.not_valid_color);
            apply_opt(&mut cfg.messages.color_command_usage, m.color_command_usage);
            apply_opt(
                &mut cfg.messages.color_set_command_usage,
                m.color_set_command_usage,
            );
            apply_opt(&mut cfg.messages.unknown_target, m.unknown_target);
            apply_opt(&mut cfg.messages.target_not_glowing, m.target_not_glowing);
            apply_opt(&mut cfg.messages.invalid_sub_command, m.invalid_sub_command);
            apply_opt(
                &mut cfg.messages.color_already_selected,
                m.color_already_selected,
            );
            apply_opt(
                &mut cfg.messages.flashing_with_rainbow,
                m.flashing_with_rainbow,
            );
            apply_opt(
                &mut cfg.messages.disabled_world_message,
                m.disabled_world_message,
            );
            apply_opt(&mut cfg.messages.glow_status_false, m.glow_status_false);
            apply_opt(&mut cfg.messages.glow_status_true, m.glow_status_true);
            apply_opt(&mut cfg.messages.glow_status_none, m.glow_status_none);
            apply_opt(&mut cfg.messages.message_not_found, m.message_not_found);
        }
        if let Some(inv) = self.inventory {
            apply_opt(&mut cfg.inventory.title, inv.title);
            if let Some(items) = inv.items {
                apply_opt(&mut cfg.inventory.items.red, items.red);
                apply_opt(&mut cfg.inventory.items.gold, items.gold);
                apply_opt(&mut cfg.inventory.items.blue, items.blue);
                apply_opt(&mut cfg.inventory.items.aqua, items.aqua);
                apply_opt(&mut cfg.inventory.items.green, items.green);
                apply_opt(&mut cfg.inventory.items.white, items.white);
                apply_opt(&mut cfg.inventory.items.yellow, items.yellow);
                apply_opt(&mut cfg.inventory.items.gray, items.gray);
                apply_opt(&mut cfg.inventory.items.black, items.black);
                apply_opt(&mut cfg.inventory.items.dark_red, items.dark_red);
                apply_opt(&mut cfg.inventory.items.pink, items.pink);
                apply_opt(&mut cfg.inventory.items.purple, items.purple);
                apply_opt(&mut cfg.inventory.items.dark_aqua, items.dark_aqua);
                apply_opt(&mut cfg.inventory.items.dark_blue, items.dark_blue);
                apply_opt(&mut cfg.inventory.items.dark_gray, items.dark_gray);
                apply_opt(&mut cfg.inventory.items.dark_green, items.dark_green);
                apply_opt(&mut cfg.inventory.items.color_lore, items.color_lore);
            }
            if let Some(filler) = inv.filler {
                if let Some(v) = filler.enabled {
                    cfg.inventory.filler.enabled = v;
                }
                apply_opt(&mut cfg.inventory.filler.material, filler.material);
                apply_opt(&mut cfg.inventory.filler.name, filler.name);
            }
            if let Some(status) = inv.status {
                if let Some(s) = status.slot {
                    cfg.inventory.status.slot = s;
                }
                apply_opt(&mut cfg.inventory.status.name, status.name);
                if let Some(lore) = status.lore {
                    if let Some(sel) = lore.selected {
                        cfg.inventory.status.lore_selected = sel;
                    }
                    if let Some(click) = lore.click {
                        cfg.inventory.status.lore_click = click;
                    }
                }
            }
            if let Some(rb) = inv.rainbow {
                if let Some(s) = rb.slot {
                    cfg.inventory.rainbow.slot = s;
                }
                apply_opt(&mut cfg.inventory.rainbow.name, rb.name);
                if let Some(l) = rb.lore {
                    cfg.inventory.rainbow.lore = l;
                }
                apply_opt(&mut cfg.inventory.rainbow.texture, rb.texture);
            }
            if let Some(fl) = inv.flashing {
                if let Some(s) = fl.slot {
                    cfg.inventory.flashing.slot = s;
                }
                apply_opt(&mut cfg.inventory.flashing.name, fl.name);
                if let Some(l) = fl.lore {
                    cfg.inventory.flashing.lore = l;
                }
                apply_opt(&mut cfg.inventory.flashing.texture, fl.texture);
            }
        }
        if let Some(cm) = self.command_manager
            && let Some(u) = cm.usage
        {
            apply_opt(&mut cfg.command_usage.header, u.header);
            apply_opt(&mut cfg.command_usage.message, u.message);
            apply_opt(&mut cfg.command_usage.prefix, u.prefix);
        }
        cfg
    }
}

fn apply_opt(dst: &mut String, src: Option<String>) {
    if let Some(val) = src {
        *dst = val;
    }
}
