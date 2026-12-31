//! Direct YAML compatibility with sibling `../JukeBox/` files:
//! - `config.yml`
//! - `en.yml` (language file selected by `lang` in `config.yml`)
//! - `datas.yml` (per-player volume, repeat, shuffle, autojoin, particles, and favorites)

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid as StdUuid;

use crate::text::replace_vars;

/// Default player options from `config.yml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DefaultPlayerOptions {
    /// Default volume (0..=100).
    pub volume: u8,
    /// Auto-play music on join.
    pub join: bool,
    /// Shuffle mode enabled by default.
    pub shuffle: bool,
    /// Note particles enabled by default.
    pub particles: bool,
    /// Repeat/loop mode enabled by default.
    pub repeat: bool,
}

impl Default for DefaultPlayerOptions {
    fn default() -> Self {
        Self {
            volume: 70,
            join: false,
            shuffle: false,
            particles: false,
            repeat: false,
        }
    }
}

use std::sync::atomic::{AtomicU64, Ordering};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Subset of `config.yml` `database` block preserved for schema parity.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DatabaseConfig {
    /// Whether external MySQL storage is enabled.
    pub enabled: bool,
    /// Hostname.
    pub host: String,
    /// Port.
    pub port: u16,
    /// Database name.
    pub database: String,
    /// Username.
    pub username: String,
    /// Password (redacted in `Debug`).
    pub password: String,
    /// SSL toggle.
    pub ssl: bool,
    /// MySQL `allowPublicKeyRetrieval` flag.
    #[serde(rename = "allowPublicKeyRetrieval")]
    pub allow_public_key_retrieval: bool,
}

impl std::fmt::Debug for DatabaseConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DatabaseConfig")
            .field("enabled", &self.enabled)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("database", &self.database)
            .field("username", &self.username)
            .field("password", &"[REDACTED]")
            .field("ssl", &self.ssl)
            .field("allow_public_key_retrieval", &self.allow_public_key_retrieval)
            .finish()
    }
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: "localhost".to_owned(),
            port: 3306,
            database: "jukebox".to_owned(),
            username: "unknown".to_owned(),
            password: "unknown".to_owned(),
            ssl: false,
            allow_public_key_retrieval: false,
        }
    }
}

/// Parsed JukeBox `config.yml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct JukeBoxConfig {
    /// Language file stem (e.g. `"en"`).
    pub lang: String,
    /// Force music on join.
    #[serde(rename = "forceJoinMusic")]
    pub force_join_music: bool,
    /// Open GUI when clicking a jukebox block with a disc.
    #[serde(rename = "jukeboxClick")]
    pub jukebox_click: bool,
    /// Send messages when starting/stopping playback.
    #[serde(rename = "sendMessages")]
    pub send_messages: bool,
    /// Resolve `:glyph:` tokens inside GUI titles via `nieko.v1` (`false` = strip to plain text).
    #[serde(rename = "useGuiTextures")]
    pub use_gui_textures: bool,
    /// Load songs asynchronously.
    #[serde(rename = "asyncLoading")]
    pub async_loading: bool,
    /// Worlds where playback is enabled (empty = all worlds).
    #[serde(rename = "enabledWorlds")]
    pub enabled_worlds: Vec<String>,
    /// Note particles.
    #[serde(rename = "noteParticles")]
    pub note_particles: bool,
    /// Send action bar messages instead of chat.
    #[serde(rename = "actionBar")]
    pub action_bar: bool,
    /// Enable server radio.
    pub radio: bool,
    /// Automatically play radio on join.
    #[serde(rename = "radioOnJoin")]
    pub radio_on_join: bool,
    /// Reload previous song on join.
    #[serde(rename = "reloadOnJoin")]
    pub reload_on_join: bool,
    /// Periodically stop vanilla music.
    #[serde(rename = "preventVanillaMusic")]
    pub prevent_vanilla_music: bool,
    /// Custom GUI item materials for songs (empty = random records).
    #[serde(rename = "songItems")]
    pub song_items: Vec<String>,
    /// Song item name format with author.
    #[serde(rename = "itemFormat")]
    pub item_format: String,
    /// Song item name format without author.
    #[serde(rename = "itemFormatWithoutAuthor")]
    pub item_format_without_author: String,
    /// Admin song item name format with author.
    #[serde(rename = "itemFormatAdmin")]
    pub item_format_admin: String,
    /// Admin song item name format without author.
    #[serde(rename = "itemFormatAdminWithoutAuthor")]
    pub item_format_admin_without_author: String,
    /// Formatted song name with author.
    #[serde(rename = "songFormat")]
    pub song_format: String,
    /// Formatted song name without author.
    #[serde(rename = "songFormatWithoutAuthor")]
    pub song_format_without_author: String,
    /// Item description format with author.
    #[serde(rename = "descriptionFormat")]
    pub description_format: String,
    /// Item description format without author.
    #[serde(rename = "descriptionFormatWithoutAuthor")]
    pub description_format_without_author: String,
    /// Persist player data in `datas.yml`.
    #[serde(rename = "savePlayerDatas")]
    pub save_player_datas: bool,
    /// Fade-in duration in ticks.
    #[serde(rename = "fadeInDuration")]
    pub fade_in_duration: u32,
    /// Fade-out duration in ticks.
    #[serde(rename = "fadeOutDuration")]
    pub fade_out_duration: u32,
    /// Extended octave range toggle.
    #[serde(rename = "useExtendedOctaveRange")]
    pub use_extended_octave_range: bool,
    /// Force mono playback toggle.
    #[serde(rename = "forceMono")]
    pub force_mono: bool,
    /// Database config section.
    pub database: DatabaseConfig,
    /// Default options for new players.
    #[serde(rename = "defaultPlayerOptions")]
    pub default_player_options: DefaultPlayerOptions,
}

impl Default for JukeBoxConfig {
    fn default() -> Self {
        Self {
            lang: "en".to_owned(),
            force_join_music: false,
            jukebox_click: false,
            send_messages: true,
            use_gui_textures: true,
            async_loading: false,
            enabled_worlds: Vec::new(),
            note_particles: true,
            action_bar: false,
            radio: true,
            radio_on_join: false,
            reload_on_join: true,
            prevent_vanilla_music: false,
            song_items: Vec::new(),
            item_format: "{NAME}".to_owned(),
            item_format_without_author: "{NAME}".to_owned(),
            item_format_admin: "{NAME}    | {ID}".to_owned(),
            item_format_admin_without_author: "{NAME}    | {ID}".to_owned(),
            song_format: "\"{NAME}\", {AUTHOR}".to_owned(),
            song_format_without_author: "\"{NAME}\"".to_owned(),
            description_format: "§7{DESCRIPTION}".to_owned(),
            description_format_without_author: "§7{DESCRIPTION}".to_owned(),
            save_player_datas: true,
            fade_in_duration: 0,
            fade_out_duration: 20,
            use_extended_octave_range: false,
            force_mono: false,
            database: DatabaseConfig::default(),
            default_player_options: DefaultPlayerOptions::default(),
        }
    }
}

impl JukeBoxConfig {
    /// Parses a `config.yml` YAML string.
    pub fn from_yaml_str(raw: &str) -> Result<Self, serde_yaml::Error> {
        let mut cfg: Self = serde_yaml::from_str(raw)?;
        cfg.default_player_options.volume = cfg.default_player_options.volume.min(100);
        Ok(cfg)
    }

    /// Returns `true` when playback is allowed in `world_name`.
    #[must_use]
    pub fn is_world_enabled(&self, world_name: &str) -> bool {
        if self.enabled_worlds.is_empty() {
            return true;
        }
        self.enabled_worlds
            .iter()
            .any(|w| w.eq_ignore_ascii_case(world_name))
    }

    /// Formats a song display name according to `songFormat` / `songFormatWithoutAuthor`.
    #[must_use]
    pub fn format_song_name(&self, id: &str, name: &str, author: Option<&str>) -> String {
        match author.filter(|a| !a.trim().is_empty()) {
            Some(a) => replace_vars(
                &self.song_format,
                &[("{ID}", id), ("{NAME}", name), ("{AUTHOR}", a)],
            ),
            None => replace_vars(
                &self.song_format_without_author,
                &[("{ID}", id), ("{NAME}", name)],
            ),
        }
    }

    /// Formats a GUI item title according to `itemFormat*`.
    #[must_use]
    pub fn format_item_name(
        &self,
        id: &str,
        name: &str,
        author: Option<&str>,
        admin: bool,
    ) -> String {
        let has_author = author.is_some_and(|a| !a.trim().is_empty());
        let tpl = match (admin, has_author) {
            (true, true) => &self.item_format_admin,
            (true, false) => &self.item_format_admin_without_author,
            (false, true) => &self.item_format,
            (false, false) => &self.item_format_without_author,
        };
        replace_vars(
            tpl,
            &[
                ("{ID}", id),
                ("{NAME}", name),
                ("{AUTHOR}", author.unwrap_or("")),
            ],
        )
    }
}

/// Key-value language messages loaded from `en.yml` (or `<lang>.yml`).
#[derive(Clone, Debug, Default)]
pub struct Messages {
    entries: BTreeMap<String, String>,
}

impl Messages {
    /// Parses a flat YAML language file such as `en.yml`.
    pub fn from_yaml_str(raw: &str) -> Result<Self, serde_yaml::Error> {
        let val: serde_yaml::Value = serde_yaml::from_str(raw)?;
        let mut entries = BTreeMap::new();
        if let serde_yaml::Value::Mapping(map) = val {
            for (k, v) in map {
                if let Some(key) = k.as_str() {
                    let s = match v {
                        serde_yaml::Value::String(s) => s,
                        serde_yaml::Value::Bool(b) => b.to_string(),
                        serde_yaml::Value::Number(n) => n.to_string(),
                        _ => String::new(),
                    };
                    entries.insert(key.to_owned(), s);
                }
            }
        }
        Ok(Self { entries })
    }

    /// Looks up `key` or returns `fallback`.
    #[must_use]
    pub fn get<'a>(&'a self, key: &str, fallback: &'a str) -> &'a str {
        self.entries.get(key).map(String::as_str).unwrap_or(fallback)
    }

    /// Looks up `key` and substitutes `{VAR}` placeholders.
    #[must_use]
    pub fn format(&self, key: &str, fallback: &str, vars: &[(&str, &str)]) -> String {
        replace_vars(self.get(key, fallback), vars)
    }

    /// Number of loaded message entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when no messages are loaded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Per-player preferences stored in `datas.yml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlayerPrefs {
    /// Player UUID string.
    pub id: String,
    /// Playback volume (`0..=100`).
    pub volume: u8,
    /// Auto-play music on join.
    pub join: bool,
    /// Shuffle mode.
    pub shuffle: bool,
    /// Note particles.
    pub particles: bool,
    /// Repeat/loop current song.
    pub repeat: bool,
    /// Last played song relative path / stem (for `reloadOnJoin`).
    pub song: Option<String>,
    /// Favorite song relative paths / stems.
    pub favorites: Vec<String>,
}

impl Default for PlayerPrefs {
    fn default() -> Self {
        Self::from_defaults(String::new(), &DefaultPlayerOptions::default())
    }
}

impl PlayerPrefs {
    /// Builds default preferences for a player UUID.
    #[must_use]
    pub fn from_defaults(id: String, defaults: &DefaultPlayerOptions) -> Self {
        Self {
            id,
            volume: defaults.volume.min(100),
            join: defaults.join,
            shuffle: defaults.shuffle,
            particles: defaults.particles,
            repeat: defaults.repeat,
            song: None,
            favorites: Vec::new(),
        }
    }

    /// Returns `true` when `song_key` is in the player's favorites list.
    #[must_use]
    pub fn is_favorite(&self, song_key: &str) -> bool {
        self.favorites
            .iter()
            .any(|f| f.eq_ignore_ascii_case(song_key))
    }

    /// Toggles `song_key` in favorites. Returns `true` if now favorited, `false` if removed.
    pub fn toggle_favorite(&mut self, song_key: &str) -> bool {
        if let Some(idx) = self
            .favorites
            .iter()
            .position(|f| f.eq_ignore_ascii_case(song_key))
        {
            self.favorites.remove(idx);
            false
        } else {
            self.favorites.push(song_key.to_owned());
            true
        }
    }

    /// Clamps and updates volume (`0..=100`).
    pub fn set_volume(&mut self, volume: u8) -> u8 {
        self.volume = volume.min(100);
        self.volume
    }
}

/// Top-level `datas.yml` document.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DatasFile {
    /// Per-player preference entries matching JukeBox's `players: []` schema.
    pub players: Vec<PlayerPrefs>,
}

impl DatasFile {
    /// Parses `datas.yml` from YAML text.
    pub fn from_yaml_str(raw: &str) -> Result<Self, serde_yaml::Error> {
        if raw.trim().is_empty() {
            return Ok(Self::default());
        }
        serde_yaml::from_str(raw)
    }

    /// Serializes `datas.yml` into YAML text.
    pub fn to_yaml_string(&self) -> Result<String, serde_yaml::Error> {
        serde_yaml::to_string(self)
    }

    /// Converts the flat list into a UUID-keyed map.
    #[must_use]
    pub fn into_map(self) -> BTreeMap<StdUuid, PlayerPrefs> {
        let mut map = BTreeMap::new();
        for mut prefs in self.players {
            prefs.volume = prefs.volume.min(100);
            let mut seen = BTreeSet::new();
            prefs
                .favorites
                .retain(|f| seen.insert(f.to_ascii_lowercase()));
            if let Ok(uuid) = StdUuid::parse_str(prefs.id.trim()) {
                map.insert(uuid, prefs);
            }
        }
        map
    }

    /// Builds a [`DatasFile`] from a UUID-keyed map.
    #[must_use]
    pub fn from_map(map: &BTreeMap<StdUuid, PlayerPrefs>) -> Self {
        let mut players = Vec::with_capacity(map.len());
        for (uuid, prefs) in map {
            let mut entry = prefs.clone();
            entry.id = uuid.to_string();
            entry.volume = entry.volume.min(100);
            players.push(entry);
        }
        Self { players }
    }
}

/// Loaded configuration bundle with resolved directory paths.
#[derive(Clone, Debug)]
pub struct LoadedBundle {
    /// Resolved JukeBox directory (`../JukeBox` if present, else `data_dir`).
    pub config_dir: PathBuf,
    /// `songs/` directory to scan for `*.nbs` files.
    pub songs_dir: PathBuf,
    /// Path to `datas.yml`.
    pub datas_path: PathBuf,
    /// Parsed `config.yml`.
    pub config: JukeBoxConfig,
    /// Parsed language file (e.g. `en.yml`).
    pub messages: Messages,
    /// Non-fatal warnings encountered while loading files.
    pub warnings: Vec<String>,
}

impl LoadedBundle {
    /// Resolves sibling `../JukeBox/` when it exists, falling back to `data_dir`.
    #[must_use]
    pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
        if let Some(parent) = data_dir.parent() {
            let sibling = parent.join("JukeBox");
            if sibling.is_dir() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Loads `config.yml` and `<lang>.yml` from `config_dir`.
    #[must_use]
    pub fn load_from_dir(config_dir: &Path) -> Self {
        let mut warnings = Vec::new();
        let config_path = config_dir.join("config.yml");
        let config = match fs::read_to_string(&config_path) {
            Ok(raw) => match JukeBoxConfig::from_yaml_str(&raw) {
                Ok(c) => c,
                Err(e) => {
                    warnings.push(format!("failed to parse {}: {e}", config_path.display()));
                    JukeBoxConfig::default()
                }
            },
            Err(e) => {
                warnings.push(format!("missing {}: {e}", config_path.display()));
                JukeBoxConfig::default()
            }
        };

        let lang_file = format!("{}.yml", config.lang.trim());
        let lang_path = config_dir.join(&lang_file);
        let fallback_lang_path = config_dir.join("en.yml");
        let messages = match fs::read_to_string(&lang_path)
            .or_else(|_| fs::read_to_string(&fallback_lang_path))
        {
            Ok(raw) => match Messages::from_yaml_str(&raw) {
                Ok(m) => m,
                Err(e) => {
                    warnings.push(format!("failed to parse language file: {e}"));
                    Messages::default()
                }
            },
            Err(e) => {
                warnings.push(format!("missing language file {}: {e}", lang_path.display()));
                Messages::default()
            }
        };

        Self {
            config_dir: config_dir.to_path_buf(),
            songs_dir: config_dir.join("songs"),
            datas_path: config_dir.join("datas.yml"),
            config,
            messages,
            warnings,
        }
    }

    /// Loads player preferences from `datas.yml`.
    #[must_use]
    pub fn load_datas(&self) -> BTreeMap<StdUuid, PlayerPrefs> {
        let Ok(raw) = fs::read_to_string(&self.datas_path) else {
            return BTreeMap::new();
        };
        DatasFile::from_yaml_str(&raw)
            .map(DatasFile::into_map)
            .unwrap_or_default()
    }

    /// Persists player preferences to `datas.yml` atomically (write temp + rename).
    pub fn save_datas(&self, map: &BTreeMap<StdUuid, PlayerPrefs>) -> std::io::Result<()> {
        if !self.config.save_player_datas {
            return Ok(());
        }
        if let Some(parent) = self.datas_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let datas = DatasFile::from_map(map);
        let yaml = datas
            .to_yaml_string()
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let fname = self
            .datas_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("datas.yml");
        let tmp_path = self
            .datas_path
            .with_file_name(format!("{fname}.{}.{seq}.tmp", std::process::id()));
        fs::write(&tmp_path, yaml)?;
        if let Err(err) = fs::rename(&tmp_path, &self.datas_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
        Ok(())
    }
}
