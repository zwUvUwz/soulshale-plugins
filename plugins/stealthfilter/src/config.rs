//! Direct 1:1 YAML reader/writer for `StealthGuard` (`../StealthGuard/config.yml` & `data.yml`,
//! falling back to Soulshale's `data_dir()`).
//!
//! Preserves all existing asymmetric visibility rules (`pairs`, `all-hidden`, `blind`),
//! packet suppression toggles, lifecycle timings, personal anti-abuse settings, command
//! interception lists, and trap-safety rosters (`griefers`, `protected`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Canonical sibling directory name of legacy Java `StealthGuard`.
pub const LEGACY_DIR_NAME: &str = "StealthGuard";

/// Complete 1:1 mirror of `StealthGuard/config.yml` (v2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct StealthConfig {
    /// Configuration schema version (default `2`).
    pub config_version: u32,
    /// Asymmetric visibility & packet-level stealth configuration.
    pub visibility: VisibilityConfig,
    /// Trap-safety & grief-mitigation configuration.
    pub trap_safety: TrapSafetyConfig,
    /// Personal self-stealth limits & anti-abuse timers (`stealthguard.user`).
    pub personal: PersonalConfig,
    /// Two-step safety confirmation settings.
    pub safety: SafetyConfig,
    /// Config-driven command stealth interception lists.
    pub intercepted_commands: InterceptedCommandsConfig,
    /// Chat prefixes & message templates.
    pub messages: MessagesConfig,
}

impl Default for StealthConfig {
    fn default() -> Self {
        Self {
            config_version: 2,
            visibility: VisibilityConfig::default(),
            trap_safety: TrapSafetyConfig::default(),
            personal: PersonalConfig::default(),
            safety: SafetyConfig::default(),
            intercepted_commands: InterceptedCommandsConfig::default(),
            messages: MessagesConfig::default(),
        }
    }
}

/// Asymmetric visibility master settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct VisibilityConfig {
    /// Master switch for the asymmetric visibility engine.
    pub enabled: bool,
    /// Native packet-level stealth toggles (replaces ProtocolLib).
    pub protocol: ProtocolStealthConfig,
    /// Delayed synchronization ticks after join/respawn/world-change.
    pub lifecycle: LifecycleConfig,
}

impl Default for VisibilityConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            protocol: ProtocolStealthConfig::default(),
            lifecycle: LifecycleConfig::default(),
        }
    }
}

/// Native Soulshale packet suppression settings (1:1 with `visibility.protocol` + extensions).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct ProtocolStealthConfig {
    /// Suppress sound packets emitted by hidden players (`minecraft:sound`, `minecraft:sound_entity`).
    pub sound_suppression: bool,
    /// Maximum distance in blocks to attribute sound packets to hidden players.
    pub sound_radius: f64,
    /// Suppress particle packets emitted by hidden players (`minecraft:level_particles`).
    pub particle_suppression: bool,
    /// Maximum distance in blocks to attribute particle packets to hidden players.
    pub particle_radius: f64,
    /// Suppress entity spawn/movement/metadata/equipment/animation packets for hidden players.
    pub entity_suppression: bool,
    /// Suppress tablist entries (`minecraft:player_info_update`) for hidden players.
    pub tablist_suppression: bool,
}

impl Default for ProtocolStealthConfig {
    fn default() -> Self {
        Self {
            sound_suppression: true,
            sound_radius: 16.0,
            particle_suppression: true,
            particle_radius: 16.0,
            entity_suppression: true,
            tablist_suppression: true,
        }
    }
}

/// Delayed sync ticks preventing client tracker desync on lifecycle transitions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct LifecycleConfig {
    /// Delay after `PlayerJoin` before applying visibility rules.
    pub join_sync_delay_ticks: u64,
    /// Delay after `PlayerRespawn` before re-applying visibility rules.
    pub respawn_sync_delay_ticks: u64,
    /// Delay after `PlayerChangeWorld` before re-applying visibility rules.
    pub world_change_sync_delay_ticks: u64,
}

impl Default for LifecycleConfig {
    fn default() -> Self {
        Self {
            join_sync_delay_ticks: 5,
            respawn_sync_delay_ticks: 5,
            world_change_sync_delay_ticks: 10,
        }
    }
}

/// Trap-safety & grief-mitigation settings (`trap-safety` block).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct TrapSafetyConfig {
    /// Master switch for the trap safety engine.
    pub enabled: bool,
    /// Cancel block destruction from explosions near tracked griefer hazards.
    pub no_block_damage: bool,
    /// Cancel PvP/hazard damage to protected players.
    pub no_player_damage: bool,
    /// Protect all players from tracked griefers (overrides `protected` list).
    pub protect_all: bool,
    /// Prevent hidden players from tripping proximity traps / pressure plates / picking up items.
    pub suppress_hidden_triggers: bool,
    /// Detection radii in blocks.
    pub radius: TrapSafetyRadiusConfig,
    /// Periodic cleanup interval for ghost traps (in ticks).
    pub ghost_cleanup_interval_ticks: u64,
}

impl Default for TrapSafetyConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            no_block_damage: true,
            no_player_damage: true,
            protect_all: false,
            suppress_hidden_triggers: true,
            radius: TrapSafetyRadiusConfig::default(),
            ghost_cleanup_interval_ticks: 6000,
        }
    }
}

/// Trap safety mitigation radii in blocks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct TrapSafetyRadiusConfig {
    /// Radius around explosion origin to check for griefer explosives.
    pub explosion_block: f64,
    /// Radius around protected victim to cancel explosion damage.
    pub explosion_player: f64,
    /// Radius around burning block to cancel block burn.
    pub fire_burn: f64,
    /// Radius around fire spread event to cancel fire spread.
    pub fire_spread: f64,
    /// Radius around protected victim to cancel lava/fire damage.
    pub lava_damage: f64,
    /// Radius around protected victim to cancel fall/suffocation trap damage.
    pub fall_suffocation: f64,
}

impl Default for TrapSafetyRadiusConfig {
    fn default() -> Self {
        Self {
            explosion_block: 4.0,
            explosion_player: 6.0,
            fire_burn: 4.0,
            fire_spread: 3.0,
            lava_damage: 4.0,
            fall_suffocation: 3.0,
        }
    }
}

/// Personal self-stealth limits for `stealthguard.user`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct PersonalConfig {
    /// Maximum simultaneous players a non-admin member may hide from.
    pub max_self_hides: usize,
    /// Cooldown in seconds between `/hide` and `/show` toggles.
    pub command_cooldown_seconds: u64,
    /// PvP combat tag duration in seconds blocking `/hide`.
    pub combat_tag_seconds: u64,
}

impl Default for PersonalConfig {
    fn default() -> Self {
        Self {
            max_self_hides: 5,
            command_cooldown_seconds: 5,
            combat_tag_seconds: 10,
        }
    }
}

/// Two-step safety confirmation settings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct SafetyConfig {
    /// Require two-step confirmation in the GUI before unhiding/removing rules.
    pub confirm_unhide_rules: bool,
}

/// Config-driven command interception lists.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct InterceptedCommandsConfig {
    /// Single-target commands (arg 1 is target player).
    pub single_target: Vec<String>,
    /// Dual-target commands (checks both args 1 & 2).
    pub dual_target: Vec<String>,
    /// Subcommand-based targets (`"<cmd> <subcmd>"`).
    pub subcommand_target: Vec<String>,
    /// Reply commands routed to last whisper partner.
    pub reply: Vec<String>,
}

impl Default for InterceptedCommandsConfig {
    fn default() -> Self {
        Self {
            single_target: vec![
                "msg", "tell", "whisper", "w", "m", "pm", "dm", "message", "emsg", "etell",
                "ewhisper", "epm", "tpa", "tpahere", "etpa", "etpahere", "tpask", "etpask",
                "tprequest", "tp", "teleport", "etp", "eteleport", "tpo", "tpohere", "s", "bring",
                "tphere", "tpauto", "tpaall", "pay", "epay", "trade", "etrade", "transfer",
                "invsee", "enderchest", "echest", "seen", "escore", "profile", "info", "poke",
                "slap", "hug", "marry",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
            dual_target: vec!["tp2p", "teleport", "tp", "etp2p", "eteleport", "etp"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            subcommand_target: vec![
                "mail send",
                "email send",
                "money pay",
                "eco pay",
                "economy pay",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
            reply: vec!["r", "reply", "er", "ereply"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
        }
    }
}

/// Chat prefix & message strings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct MessagesConfig {
    /// Subsystem chat prefixes.
    pub prefix: PrefixConfig,
    /// Horizontal separator bar.
    pub bar: String,
    /// Spoofed error when a hidden player is targeted by an intercepted command.
    pub player_not_found: String,
}

impl Default for MessagesConfig {
    fn default() -> Self {
        Self {
            prefix: PrefixConfig::default(),
            bar: "&e&m==================================================".to_owned(),
            player_not_found: "&cError: Player not found.".to_owned(),
        }
    }
}

/// Chat prefixes for visibility and trap-safety messages.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct PrefixConfig {
    /// Prefix for stealth/visibility messages.
    pub visibility: String,
    /// Prefix for trap-safety messages.
    pub trap_safety: String,
}

impl Default for PrefixConfig {
    fn default() -> Self {
        Self {
            visibility: "&b&l[TàngHình]&f ".to_owned(),
            trap_safety: "&6&l[TrapSafety]&f ".to_owned(),
        }
    }
}

/// Complete 1:1 mirror of `StealthGuard/data.yml` (v1).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct StealthData {
    /// Data schema version (`1`).
    pub data_version: u32,
    /// Initialization flag from legacy StealthGuard.
    pub initialized: bool,
    /// Persisted asymmetric visibility rules.
    pub visibility: VisibilityData,
    /// Persisted trap safety rosters.
    pub trap_safety: TrapSafetyData,
}

impl Default for StealthData {
    fn default() -> Self {
        Self {
            data_version: 1,
            initialized: true,
            visibility: VisibilityData::default(),
            trap_safety: TrapSafetyData::default(),
        }
    }
}

/// Persisted visibility rules matching `data.yml`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct VisibilityData {
    /// Map of `hidden_target_name -> [observer_names_who_cannot_see_target]`.
    pub pairs: BTreeMap<String, Vec<String>>,
    /// Players hidden from everyone (`all-hidden`).
    pub all_hidden: Vec<String>,
    /// Players blinded from seeing all other players (`blind`).
    pub blind: Vec<String>,
}

/// Persisted trap-safety rosters matching `data.yml`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct TrapSafetyData {
    /// Designated griefer player names.
    pub griefers: Vec<String>,
    /// Protected player names.
    pub protected: Vec<String>,
}

/// Loaded config + data bundle together with resolved filesystem paths and any non-fatal warnings.
#[derive(Clone, Debug)]
pub struct LoadedStorage {
    /// Directory where `config.yml` and `data.yml` live (`../StealthGuard` if present, else `data_dir`).
    pub storage_dir: PathBuf,
    /// Full path to `config.yml`.
    pub config_path: PathBuf,
    /// Full path to `data.yml`.
    pub data_path: PathBuf,
    /// Parsed `StealthConfig`.
    pub config: StealthConfig,
    /// Parsed `StealthData`.
    pub data: StealthData,
    /// Non-fatal load warnings logged on enable/reload.
    pub warnings: Vec<String>,
}

/// Resolves the storage directory: prefers `../StealthGuard` next to `data_dir` when it exists
/// (seamless 1:1 drop-in migration), falling back to `data_dir`.
pub fn resolve_storage_dir(data_dir: &Path) -> PathBuf {
    if let Some(parent) = data_dir.parent() {
        let legacy = parent.join(LEGACY_DIR_NAME);
        if legacy.is_dir()
            && (legacy.join("config.yml").is_file() || legacy.join("data.yml").is_file())
        {
            return legacy;
        }
    }
    data_dir.to_path_buf()
}

/// Parses `config.yml` text into [`StealthConfig`].
pub fn parse_config_yaml(yaml: &str) -> Result<StealthConfig, serde_yaml::Error> {
    if yaml.trim().is_empty() {
        return Ok(StealthConfig::default());
    }
    serde_yaml::from_str(yaml)
}

/// Parses `data.yml` text into [`StealthData`].
pub fn parse_data_yaml(yaml: &str) -> Result<StealthData, serde_yaml::Error> {
    if yaml.trim().is_empty() {
        return Ok(StealthData::default());
    }
    serde_yaml::from_str(yaml)
}

/// Loads `config.yml` and `data.yml` from `../StealthGuard` (or `data_dir` fallback).
pub fn load_from_disk(data_dir: &Path) -> LoadedStorage {
    let storage_dir = resolve_storage_dir(data_dir);
    let config_path = storage_dir.join("config.yml");
    let data_path = storage_dir.join("data.yml");
    let mut warnings = Vec::new();

    let config = match fs::read_to_string(&config_path) {
        Ok(raw) => match parse_config_yaml(&raw) {
            Ok(cfg) => cfg,
            Err(err) => {
                warnings.push(format!(
                    "failed to parse {}: {err}; using defaults",
                    config_path.display()
                ));
                StealthConfig::default()
            }
        },
        Err(_) => {
            let defaults = StealthConfig::default();
            if let Err(err) = save_config_atomic(&config_path, &defaults) {
                warnings.push(format!(
                    "could not write default {}: {err}",
                    config_path.display()
                ));
            }
            defaults
        }
    };

    let data = match fs::read_to_string(&data_path) {
        Ok(raw) => match parse_data_yaml(&raw) {
            Ok(d) => d,
            Err(err) => {
                warnings.push(format!(
                    "failed to parse {}: {err}; using empty state",
                    data_path.display()
                ));
                StealthData::default()
            }
        },
        Err(_) => {
            let defaults = StealthData::default();
            if let Err(err) = save_data_atomic(&data_path, &defaults) {
                warnings.push(format!(
                    "could not write default {}: {err}",
                    data_path.display()
                ));
            }
            defaults
        }
    };

    LoadedStorage {
        storage_dir,
        config_path,
        data_path,
        config,
        data,
        warnings,
    }
}

/// Atomically writes `StealthConfig` to `path` via a `.tmp` sibling file.
pub fn save_config_atomic(path: &Path, cfg: &StealthConfig) -> std::io::Result<()> {
    let yaml = serde_yaml::to_string(cfg).map_err(std::io::Error::other)?;
    write_atomic(path, yaml.as_bytes())
}

/// Atomically writes `StealthData` to `path` via a `.tmp` sibling file.
pub fn save_data_atomic(path: &Path, data: &StealthData) -> std::io::Result<()> {
    let yaml = serde_yaml::to_string(data).map_err(std::io::Error::other)?;
    write_atomic(path, yaml.as_bytes())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("yml.tmp");
    fs::write(&tmp, bytes)?;
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path)
}

/// Converts legacy `&` / `§` color codes into MiniMessage markup for Soulshale [`Text::mini`].
pub fn legacy_to_minimessage(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if (c == '&' || c == '§')
            && let Some(&next) = chars.peek()
        {
            let tag = match next.to_ascii_lowercase() {
                '0' => Some("<black>"),
                '1' => Some("<dark_blue>"),
                '2' => Some("<dark_green>"),
                '3' => Some("<dark_aqua>"),
                '4' => Some("<dark_red>"),
                '5' => Some("<dark_purple>"),
                '6' => Some("<gold>"),
                '7' => Some("<gray>"),
                '8' => Some("<dark_gray>"),
                '9' => Some("<blue>"),
                'a' => Some("<green>"),
                'b' => Some("<aqua>"),
                'c' => Some("<red>"),
                'd' => Some("<light_purple>"),
                'e' => Some("<yellow>"),
                'f' => Some("<white>"),
                'k' => Some("<obfuscated>"),
                'l' => Some("<bold>"),
                'm' => Some("<strikethrough>"),
                'n' => Some("<underlined>"),
                'o' => Some("<italic>"),
                'r' => Some("<reset>"),
                _ => None,
            };
            if let Some(t) = tag {
                let _ = chars.next();
                out.push_str(t);
                continue;
            }
        }
        match c {
            '<' => out.push_str("\\<"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_stealthguard_config_and_data_read_only() {
        let cfg_path = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\StealthGuard\config.yml");
        let data_path = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\StealthGuard\data.yml");
        if cfg_path.is_file() {
            let raw = fs::read_to_string(cfg_path).expect("read real config.yml");
            let cfg = parse_config_yaml(&raw).expect("parse real config.yml");
            assert!(cfg.config_version >= 1, "expected config_version >= 1");
            assert!(cfg.visibility.enabled);
            assert!(cfg.visibility.protocol.sound_suppression);
            assert!((cfg.visibility.protocol.sound_radius - 16.0).abs() < f64::EPSILON);
            assert!(cfg.visibility.protocol.particle_suppression);
            assert!((cfg.visibility.protocol.particle_radius - 16.0).abs() < f64::EPSILON);
            assert_eq!(cfg.visibility.lifecycle.join_sync_delay_ticks, 5);
            assert_eq!(cfg.visibility.lifecycle.world_change_sync_delay_ticks, 10);
            assert!(cfg.trap_safety.enabled);
            assert!(cfg.trap_safety.no_block_damage);
            assert!(cfg.trap_safety.no_player_damage);
            assert!(!cfg.trap_safety.protect_all);
            assert!((cfg.trap_safety.radius.explosion_player - 6.0).abs() < f64::EPSILON);
            assert_eq!(cfg.personal.max_self_hides, 5);
            assert_eq!(cfg.personal.command_cooldown_seconds, 5);
            assert_eq!(cfg.personal.combat_tag_seconds, 10);
            assert!(
                cfg.intercepted_commands
                    .single_target
                    .contains(&"msg".to_owned())
            );
            assert!(
                cfg.intercepted_commands
                    .subcommand_target
                    .contains(&"mail send".to_owned())
            );
            assert!(cfg.intercepted_commands.reply.contains(&"r".to_owned()));
            assert!(cfg.messages.prefix.visibility.contains("[TàngHình]"));
        }

        if data_path.is_file() {
            let raw = fs::read_to_string(data_path).expect("read real data.yml");
            let data = parse_data_yaml(&raw).expect("parse real data.yml");
            assert_eq!(data.data_version, 1);
            assert!(data.initialized);
            assert_eq!(
                data.visibility.pairs.get("NTTQUIEEN"),
                Some(&vec!["+Betu_Sama".to_owned()])
            );
            assert!(data.visibility.all_hidden.is_empty());
            assert!(data.visibility.blind.is_empty());
            assert_eq!(data.trap_safety.griefers, vec!["+Betu_Sama".to_owned()]);
            assert_eq!(data.trap_safety.protected, vec!["NTTQUIEEN".to_owned()]);
        }
    }

    #[test]
    fn persistence_round_trip_preserves_all_rules() {
        let dir = std::env::temp_dir().join(format!("stealthfilter_rt_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");

        let mut data = StealthData::default();
        data.visibility.pairs.insert(
            "NTTQUIEEN".to_owned(),
            vec!["+Betu_Sama".to_owned(), "Bob".to_owned()],
        );
        data.visibility.all_hidden.push("GhostAdmin".to_owned());
        data.visibility.blind.push("BlindPlayer".to_owned());
        data.trap_safety.griefers.push("+Betu_Sama".to_owned());
        data.trap_safety.protected.push("NTTQUIEEN".to_owned());

        let data_path = dir.join("data.yml");
        save_data_atomic(&data_path, &data).expect("save data.yml");

        let raw = fs::read_to_string(&data_path).expect("read back data.yml");
        let parsed = parse_data_yaml(&raw).expect("parse saved data.yml");
        assert_eq!(parsed, data);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_color_translation_handles_formatting_and_escapes() {
        let rendered = legacy_to_minimessage("&b&l[TàngHình]&f Hello <world>");
        assert_eq!(rendered, "<aqua><bold>[TàngHình]<white> Hello \\<world>");
    }
}
