//! Direct YAML compatibility layer for `McmmoGuiV2`:
//! - `settings.yml`
//! - `data.yml` (per-player language preference persistence)
//! - `gui/*.yml` (`SkillOverview`, `PlayerRanking`, `FishingTreasure`, `LanguageSelector`,
//!   `PartyCreationDialog`)
//! - `gui/abilities/*.yml` (all 19 skill ability menus)
//! - `lang/*.yml` (`en-us`, `vn-vi`, `zh-tw`, `ru-ru`, plus any custom locales)

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid as StdUuid;

use crate::error::{RpgSkillsGuiError, RpgSkillsGuiResult};

/// Top-level `settings.yml` file wrapper.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SettingsFile {
    /// Internal configuration version.
    #[serde(default = "default_config_version")]
    pub config_version: u32,
    /// Main settings block.
    #[serde(default)]
    pub settings: SettingsSection,
}

fn default_config_version() -> u32 {
    1
}

/// Inner `Settings:` block in `settings.yml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SettingsSection {
    /// Delay in seconds before refreshing leaderboard data.
    #[serde(default = "default_ranking_delay")]
    pub ranking_update_delay: u32,
    /// Party creation method (`CHAT` or `DIALOG`).
    #[serde(default = "default_party_method")]
    pub party_creation_method: String,
    /// Cancel keyword for chat-based party creation.
    #[serde(default = "default_cancel_word")]
    pub party_cancel_word: String,
    /// Base64 skin value for offline player heads.
    #[serde(default)]
    pub offline_player_skin_value: String,
    /// Enabled MiniMessage tags.
    #[serde(default)]
    pub allow_mini_message_tags: Vec<String>,
    /// Multi-language settings.
    #[serde(default)]
    pub multiple_languages: MultiLanguageSettings,
    /// Command configuration.
    #[serde(default)]
    pub commands: CommandsSettings,
}

impl Default for SettingsSection {
    fn default() -> Self {
        Self {
            ranking_update_delay: default_ranking_delay(),
            party_creation_method: default_party_method(),
            party_cancel_word: default_cancel_word(),
            offline_player_skin_value: String::new(),
            allow_mini_message_tags: Vec::new(),
            multiple_languages: MultiLanguageSettings::default(),
            commands: CommandsSettings::default(),
        }
    }
}

fn default_ranking_delay() -> u32 {
    5
}

fn default_party_method() -> String {
    "DIALOG".to_owned()
}

fn default_cancel_word() -> String {
    "cancel".to_owned()
}

/// `Settings.MultipleLanguages` block.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MultiLanguageSettings {
    /// Whether players may pick their own GUI language.
    #[serde(default)]
    pub enable: bool,
    /// Default locale code (e.g. `"en-us"`).
    #[serde(default = "default_locale")]
    pub default: String,
}

impl Default for MultiLanguageSettings {
    fn default() -> Self {
        Self {
            enable: false,
            default: default_locale(),
        }
    }
}

fn default_locale() -> String {
    "en-us".to_owned()
}

/// `Settings.Commands` block.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct CommandsSettings {
    /// Root command name and aliases.
    #[serde(default)]
    pub root_command: RootCommandConfig,
    /// Short skill command map (e.g. `MINING -> { Main: mining }`).
    #[serde(default)]
    pub short_skill_command: BTreeMap<String, ShortCommandEntry>,
}

/// `Settings.Commands.RootCommand`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct RootCommandConfig {
    /// Primary command label.
    #[serde(default = "default_root_command")]
    pub main: String,
    /// Aliases.
    #[serde(default)]
    pub aliases: Vec<String>,
}

impl Default for RootCommandConfig {
    fn default() -> Self {
        Self {
            main: default_root_command(),
            aliases: vec!["mgui".to_owned(), "mmogui".to_owned()],
        }
    }
}

fn default_root_command() -> String {
    "mcmmogui".to_owned()
}

/// Entry inside `ShortSkillCommand`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ShortCommandEntry {
    /// Command label.
    #[serde(default)]
    pub main: String,
}

/// `data.yml` persistence structure (`PlayerData: { "<uuid>": { Language: "en-us" } }`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct DataFile {
    /// Per-player stored preferences keyed by UUID string.
    #[serde(default)]
    pub player_data: BTreeMap<String, PlayerPref>,
}

/// Per-player preference stored in `data.yml`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct PlayerPref {
    /// Selected GUI locale code (e.g. `"vn-vi"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

impl DataFile {
    /// Loads `data.yml` from `path`, returning an empty [`DataFile`] if the file does not exist.
    pub fn load(path: &Path) -> RpgSkillsGuiResult<Self> {
        if !path.is_file() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path).map_err(|source| RpgSkillsGuiError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        if raw.trim().is_empty() {
            return Ok(Self::default());
        }
        serde_yaml::from_str::<Self>(&raw).map_err(|source| RpgSkillsGuiError::Yaml {
            path: path.to_path_buf(),
            source,
        })
    }

    /// Saves `data.yml` to `path`, creating parent directories when needed.
    pub fn save(&self, path: &Path) -> RpgSkillsGuiResult<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|source| RpgSkillsGuiError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let yaml = serde_yaml::to_string(self).map_err(|source| RpgSkillsGuiError::Yaml {
            path: path.to_path_buf(),
            source,
        })?;
        static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let fname = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("data.yml");
        let tmp = path.with_file_name(format!("{fname}.{}.{seq}.tmp", std::process::id()));
        fs::write(&tmp, yaml).map_err(|source| RpgSkillsGuiError::Io {
            path: tmp.clone(),
            source,
        })?;
        fs::rename(&tmp, path).map_err(|source| {
            let _ = fs::remove_file(&tmp);
            RpgSkillsGuiError::Io {
                path: path.to_path_buf(),
                source,
            }
        })
    }

    /// Returns a player's stored locale override, if any.
    #[must_use]
    pub fn language_for(&self, uuid: StdUuid) -> Option<&str> {
        self.player_data
            .get(&uuid.to_string())
            .and_then(|p| p.language.as_deref())
            .filter(|s| !s.trim().is_empty())
    }

    /// Sets a player's locale preference.
    pub fn set_language(&mut self, uuid: StdUuid, locale: &str) {
        self.player_data
            .entry(uuid.to_string())
            .or_default()
            .language = Some(locale.to_ascii_lowercase());
    }
}

/// Generic GUI template matching `gui/*.yml` and `gui/abilities/*.yml`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct GuiTemplateFile {
    /// GUI layout definition.
    #[serde(default)]
    pub gui: GuiLayout,
}

/// `Gui:` section shared across chest GUI templates.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct GuiLayout {
    /// Number of chest rows (1..=6).
    #[serde(default = "default_rows")]
    pub rows: u32,
    /// Optional click sound key.
    #[serde(default)]
    pub sound: Option<String>,
    /// Optional `SkillDetailSlots`.
    #[serde(default)]
    pub skill_detail_slots: Vec<i32>,
    /// Optional `PlayerTopSlots`.
    #[serde(default)]
    pub player_top_slots: Vec<i32>,
    /// Optional `PlayerInfoSlots`.
    #[serde(default)]
    pub player_info_slots: Vec<i32>,
    /// Optional `TreasureButton` slot list (`FishingTreasure.yml`).
    #[serde(default)]
    pub treasure_button: Option<SlotList>,
    /// Functional buttons keyed by config id (e.g. `Mining`, `Top1`, `Language_English`).
    #[serde(default)]
    pub feature_buttons: BTreeMap<String, GuiButtonDef>,
    /// Decorative / navigation buttons (e.g. `BorderLine`, `Back`, `Close`, `Prev`, `Next`).
    #[serde(default)]
    pub decoration_buttons: BTreeMap<String, GuiButtonDef>,
}

impl Default for GuiLayout {
    fn default() -> Self {
        Self {
            rows: default_rows(),
            sound: None,
            skill_detail_slots: Vec::new(),
            player_top_slots: Vec::new(),
            player_info_slots: Vec::new(),
            treasure_button: None,
            feature_buttons: BTreeMap::new(),
            decoration_buttons: BTreeMap::new(),
        }
    }
}

fn default_rows() -> u32 {
    6
}

/// Simple wrapper for `{ Slots: [...] }`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SlotList {
    /// Slot indices.
    #[serde(default)]
    pub slots: Vec<i32>,
}

/// Definition of a button inside `FeatureButtons` or `DecorationButtons`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct GuiButtonDef {
    /// Target chest slot indices.
    #[serde(default)]
    pub slots: Vec<i32>,
    /// Bukkit material name or `head-...`.
    #[serde(default)]
    pub material: String,
    /// Optional item flags.
    #[serde(default)]
    pub flags: Vec<String>,
    /// Optional commands executed on click.
    #[serde(default)]
    pub commands: Vec<String>,
    /// Optional sound override.
    #[serde(default)]
    pub sound: Option<String>,
    /// Optional leaderboard rank position (`Top1`..`Top24`).
    #[serde(default)]
    pub position: Option<u32>,
    /// Optional skill list (`ChangeSkill`).
    #[serde(default)]
    pub skills: Vec<String>,
    /// Optional locale code (`Language_*`).
    #[serde(default)]
    pub locale: Option<String>,
    /// Optional hide-tooltip flag.
    #[serde(default)]
    pub hide_tooltip: bool,
    /// Optional enchant glint flag.
    #[serde(default)]
    pub glow: bool,
    /// Optional custom model data.
    #[serde(default)]
    pub model_data: Option<i32>,
}

/// `gui/PartyCreationDialog.yml` template.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct PartyCreationDialogFile {
    /// Dialog definition.
    #[serde(default)]
    pub dialog: PartyDialogSection,
}

/// Inner `Dialog:` block.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct PartyDialogSection {
    /// Optional sound config.
    #[serde(default)]
    pub sound: Option<DialogSound>,
    /// Named dialog components.
    #[serde(default)]
    pub components: BTreeMap<String, DialogComponent>,
}

/// Dialog sound descriptor.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct DialogSound {
    /// Sound key.
    #[serde(default)]
    pub value: String,
    /// Volume.
    #[serde(default = "default_one")]
    pub volume: f32,
    /// Pitch.
    #[serde(default = "default_one")]
    pub pitch: f32,
}

fn default_one() -> f32 {
    1.0
}

/// Dialog component descriptor.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct DialogComponent {
    /// Width in pixels.
    #[serde(default)]
    pub width: u32,
}

/// Parsed language file (`lang/<locale>.yml`).
#[derive(Clone, Debug, Default)]
pub struct LangBundle {
    /// Locale code derived from filename (e.g. `"en-us"`).
    pub locale: String,
    /// Display name from `Name:`.
    pub name: String,
    /// Raw YAML document for flexible lookup.
    pub raw: serde_yaml::Value,
}

impl LangBundle {
    /// Looks up a dotted key path (e.g. `"Gui.SkillOverview.Title"`).
    #[must_use]
    pub fn get_value(&self, path: &str) -> Option<&serde_yaml::Value> {
        let mut cur = &self.raw;
        for seg in path.split('.') {
            cur = cur.as_mapping()?.get(serde_yaml::Value::String(seg.to_owned()))?;
        }
        Some(cur)
    }

    /// Looks up a string at a dotted key path.
    #[must_use]
    pub fn get_str(&self, path: &str) -> Option<&str> {
        self.get_value(path)?.as_str()
    }

    /// Looks up a string list at a dotted key path.
    #[must_use]
    pub fn get_lines(&self, path: &str) -> Vec<String> {
        self.get_value(path)
            .and_then(serde_yaml::Value::as_sequence)
            .map(|seq| {
                seq.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Returns a GUI title from `Gui.<gui_key>.Title`, or `fallback`.
    #[must_use]
    pub fn gui_title(&self, gui_key: &str, fallback: &str) -> String {
        self.get_str(&format!("Gui.{gui_key}.Title"))
            .unwrap_or(fallback)
            .to_owned()
    }

    /// Returns a skill's localized display name (`Skill.<UPPER>.Name`).
    #[must_use]
    pub fn skill_name(&self, skill: &str) -> String {
        let upper = skill.to_ascii_uppercase();
        self.get_str(&format!("Skill.{upper}.Name"))
            .map(str::to_owned)
            .unwrap_or_else(|| crate::text::skill_display_name(skill))
    }

    /// Returns a skill's localized type label (`Skill.<UPPER>.Type`).
    #[must_use]
    pub fn skill_type(&self, skill: &str) -> String {
        let upper = skill.to_ascii_uppercase();
        self.get_str(&format!("Skill.{upper}.Type"))
            .unwrap_or("Skill")
            .to_owned()
    }

    /// Returns a skill's description lines (`Skill.<UPPER>.Description`).
    #[must_use]
    pub fn skill_description(&self, skill: &str) -> Vec<String> {
        let upper = skill.to_ascii_uppercase();
        self.get_lines(&format!("Skill.{upper}.Description"))
    }

    /// Returns an ability's localized name (`Skill.<SKILL>.Abilities.<ABILITY>.Name`).
    #[must_use]
    pub fn ability_name(&self, skill: &str, ability: &str) -> String {
        let sk = skill.to_ascii_uppercase();
        let ab = ability.to_ascii_uppercase();
        self.get_str(&format!("Skill.{sk}.Abilities.{ab}.Name"))
            .map(str::to_owned)
            .unwrap_or_else(|| crate::text::skill_display_name(ability))
    }

    /// Returns an ability's localized description lines.
    #[must_use]
    pub fn ability_description(&self, skill: &str, ability: &str) -> Vec<String> {
        let sk = skill.to_ascii_uppercase();
        let ab = ability.to_ascii_uppercase();
        self.get_lines(&format!("Skill.{sk}.Abilities.{ab}.Description"))
    }

    /// Returns an ability's type label (`Active` / `Passive`).
    #[must_use]
    pub fn ability_type(&self, skill: &str, ability: &str) -> String {
        let sk = skill.to_ascii_uppercase();
        let ab = ability.to_ascii_uppercase();
        self.get_str(&format!("Skill.{sk}.Abilities.{ab}.Type"))
            .unwrap_or("Passive")
            .to_owned()
    }

    /// Returns a locale's friendly name under `Placeholders.Locales.<locale>`.
    #[must_use]
    pub fn locale_display(&self, locale: &str) -> String {
        let key = locale.to_ascii_lowercase();
        self.get_str(&format!("Placeholders.Locales.{key}"))
            .map(str::to_owned)
            .unwrap_or_else(|| locale.to_owned())
    }
}

/// Complete loaded configuration bundle for `rpgskills-gui`.
#[derive(Clone, Debug)]
pub struct LoadedBundle {
    /// Directory configs were read from (`plugins/McmmoGuiV2` or `plugins/rpgskills-gui`).
    pub config_dir: PathBuf,
    /// Path to `data.yml`.
    pub data_path: PathBuf,
    /// Parsed `settings.yml`.
    pub settings: SettingsFile,
    /// `gui/SkillOverview.yml`.
    pub skill_overview: GuiTemplateFile,
    /// `gui/PlayerRanking.yml`.
    pub player_ranking: GuiTemplateFile,
    /// `gui/FishingTreasure.yml`.
    pub fishing_treasure: GuiTemplateFile,
    /// `gui/LanguageSelector.yml`.
    pub language_selector: GuiTemplateFile,
    /// `gui/PartyCreationDialog.yml`.
    pub party_creation_dialog: PartyCreationDialogFile,
    /// `gui/abilities/<Skill>.yml` keyed by uppercase skill name (e.g. `"MINING"`).
    pub abilities: BTreeMap<String, GuiTemplateFile>,
    /// `lang/<locale>.yml` keyed by lowercase locale code (e.g. `"en-us"`).
    pub langs: HashMap<String, LangBundle>,
    /// Non-fatal warnings encountered during load.
    pub warnings: Vec<String>,
}

impl LoadedBundle {
    /// Resolves the config directory, preferring sibling `../McmmoGuiV2` when it exists and
    /// contains `settings.yml`, otherwise using `data_dir`.
    #[must_use]
    pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
        if let Some(parent) = data_dir.parent() {
            let sibling = parent.join("McmmoGuiV2");
            if sibling.join("settings.yml").is_file() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Loads `settings.yml`, all `gui/*.yml`, all `gui/abilities/*.yml`, and all `lang/*.yml`.
    pub fn load_from_dir(data_dir: &Path, config_dir: &Path) -> RpgSkillsGuiResult<Self> {
        let mut warnings = Vec::new();
        let data_path = if config_dir.join("data.yml").is_file() {
            config_dir.join("data.yml")
        } else {
            data_dir.join("data.yml")
        };

        let settings_path = config_dir.join("settings.yml");
        let settings = if settings_path.is_file() {
            read_yaml::<SettingsFile>(&settings_path)?
        } else {
            warnings.push(format!(
                "missing {}, using defaults",
                settings_path.display()
            ));
            SettingsFile::default()
        };

        let gui_dir = config_dir.join("gui");
        let skill_overview = load_gui_or_default(&gui_dir.join("SkillOverview.yml"), &mut warnings);
        let player_ranking = load_gui_or_default(&gui_dir.join("PlayerRanking.yml"), &mut warnings);
        let fishing_treasure =
            load_gui_or_default(&gui_dir.join("FishingTreasure.yml"), &mut warnings);
        let language_selector =
            load_gui_or_default(&gui_dir.join("LanguageSelector.yml"), &mut warnings);

        let dialog_path = gui_dir.join("PartyCreationDialog.yml");
        let party_creation_dialog = if dialog_path.is_file() {
            match read_yaml::<PartyCreationDialogFile>(&dialog_path) {
                Ok(d) => d,
                Err(e) => {
                    warnings.push(e.to_string());
                    PartyCreationDialogFile::default()
                }
            }
        } else {
            warnings.push(format!("missing {}", dialog_path.display()));
            PartyCreationDialogFile::default()
        };

        let mut abilities = BTreeMap::new();
        let abilities_dir = gui_dir.join("abilities");
        if abilities_dir.is_dir()
            && let Ok(entries) = fs::read_dir(&abilities_dir)
        {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("yml") {
                    continue;
                }
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                match read_yaml::<GuiTemplateFile>(&path) {
                    Ok(tpl) => {
                        abilities.insert(stem.to_ascii_uppercase(), tpl);
                    }
                    Err(e) => warnings.push(e.to_string()),
                }
            }
        }

        let mut langs = HashMap::new();
        let lang_dir = config_dir.join("lang");
        if lang_dir.is_dir()
            && let Ok(entries) = fs::read_dir(&lang_dir)
        {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("yml") {
                    continue;
                }
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let locale = stem.to_ascii_lowercase();
                match read_yaml::<serde_yaml::Value>(&path) {
                    Ok(raw) => {
                        let name = raw
                            .as_mapping()
                            .and_then(|m| m.get(serde_yaml::Value::String("Name".to_owned())))
                            .and_then(serde_yaml::Value::as_str)
                            .unwrap_or(stem)
                            .to_owned();
                        langs.insert(locale.clone(), LangBundle { locale, name, raw });
                    }
                    Err(e) => warnings.push(e.to_string()),
                }
            }
        }

        Ok(Self {
            config_dir: config_dir.to_path_buf(),
            data_path,
            settings,
            skill_overview,
            player_ranking,
            fishing_treasure,
            language_selector,
            party_creation_dialog,
            abilities,
            langs,
            warnings,
        })
    }

    /// Returns the default locale code configured in `settings.yml`.
    #[must_use]
    pub fn default_locale(&self) -> &str {
        let configured = self.settings.settings.multiple_languages.default.trim();
        if configured.is_empty() {
            "en-us"
        } else {
            configured
        }
    }

    /// Resolves a [`LangBundle`] for `preferred`, falling back to default locale then `en-us`.
    #[must_use]
    pub fn lang(&self, preferred: Option<&str>) -> Option<&LangBundle> {
        if let Some(loc) = preferred {
            let key = loc.to_ascii_lowercase();
            if let Some(bundle) = self.langs.get(&key) {
                return Some(bundle);
            }
        }
        let def = self.default_locale().to_ascii_lowercase();
        self.langs
            .get(&def)
            .or_else(|| self.langs.get("en-us"))
            .or_else(|| self.langs.values().next())
    }

    /// Returns the ordered list of ranking categories from `PlayerRanking.yml`.
    #[must_use]
    pub fn ranking_categories(&self) -> Vec<String> {
        if let Some(btn) = self.player_ranking.gui.feature_buttons.get("ChangeSkill")
            && !btn.skills.is_empty()
        {
            return btn.skills.clone();
        }
        vec![
            "OVERALL".to_owned(),
            "SWORDS".to_owned(),
            "AXES".to_owned(),
            "ARCHERY".to_owned(),
            "ACROBATICS".to_owned(),
            "UNARMED".to_owned(),
            "TAMING".to_owned(),
            "MINING".to_owned(),
            "WOODCUTTING".to_owned(),
            "EXCAVATION".to_owned(),
            "HERBALISM".to_owned(),
            "FISHING".to_owned(),
            "ALCHEMY".to_owned(),
            "REPAIR".to_owned(),
        ]
    }
}

fn read_yaml<T: serde::de::DeserializeOwned>(path: &Path) -> RpgSkillsGuiResult<T> {
    let raw = fs::read_to_string(path).map_err(|source| RpgSkillsGuiError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    serde_yaml::from_str::<T>(&raw).map_err(|source| RpgSkillsGuiError::Yaml {
        path: path.to_path_buf(),
        source,
    })
}

fn load_gui_or_default(path: &Path, warnings: &mut Vec<String>) -> GuiTemplateFile {
    if !path.is_file() {
        warnings.push(format!("missing {}", path.display()));
        return GuiTemplateFile::default();
    }
    match read_yaml::<GuiTemplateFile>(path) {
        Ok(tpl) => tpl,
        Err(e) => {
            warnings.push(e.to_string());
            GuiTemplateFile::default()
        }
    }
}
