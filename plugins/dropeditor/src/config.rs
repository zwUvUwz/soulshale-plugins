//! DropEdit2-compatible YAML configuration (`config.yml`, `en.yml`).
//!
//! Resolves sibling `../DropEdit2/` first so live lab configs and messages are consumed
//! directly without copying, falling back to `plugins/dropeditor/`.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Parsed `config.yml` matching DropEdit2's exact keys and defaults.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, rename_all = "kebab-case")]
pub struct DropEditConfig {
    /// Active language code (`EN`, `DE`, `RU`).
    pub language: String,
    /// Multiplies custom mob drops with the Looting enchantment.
    pub use_loot_enchantment: bool,
    /// Multiplies custom block drops with the Fortune enchantment.
    pub use_fortune_enchantment: bool,
    /// Inserts dropped items directly into the player's inventory when possible.
    pub drop_items_to_inventory: bool,
    /// Suppresses custom drops when the mob was spawned from a monster spawner.
    pub allow_custom_drops_only_for_players: bool,
    /// Autosave interval in minutes (`-1` disables periodic saving).
    pub save_data_interval_minutes: i64,
}

impl Default for DropEditConfig {
    fn default() -> Self {
        Self {
            language: "EN".to_owned(),
            use_loot_enchantment: true,
            use_fortune_enchantment: true,
            drop_items_to_inventory: false,
            allow_custom_drops_only_for_players: false,
            save_data_interval_minutes: 10,
        }
    }
}

/// Item label and lore pair inside `en.yml`'s `GUI` section.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct GuiItemText {
    /// Display name (supports `&` color codes and `%s` / `%d` placeholders).
    pub name: String,
    /// Lore lines.
    pub lore: Vec<String>,
    /// Optional chat prompt for interactive tags.
    #[serde(rename = "chatMessage")]
    pub chat_message: String,
}

/// Localized GUI titles and button labels from `en.yml`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct GuiMessages {
    /// Title when placing custom drop items.
    pub name: String,
    /// Title for target options menu (`%s`).
    pub name2: String,
    /// Title for mob selection menu.
    pub name3: String,
    /// Title for toggling flags (`%s`).
    pub name4: String,
    /// Title for main category selector menu.
    pub name5: String,
    /// Title for block input menu.
    pub name6: String,
    /// Title for special items menu.
    pub name7: String,
    #[serde(rename = "itemEditMobDrops")]
    pub item_edit_mob_drops: GuiItemText,
    #[serde(rename = "itemEditBlockDrops")]
    pub item_edit_block_drops: GuiItemText,
    #[serde(rename = "itemEditFishDrops")]
    pub item_edit_fish_drops: GuiItemText,
    #[serde(rename = "itemOpenSpecialItems")]
    pub item_open_special_items: GuiItemText,
    #[serde(rename = "itemBlockDropsPutIn")]
    pub item_block_drops_put_in: GuiItemText,
    #[serde(rename = "itemBlockDropsContinue")]
    pub item_block_drops_continue: GuiItemText,
    #[serde(rename = "itemChangeExperience")]
    pub item_change_experience: GuiItemText,
    #[serde(rename = "itemSetDrops")]
    pub item_set_drops: GuiItemText,
    #[serde(rename = "itemVanillaDrops")]
    pub item_vanilla_drops: GuiItemText,
    #[serde(rename = "itemSpawnreason")]
    pub item_spawnreason: GuiItemText,
    #[serde(rename = "itemEditMob")]
    pub item_edit_mob: GuiItemText,
    #[serde(rename = "itemChangeMode")]
    pub item_change_mode: GuiItemText,
    #[serde(rename = "itemPreciseModeInfo")]
    pub item_precise_mode_info: GuiItemText,
    #[serde(rename = "itemRedShulkerbox")]
    pub item_red_shulkerbox: GuiItemText,
    #[serde(rename = "itemYellowShulkerbox")]
    pub item_yellow_shulkerbox: GuiItemText,
    #[serde(rename = "itemCommandTag")]
    pub item_command_tag: GuiItemText,
    #[serde(rename = "itemConditionalFilter")]
    pub item_conditional_filter: GuiItemText,
}

impl Default for GuiMessages {
    fn default() -> Self {
        Self {
            name: "Put items in!".to_owned(),
            name2: "Select option for %s!".to_owned(),
            name3: "Select mob!".to_owned(),
            name4: "Toggle flags for %s!".to_owned(),
            name5: "Select drops to configure".to_owned(),
            name6: "Put a block in!".to_owned(),
            name7: "Select a special item!".to_owned(),
            item_edit_mob_drops: GuiItemText {
                name: "&aEdit mob drops".to_owned(),
                lore: Vec::new(),
                chat_message: String::new(),
            },
            item_edit_block_drops: GuiItemText {
                name: "&aEdit block drops".to_owned(),
                lore: Vec::new(),
                chat_message: String::new(),
            },
            item_edit_fish_drops: GuiItemText {
                name: "&aEdit fish drops".to_owned(),
                lore: Vec::new(),
                chat_message: String::new(),
            },
            item_open_special_items: GuiItemText {
                name: "&aSpecial Items".to_owned(),
                lore: Vec::new(),
                chat_message: String::new(),
            },
            item_block_drops_put_in: GuiItemText {
                name: "&ePut a block in the empty slot!".to_owned(),
                lore: Vec::new(),
                chat_message: String::new(),
            },
            item_block_drops_continue: GuiItemText {
                name: "&aEdit this block".to_owned(),
                lore: Vec::new(),
                chat_message: String::new(),
            },
            item_change_experience: GuiItemText {
                name: "&aChange the dropping experience".to_owned(),
                lore: vec!["&eCurrent: &c%d".to_owned()],
                chat_message: String::new(),
            },
            item_set_drops: GuiItemText {
                name: "&aSet custom drops".to_owned(),
                lore: Vec::new(),
                chat_message: String::new(),
            },
            item_vanilla_drops: GuiItemText {
                name: "&aToggle vanilla drops".to_owned(),
                lore: vec!["&eCurrent: %s".to_owned()],
                chat_message: String::new(),
            },
            item_spawnreason: GuiItemText {
                name: "&aToggle flags".to_owned(),
                lore: Vec::new(),
                chat_message: String::new(),
            },
            item_edit_mob: GuiItemText {
                name: "&c%s".to_owned(),
                lore: vec!["&eClick to edit this mob!".to_owned()],
                chat_message: String::new(),
            },
            item_change_mode: GuiItemText {
                name: "&aChange editing mode".to_owned(),
                lore: vec!["Current: %s".to_owned()],
                chat_message: String::new(),
            },
            item_precise_mode_info: GuiItemText {
                name: "&cTotal chance:".to_owned(),
                lore: vec!["&a%s".to_owned()],
                chat_message: String::new(),
            },
            item_red_shulkerbox: GuiItemText::default(),
            item_yellow_shulkerbox: GuiItemText::default(),
            item_command_tag: GuiItemText::default(),
            item_conditional_filter: GuiItemText::default(),
        }
    }
}

/// Chat feedback messages from `en.yml`'s `messages` section.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct ChatMessages {
    #[serde(rename = "savedDrops")]
    pub saved_drops: String,
    #[serde(rename = "turnedOffVanillaDrops")]
    pub turned_off_vanilla_drops: String,
    #[serde(rename = "turnedOnVanillaDrops")]
    pub turned_on_vanilla_drops: String,
    #[serde(rename = "turnedOffSpawnerDrops")]
    pub turned_off_spawner_drops: String,
    #[serde(rename = "turnedOnSpawnerDrops")]
    pub turned_on_spawner_drops: String,
    #[serde(rename = "turnedOnPreciseMode")]
    pub turned_on_precise_mode: String,
    #[serde(rename = "turnedOffPreciseMode")]
    pub turned_off_precise_mode: String,
    #[serde(rename = "noPermission")]
    pub no_permission: String,
    #[serde(rename = "wrongItem")]
    pub wrong_item: String,
    #[serde(rename = "guiNotReady")]
    pub gui_not_ready: String,
}

impl Default for ChatMessages {
    fn default() -> Self {
        Self {
            saved_drops: "&cSaved drops for %s".to_owned(),
            turned_off_vanilla_drops: "&cTurned off vanilla drops!".to_owned(),
            turned_on_vanilla_drops: "&cTurned on vanilla drops!".to_owned(),
            turned_off_spawner_drops: "&cTurned off custom drops for mobs from spawner!".to_owned(),
            turned_on_spawner_drops: "&cTurned on custom drops for mobs from spawner!".to_owned(),
            turned_on_precise_mode: "&cTurned on precise mode!".to_owned(),
            turned_off_precise_mode: "&cTurned off precise mode!".to_owned(),
            no_permission: "&cYou dont have permissions to use this command!".to_owned(),
            wrong_item: "&cPlease put a block in the empty slot!".to_owned(),
            gui_not_ready: "&cGUI not ready, please wait...".to_owned(),
        }
    }
}

/// Complete parsed language file (`en.yml`, `de.yml`, `ru.yml`).
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct LanguageFile {
    /// GUI strings.
    #[serde(rename = "GUI")]
    pub gui: GuiMessages,
    /// Chat messages.
    pub messages: ChatMessages,
}

/// Snapshot of loaded config, language file, source directory, and non-fatal warnings.
#[derive(Clone, Debug)]
pub struct LoadedBundle {
    /// Directory from which `config.yml`, language YAML, and `data/` were loaded.
    pub config_dir: PathBuf,
    /// Parsed `config.yml`.
    pub config: DropEditConfig,
    /// Parsed language file (e.g. `en.yml`).
    pub lang: LanguageFile,
    /// Non-fatal parse or I/O warnings.
    pub warnings: Vec<String>,
}

impl LoadedBundle {
    /// Prefers sibling `../DropEdit2/` if present, otherwise uses `data_dir`.
    #[must_use]
    pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
        if let Some(parent) = data_dir.parent() {
            let sibling = parent.join("DropEdit2");
            if sibling.is_dir() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Loads `config.yml` and the configured language file from `config_dir`.
    #[must_use]
    pub fn load_from_dir(config_dir: &Path) -> Self {
        let mut warnings = Vec::new();

        let config_path = config_dir.join("config.yml");
        let config = match fs::read_to_string(&config_path) {
            Ok(raw) => match serde_yaml::from_str::<DropEditConfig>(&raw) {
                Ok(cfg) => cfg,
                Err(e) => {
                    warnings.push(format!("failed to parse {}: {e}", config_path.display()));
                    DropEditConfig::default()
                }
            },
            Err(_) => {
                warnings.push(format!(
                    "{} not found; using defaults",
                    config_path.display()
                ));
                DropEditConfig::default()
            }
        };

        let lang_code = config.language.trim().to_ascii_lowercase();
        let lang_file_name = if lang_code.is_empty() {
            "en.yml".to_owned()
        } else {
            format!("{lang_code}.yml")
        };
        let lang_path = config_dir.join(&lang_file_name);
        let fallback_path = config_dir.join("en.yml");
        let chosen = if lang_path.is_file() {
            lang_path
        } else {
            fallback_path
        };

        let lang = match fs::read_to_string(&chosen) {
            Ok(raw) => match serde_yaml::from_str::<LanguageFile>(&raw) {
                Ok(parsed) => parsed,
                Err(e) => {
                    warnings.push(format!("failed to parse {}: {e}", chosen.display()));
                    LanguageFile::default()
                }
            },
            Err(_) => {
                warnings.push(format!("{} not found; using defaults", chosen.display()));
                LanguageFile::default()
            }
        };

        Self {
            config_dir: config_dir.to_path_buf(),
            config,
            lang,
            warnings,
        }
    }

    /// Returns the `data` directory path inside `config_dir`.
    #[must_use]
    pub fn data_dir(&self) -> PathBuf {
        self.config_dir.join("data")
    }
}
