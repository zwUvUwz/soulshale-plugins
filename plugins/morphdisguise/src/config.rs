//! Direct YAML/JSON configuration loader compatible with sibling `../LibsDisguises/`
//! (falling back to `data_dir()`).
//!
//! Supported files:
//! - `configs/libsdisguises.yml`
//! - `configs/disguises.yml`
//! - `configs/self_disguise.yml`
//! - `configs/sounds.yml`
//! - `configs/commands.yml`
//! - `internal/preferences.json`
//! - `Translations/disguises.yml`

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_yaml::Value as YamlValue;

/// Core settings parsed from `configs/libsdisguises.yml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct LibsDisguisesConfig {
    /// MineSkin API key (`N/A` if unset).
    #[serde(rename = "MineSkinAPIKey")]
    pub mineskin_api_key: String,
    /// Whether to contact Mojang servers for player disguise skins.
    pub contact_mojang_servers: bool,
    /// URL template for resolving player UUIDs.
    #[serde(rename = "UUIDResolvingUrl")]
    pub uuid_resolving_url: Option<String>,
    /// Notify permitted admins on plugin updates.
    pub notify_update: bool,
    /// Auto-update flag.
    pub auto_update: bool,
    /// Update channel (`SAME_BUILDS`, `RELEASES`, `SNAPSHOTS`).
    pub updates_branch: String,
    /// Paper dynamic filename flag.
    pub dynamic_filenames: bool,
    /// Verbose missing config output.
    pub verbose_config: bool,
    /// Changed config output.
    pub changed_config: bool,
    /// Auto-update config flag.
    pub update_config: bool,
    /// Randomize non-player disguise UUIDs.
    #[serde(rename = "RandomUUIDs")]
    pub random_uuids: bool,
    /// Generate unique UUID per player disguise.
    #[serde(rename = "UniquePlayerUUID")]
    pub unique_player_uuid: bool,
    /// Legacy PacketEvents update suppression flag (unused — zero packetevents).
    pub never_update_packet_events: bool,
    /// Persist fetched GameProfiles.
    pub save_game_profiles: bool,
    /// Refresh GameProfiles when players rejoin.
    pub update_game_profiles: bool,
    /// Whether disguise expiry timers pause while offline.
    pub dynamic_expiry: bool,
    /// Verbose startup logging.
    pub verbose_logging: bool,
    /// Compatibility settings.
    pub compatibility: CompatibilityConfig,
}

impl Default for LibsDisguisesConfig {
    fn default() -> Self {
        Self {
            mineskin_api_key: "N/A".to_owned(),
            contact_mojang_servers: true,
            uuid_resolving_url: Some(
                "https://api.mojang.com/users/profiles/minecraft/%s".to_owned(),
            ),
            notify_update: true,
            auto_update: true,
            updates_branch: "SAME_BUILDS".to_owned(),
            dynamic_filenames: true,
            verbose_config: false,
            changed_config: false,
            update_config: true,
            random_uuids: true,
            unique_player_uuid: true,
            never_update_packet_events: true,
            save_game_profiles: true,
            update_game_profiles: true,
            dynamic_expiry: false,
            verbose_logging: false,
            compatibility: CompatibilityConfig::default(),
        }
    }
}

/// Nested `Compatibility` section inside `configs/libsdisguises.yml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct CompatibilityConfig {
    /// Emit an invisible marker entity for VoiceChat compatibility.
    pub voice_chat: bool,
}

impl Default for CompatibilityConfig {
    fn default() -> Self {
        Self { voice_chat: true }
    }
}

/// Self-disguise settings parsed from `configs/self_disguise.yml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct SelfDisguiseConfig {
    /// Hide armor slots from the disguised player's self view.
    pub remove_armor: bool,
    /// Hide held items from the disguised player's self view.
    pub remove_held_item: bool,
    /// Allow equipment hiding in creative mode.
    pub remove_creative_equipment: bool,
    /// Global switch for viewing self disguises.
    pub view_self_disguises: bool,
    /// Whether players see their own disguise by default.
    pub view_self_disguises_default: bool,
    /// Hide self disguise while riding an entity.
    pub hide_self_disguises_when_riding: bool,
    /// Apply scale attribute to match disguise hitbox/eye height.
    pub self_disguises_scaling: bool,
    /// Minimum self-disguise scale.
    pub self_disguises_scale_min: f64,
    /// Maximum self-disguise scale.
    pub self_disguises_scale_max: f64,
    /// Play disguise sounds to the disguised player themselves.
    pub hear_self_disguise: bool,
    /// How to render oversized self disguises (`VISIBLE`, `SCALED`, `HIDDEN`).
    pub tall_self_disguises: TallSelfDisguiseMode,
}

impl Default for SelfDisguiseConfig {
    fn default() -> Self {
        Self {
            remove_armor: true,
            remove_held_item: false,
            remove_creative_equipment: false,
            view_self_disguises: true,
            view_self_disguises_default: true,
            hide_self_disguises_when_riding: false,
            self_disguises_scaling: false,
            self_disguises_scale_min: 0.06,
            self_disguises_scale_max: 1.0,
            hear_self_disguise: true,
            tall_self_disguises: TallSelfDisguiseMode::Scaled,
        }
    }
}

/// Strategy for oversized self disguises (`configs/self_disguise.yml` `TallSelfDisguises`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum TallSelfDisguiseMode {
    /// Display oversized self disguises at full size.
    Visible,
    /// Scale down oversized self disguises.
    #[default]
    Scaled,
    /// Hide oversized self disguises from the owner.
    Hidden,
}

/// Command settings parsed from `configs/commands.yml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct CommandsConfig {
    /// Disallow players from using `setInvisible` via command.
    pub disable_invisibility: bool,
    /// Persist `/dvs` and `/dvb` user toggles to `internal/preferences.json`.
    pub save_user_preferences: bool,
    /// Permission behavior sub-section.
    pub permissions: CommandPermissionsConfig,
    /// Max radius for `/disguiseradius`.
    pub disguise_radius_max: u32,
    /// Max radius for `/undisguiseradius`.
    pub undisguise_radius_max: u32,
    /// Seconds before `/disguiseentity` click expires.
    pub disguise_entity_expire: u32,
    /// Seconds before `/disguiseclone` click expires.
    pub disguise_clone_expire: u32,
    /// Max stored clone disguises.
    pub disguise_clone_size: u32,
    /// Minimum allowed scale value.
    pub min_scale: f64,
    /// Maximum allowed scale value.
    pub max_scale: f64,
}

impl Default for CommandsConfig {
    fn default() -> Self {
        Self {
            disable_invisibility: false,
            save_user_preferences: true,
            permissions: CommandPermissionsConfig::default(),
            disguise_radius_max: 50,
            undisguise_radius_max: 50,
            disguise_entity_expire: 10,
            disguise_clone_expire: 10,
            disguise_clone_size: 3,
            min_scale: 0.0,
            max_scale: 50.0,
        }
    }
}

/// Nested `Permissions` block in `configs/commands.yml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct CommandPermissionsConfig {
    /// Require explicit option permissions instead of granting all under `libsdisguises.disguise.<type>`.
    pub explicit_disguises: bool,
    /// Default command visibility (`true`, `false`, `OP`, `NOT_OP`).
    #[serde(deserialize_with = "deserialize_see_commands")]
    pub see_commands: String,
}

impl Default for CommandPermissionsConfig {
    fn default() -> Self {
        Self {
            explicit_disguises: false,
            see_commands: "TRUE".to_owned(),
        }
    }
}

fn deserialize_see_commands<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let val = YamlValue::deserialize(deserializer)?;
    match val {
        YamlValue::Bool(true) => Ok("TRUE".to_owned()),
        YamlValue::Bool(false) => Ok("FALSE".to_owned()),
        YamlValue::String(s) => Ok(s.to_ascii_uppercase()),
        _ => Ok("TRUE".to_owned()),
    }
}

/// Sound translation settings parsed from `configs/sounds.yml`.
#[derive(Clone, Debug)]
pub struct SoundsConfig {
    /// Rewrite entity sounds to match disguise type.
    pub disguise_sounds: bool,
    /// Emit synthetic idle sounds for silent base entities.
    pub play_idle_sounds: bool,
    /// Client sound category mode (`DISGUISE`, `ACTUAL`, or explicit category).
    pub sound_category: String,
    /// Custom named sound groups (`group_name -> sound_category/mappings`).
    pub groups: BTreeMap<String, SoundGroupDef>,
}

impl Default for SoundsConfig {
    fn default() -> Self {
        Self {
            disguise_sounds: true,
            play_idle_sounds: false,
            sound_category: "DISGUISE".to_owned(),
            groups: BTreeMap::new(),
        }
    }
}

/// Sound entry inside a custom sound group.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundEntryDef {
    /// Minecraft resource location (e.g. `minecraft:entity.zombie.ambient`) or group alias.
    pub sound: String,
    /// Volume multiplier.
    pub volume: f32,
    /// Fixed pitch (if provided).
    pub pitch: Option<f32>,
    /// Minimum random pitch.
    pub pitch_min: Option<f32>,
    /// Maximum random pitch.
    pub pitch_max: Option<f32>,
    /// Relative selection weight.
    pub weight: f32,
}

/// Custom sound group parsed from `configs/sounds.yml`.
#[derive(Clone, Debug, Default)]
pub struct SoundGroupDef {
    /// Sound category override (e.g. `HOSTILE`, `DISGUISE`).
    pub category: Option<String>,
    /// Idle sounds.
    pub idle: Vec<SoundEntryDef>,
    /// Hurt sounds.
    pub hurt: Vec<SoundEntryDef>,
    /// Death sounds.
    pub death: Vec<SoundEntryDef>,
    /// Step sounds.
    pub step: Vec<SoundEntryDef>,
    /// Direct resource-location remaps (`minecraft:entity.cow.ambient -> [...]`).
    pub remaps: BTreeMap<String, Vec<SoundEntryDef>>,
}

/// Persisted user preferences (`internal/preferences.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserPreferences {
    /// UUID strings of players who toggled self-disguise view opposite of default.
    pub selfdisguise: Vec<String>,
    /// UUID strings of players who toggled disguise notify bar.
    pub notifybar: Vec<String>,
}

impl UserPreferences {
    /// Converts `selfdisguise` list to a fast lookup set (lowercase).
    pub fn self_disguise_set(&self) -> HashSet<String> {
        self.selfdisguise
            .iter()
            .map(|s| s.to_ascii_lowercase())
            .collect()
    }
}

/// Complete configuration bundle loaded for `morphdisguise`.
#[derive(Clone, Debug, Default)]
pub struct MorphConfig {
    /// `configs/libsdisguises.yml`
    pub main: LibsDisguisesConfig,
    /// `configs/self_disguise.yml`
    pub self_disguise: SelfDisguiseConfig,
    /// `configs/commands.yml`
    pub commands: CommandsConfig,
    /// `configs/sounds.yml`
    pub sounds: SoundsConfig,
    /// Custom disguise presets from `configs/disguises.yml` (`lowercase key -> raw disguise command`).
    pub presets: BTreeMap<String, String>,
    /// Original-cased preset names (`lowercase key -> display name`).
    pub preset_names: BTreeMap<String, String>,
    /// Entity type display translations from `Translations/disguises.yml`.
    pub translations: BTreeMap<String, String>,
    /// Persisted preferences from `internal/preferences.json`.
    pub preferences: UserPreferences,
}

/// Result returned by [`load_from_disk`].
#[derive(Clone, Debug)]
pub struct LoadedConfig {
    /// Resolved storage root (`../LibsDisguises` if present, else `data_dir`).
    pub storage_dir: PathBuf,
    /// Path to `internal/preferences.json`.
    pub preferences_path: PathBuf,
    /// Parsed config bundle.
    pub config: MorphConfig,
    /// Non-fatal warnings encountered while parsing optional files.
    pub warnings: Vec<String>,
}

/// Resolves storage directory: prefers sibling `../LibsDisguises` if it exists, otherwise `data_dir`.
pub fn resolve_storage_dir(data_dir: &Path) -> PathBuf {
    if let Some(parent) = data_dir.parent() {
        let sibling = parent.join("LibsDisguises");
        if sibling.is_dir() {
            return sibling;
        }
    }
    data_dir.to_path_buf()
}

/// Loads all LibsDisguises-compatible config files from sibling `../LibsDisguises/` or `data_dir`.
pub fn load_from_disk(data_dir: &Path) -> LoadedConfig {
    let storage_dir = resolve_storage_dir(data_dir);
    let preferences_path = storage_dir.join("internal").join("preferences.json");
    let mut config = MorphConfig::default();
    let mut warnings = Vec::new();

    // 1. configs/libsdisguises.yml
    let main_path = storage_dir.join("configs").join("libsdisguises.yml");
    if main_path.is_file() {
        match fs::read_to_string(&main_path) {
            Ok(raw) => match serde_yaml::from_str::<LibsDisguisesConfig>(&raw) {
                Ok(parsed) => config.main = parsed,
                Err(err) => warnings.push(format!("failed to parse {}: {err}", main_path.display())),
            },
            Err(err) => warnings.push(format!("failed to read {}: {err}", main_path.display())),
        }
    }

    // 2. configs/self_disguise.yml
    let self_path = storage_dir.join("configs").join("self_disguise.yml");
    if self_path.is_file() {
        match fs::read_to_string(&self_path) {
            Ok(raw) => match serde_yaml::from_str::<SelfDisguiseConfig>(&raw) {
                Ok(parsed) => config.self_disguise = parsed,
                Err(err) => warnings.push(format!("failed to parse {}: {err}", self_path.display())),
            },
            Err(err) => warnings.push(format!("failed to read {}: {err}", self_path.display())),
        }
    }

    // 3. configs/commands.yml
    let cmd_path = storage_dir.join("configs").join("commands.yml");
    if cmd_path.is_file() {
        match fs::read_to_string(&cmd_path) {
            Ok(raw) => match serde_yaml::from_str::<CommandsConfig>(&raw) {
                Ok(parsed) => config.commands = parsed,
                Err(err) => warnings.push(format!("failed to parse {}: {err}", cmd_path.display())),
            },
            Err(err) => warnings.push(format!("failed to read {}: {err}", cmd_path.display())),
        }
    }

    // 4. configs/disguises.yml
    let disguises_path = storage_dir.join("configs").join("disguises.yml");
    if disguises_path.is_file() {
        match fs::read_to_string(&disguises_path) {
            Ok(raw) => match parse_disguises_yml(&raw) {
                Ok((presets, names)) => {
                    config.presets = presets;
                    config.preset_names = names;
                }
                Err(err) => {
                    warnings.push(format!("failed to parse {}: {err}", disguises_path.display()));
                }
            },
            Err(err) => warnings.push(format!(
                "failed to read {}: {err}",
                disguises_path.display()
            )),
        }
    }

    // 5. configs/sounds.yml
    let sounds_path = storage_dir.join("configs").join("sounds.yml");
    if sounds_path.is_file() {
        match fs::read_to_string(&sounds_path) {
            Ok(raw) => match parse_sounds_yml(&raw) {
                Ok(parsed) => config.sounds = parsed,
                Err(err) => {
                    warnings.push(format!("failed to parse {}: {err}", sounds_path.display()));
                }
            },
            Err(err) => warnings.push(format!("failed to read {}: {err}", sounds_path.display())),
        }
    }

    // 6. internal/preferences.json
    if preferences_path.is_file() {
        match fs::read_to_string(&preferences_path) {
            Ok(raw) => match serde_json::from_str::<UserPreferences>(&raw) {
                Ok(parsed) => config.preferences = parsed,
                Err(err) => warnings.push(format!(
                    "failed to parse {}: {err}",
                    preferences_path.display()
                )),
            },
            Err(err) => warnings.push(format!(
                "failed to read {}: {err}",
                preferences_path.display()
            )),
        }
    }

    // 7. Translations/disguises.yml
    let trans_path = storage_dir.join("Translations").join("disguises.yml");
    if trans_path.is_file() {
        match fs::read_to_string(&trans_path) {
            Ok(raw) => match parse_translations_yml(&raw) {
                Ok(map) => config.translations = map,
                Err(err) => {
                    warnings.push(format!("failed to parse {}: {err}", trans_path.display()));
                }
            },
            Err(err) => warnings.push(format!("failed to read {}: {err}", trans_path.display())),
        }
    }

    LoadedConfig {
        storage_dir,
        preferences_path,
        config,
        warnings,
    }
}

/// Parsed `(presets_map, display_names_map)` returned by [`parse_disguises_yml`].
pub type DisguisePresetsMap = (BTreeMap<String, String>, BTreeMap<String, String>);

/// Parses `configs/disguises.yml` extracting the `Disguises:` preset map.
pub fn parse_disguises_yml(
    raw: &str,
) -> std::result::Result<DisguisePresetsMap, serde_yaml::Error> {
    let root: YamlValue = serde_yaml::from_str(raw)?;
    let mut presets = BTreeMap::new();
    let mut names = BTreeMap::new();

    if let Some(map) = root
        .get("Disguises")
        .or_else(|| root.get("disguises"))
        .and_then(YamlValue::as_mapping)
    {
        for (k, v) in map {
            if let (Some(key_str), Some(val_str)) = (k.as_str(), v.as_str()) {
                let lower = key_str.trim().to_ascii_lowercase();
                if !lower.is_empty() && !val_str.trim().is_empty() {
                    presets.insert(lower.clone(), val_str.trim().to_owned());
                    names.insert(lower, key_str.trim().to_owned());
                }
            }
        }
    }
    Ok((presets, names))
}

/// Parses `configs/sounds.yml` tolerating LibsDisguises' example `GroupName` YAML shape.
pub fn parse_sounds_yml(raw: &str) -> std::result::Result<SoundsConfig, serde_yaml::Error> {
    let root: YamlValue = serde_yaml::from_str(raw)?;
    let mut cfg = SoundsConfig::default();

    let Some(map) = root.as_mapping() else {
        return Ok(cfg);
    };

    for (k, v) in map {
        let Some(key) = k.as_str() else { continue };
        match key {
            "DisguiseSounds" => {
                if let Some(b) = v.as_bool() {
                    cfg.disguise_sounds = b;
                }
            }
            "PlayIdleSounds" => {
                if let Some(b) = v.as_bool() {
                    cfg.play_idle_sounds = b;
                }
            }
            "SoundCategory" => {
                if let Some(s) = v.as_str() {
                    cfg.sound_category = s.to_ascii_uppercase();
                }
            }
            // LibsDisguises documents that the example group name is ignored.
            "GroupName" => {}
            group_name => {
                if let Some(group_map) = v.as_mapping() {
                    let group = parse_sound_group(group_map);
                    cfg.groups.insert(group_name.to_ascii_uppercase(), group);
                }
            }
        }
    }

    Ok(cfg)
}

fn parse_sound_group(map: &serde_yaml::Mapping) -> SoundGroupDef {
    let mut group = SoundGroupDef::default();
    for (k, v) in map {
        let Some(key) = k.as_str() else { continue };
        match key {
            "Category" => {
                group.category = v.as_str().map(str::to_ascii_uppercase);
            }
            "Idle" => group.idle = parse_sound_entries(v),
            "Hurt" => group.hurt = parse_sound_entries(v),
            "Death" => group.death = parse_sound_entries(v),
            "Step" => group.step = parse_sound_entries(v),
            other if other.contains(':') => {
                group.remaps.insert(other.to_owned(), parse_sound_entries(v));
            }
            _ => {}
        }
    }
    group
}

fn parse_sound_entries(val: &YamlValue) -> Vec<SoundEntryDef> {
    let Some(seq) = val.as_sequence() else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(seq.len());
    for item in seq {
        match item {
            YamlValue::String(s) => out.push(SoundEntryDef {
                sound: s.clone(),
                volume: 1.0,
                pitch: None,
                pitch_min: None,
                pitch_max: None,
                weight: 1.0,
            }),
            YamlValue::Mapping(m) => {
                let mut entry = SoundEntryDef {
                    sound: String::new(),
                    volume: 1.0,
                    pitch: None,
                    pitch_min: None,
                    pitch_max: None,
                    weight: 1.0,
                };
                for (mk, mv) in m {
                    let Some(k) = mk.as_str() else { continue };
                    match k {
                        "Volume" => {
                            if let Some(f) = mv.as_f64() {
                                entry.volume = f as f32;
                            }
                        }
                        "Pitch" => {
                            if let Some(f) = mv.as_f64() {
                                entry.pitch = Some(f as f32);
                            }
                        }
                        "PitchMin" => {
                            if let Some(f) = mv.as_f64() {
                                entry.pitch_min = Some(f as f32);
                            }
                        }
                        "PitchMax" => {
                            if let Some(f) = mv.as_f64() {
                                entry.pitch_max = Some(f as f32);
                            }
                        }
                        "Weight" => {
                            if let Some(f) = mv.as_f64() {
                                entry.weight = f as f32;
                            }
                        }
                        sound_key => {
                            if entry.sound.is_empty() {
                                entry.sound = sound_key.to_owned();
                                if let Some(nested) = mv.as_mapping() {
                                    apply_sound_params(nested, &mut entry);
                                }
                            }
                        }
                    }
                }
                if !entry.sound.is_empty() {
                    out.push(entry);
                }
            }
            _ => {}
        }
    }
    out
}

fn apply_sound_params(map: &serde_yaml::Mapping, entry: &mut SoundEntryDef) {
    for (k, v) in map {
        let Some(key) = k.as_str() else { continue };
        let Some(f) = v.as_f64() else { continue };
        match key {
            "Volume" => entry.volume = f as f32,
            "Pitch" => entry.pitch = Some(f as f32),
            "PitchMin" => entry.pitch_min = Some(f as f32),
            "PitchMax" => entry.pitch_max = Some(f as f32),
            "Weight" => entry.weight = f as f32,
            _ => {}
        }
    }
}

/// Parses `Translations/disguises.yml` (`"Cow": "Cow"` -> normalized lowercase key lookup).
pub fn parse_translations_yml(
    raw: &str,
) -> std::result::Result<BTreeMap<String, String>, serde_yaml::Error> {
    let root: YamlValue = serde_yaml::from_str(raw)?;
    let mut map = BTreeMap::new();
    if let Some(entries) = root.as_mapping() {
        for (k, v) in entries {
            if let (Some(key), Some(val)) = (k.as_str(), v.as_str()) {
                let norm = key.trim().to_ascii_lowercase().replace(' ', "_");
                map.insert(norm, val.to_owned());
            }
        }
    }
    Ok(map)
}

/// Atomically writes `preferences.json` using a temp file rename in the same directory.
pub fn save_preferences_atomic(path: &Path, prefs: &UserPreferences) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string(prefs)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json)?;
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}
