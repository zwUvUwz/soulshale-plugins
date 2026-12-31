//! Complete 1:1 BetterRTP YAML configuration loader, resolver, and editor.
//!
//! Reads directly from sibling `../BetterRTP/` (falling back to `data_dir()`):
//! - `config.yml` (Settings, Respect, Cooldown, Delay, Queue, Default, BlacklistedBlocks,
//!   DisabledWorlds, CustomWorlds, Overrides, WorldType, PermissionGroup)
//! - `economy.yml` (Economy, Hunger, CustomWorlds.Prices)
//! - `effects.yml` (Sounds, Titles, Particles, Invincible, Potions)
//! - `locations.yml` (Enabled, RequirePermission, UseLocationIfAvailable, UseLocationsInSameWorld, Locations)
//! - `placeholders.yml` (Config.TimeFormat, Config.CanRTP)
//! - `signs.yml` (Settings.Enabled, Settings.Title)

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_yaml::Value;

use crate::error::WildRtpError;

/// Default `config.toml` written into `plugins/wildrtp/config.toml` on first boot.
pub const DEFAULT_PLUGIN_CONFIG_TOML: &str = r#"# WildRtp native plugin configuration (1:1 BetterRTP replacement)
# By default, WildRtp reads BetterRTP configs and data/database.db from ../BetterRTP/
# if that directory exists, falling back to this plugin's own data directory.

# Optional explicit path to a BetterRTP directory:
# betterrtp_dir = "../BetterRTP"
"#;

/// Optional plugin-level TOML configuration (`plugins/wildrtp/config.toml`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct PluginConfig {
    /// Optional explicit directory containing BetterRTP YAML files and `data/database.db`.
    pub betterrtp_dir: Option<String>,
    /// Optional explicit directory containing BetterRTPAddons YAML files and SQLite DBs.
    pub addons_dir: Option<String>,
}

impl PluginConfig {
    /// Loads `config.toml` if present, returning defaults otherwise.
    pub fn load_from_path(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        toml::from_str(&raw).unwrap_or_default()
    }

    /// Resolves the active BetterRTP directory: explicit override -> sibling `../BetterRTP` -> `data_dir`.
    pub fn resolve_betterrtp_dir(&self, data_dir: &Path) -> PathBuf {
        if let Some(ref custom) = self.betterrtp_dir {
            let p = PathBuf::from(custom);
            if p.is_absolute() {
                return p;
            }
            return data_dir.join(p);
        }
        if let Some(parent) = data_dir.parent() {
            let sibling = parent.join("BetterRTP");
            if sibling.is_dir() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Resolves the active SQLite database path (`<betterrtp_dir>/data/database.db`).
    pub fn resolve_db_path(&self, betterrtp_dir: &Path) -> PathBuf {
        betterrtp_dir.join("data").join("database.db")
    }
}

/// RTP coordinate sampling shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RtpShape {
    /// Square annulus (`max(|dx|, |dz|) in [min_radius, max_radius]`).
    #[default]
    Square,
    /// Circular annulus (`sqrt(dx^2 + dz^2) in [min_radius, max_radius]`).
    Circle,
}

impl RtpShape {
    /// Parses a BetterRTP shape string (`square` or `circle`, case-insensitive).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "square" => Some(Self::Square),
            "circle" => Some(Self::Circle),
            _ => None,
        }
    }

    /// Canonical lowercase label matching BetterRTP YAML.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Square => "square",
            Self::Circle => "circle",
        }
    }
}

/// BetterRTP world terrain search mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RtpWorldType {
    /// Standard open-sky overworld / end terrain scan (top-down from `max_y`).
    #[default]
    Normal,
    /// Enclosed ceiling Nether scan (stays strictly below bedrock roof `y < 127`).
    Nether,
}

impl RtpWorldType {
    /// Parses a BetterRTP `WorldType` entry (`NORMAL` or `NETHER`, case-insensitive).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "NORMAL" | "OVERWORLD" | "THE_END" | "END" => Some(Self::Normal),
            "NETHER" | "THE_NETHER" => Some(Self::Nether),
            _ => None,
        }
    }

    /// Canonical uppercase label matching BetterRTP YAML.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Nether => "NETHER",
        }
    }
}

/// Particle burst pattern from `effects.yml`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ParticleShape {
    /// Expanding radial burst.
    #[default]
    Explode,
    /// Vertical cylinder scan around player.
    Scan,
    /// Swirling column teleport effect.
    Teleport,
}

impl ParticleShape {
    /// Parses a particle shape name (case-insensitive).
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_uppercase().as_str() {
            "SCAN" => Self::Scan,
            "TELEPORT" => Self::Teleport,
            _ => Self::Explode,
        }
    }

    /// Canonical display name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Explode => "EXPLODE",
            Self::Scan => "SCAN",
            Self::Teleport => "TELEPORT",
        }
    }
}

/// Protection plugin integration toggles from `Settings.Respect`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RespectSettings {
    /// MinePlots integration toggle.
    pub mine_plots: bool,
    /// WorldGuard integration toggle.
    pub world_guard: bool,
    /// GriefPrevention integration toggle.
    pub grief_prevention: bool,
    /// Towny integration toggle.
    pub towny: bool,
    /// RedProtect integration toggle.
    pub red_protect: bool,
    /// FactionsUUID integration toggle.
    pub factions_uuid: bool,
    /// Lands integration toggle.
    pub lands: bool,
    /// Residence integration toggle.
    pub residence: bool,
    /// KingdomsX integration toggle.
    pub kingdoms_x: bool,
    /// hClaims integration toggle.
    pub h_claims: bool,
    /// GriefDefender integration toggle.
    pub grief_defender: bool,
    /// UltimateClaims integration toggle.
    pub ultimate_claims: bool,
    /// Pueblos integration toggle.
    pub pueblos: bool,
    /// SaberFactions integration toggle.
    pub saber_factions: bool,
    /// HuskTowns integration toggle.
    pub husk_towns: bool,
    /// FactionsBridge integration toggle.
    pub factions_bridge: bool,
    /// CrashClaim integration toggle.
    pub crash_claim: bool,
}

impl RespectSettings {
    /// Returns `true` if any claim/region protection check is enabled.
    pub const fn any_enabled(&self) -> bool {
        self.mine_plots
            || self.world_guard
            || self.grief_prevention
            || self.towny
            || self.red_protect
            || self.factions_uuid
            || self.lands
            || self.residence
            || self.kingdoms_x
            || self.h_claims
            || self.grief_defender
            || self.ultimate_claims
            || self.pueblos
            || self.saber_factions
            || self.husk_towns
            || self.factions_bridge
            || self.crash_claim
    }
}

/// First-join automatic RTP configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirstJoinSettings {
    /// Whether players are randomly teleported on their first join.
    pub enabled: bool,
    /// Target world for first-join RTP.
    pub world: String,
    /// Whether to save the first RTP spot as respawn anchor/point.
    pub set_as_respawn: bool,
}

impl Default for FirstJoinSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            world: "world".to_owned(),
            set_as_respawn: false,
        }
    }
}

/// Cooldown settings from `Settings.Cooldown`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CooldownSettings {
    /// Whether cooldowns are enforced.
    pub enabled: bool,
    /// Lock player permanently after this many RTPs (`0` = unlimited).
    pub lock_after: i64,
    /// Default cooldown duration in seconds.
    pub time_secs: i64,
    /// Whether cooldowns are tracked separately per world.
    pub per_world: bool,
}

impl Default for CooldownSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            lock_after: 0,
            time_secs: 600,
            per_world: false,
        }
    }
}

/// Warmup delay settings from `Settings.Delay`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DelaySettings {
    /// Whether warmup delay before teleport is enabled.
    pub enabled: bool,
    /// Warmup duration in seconds (`0` disables delay).
    pub time_secs: u64,
    /// Cancel warmup if the player moves.
    pub cancel_on_move: bool,
}

impl Default for DelaySettings {
    fn default() -> Self {
        Self {
            enabled: true,
            time_secs: 5,
            cancel_on_move: true,
        }
    }
}

/// File logger settings from `Settings.Logger`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoggerSettings {
    /// Whether to append RTP events to `log.txt`.
    pub enabled: bool,
    /// Whether to echo RTP events to server console.
    pub log_to_console: bool,
    /// Timestamp format string (Java-style, converted for chrono).
    pub format: String,
}

impl Default for LoggerSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            log_to_console: false,
            format: "yyyy-MM-dd HH:mm:ss".to_owned(),
        }
    }
}

/// Top-level `Settings` section from `config.yml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneralSettings {
    /// External protection hooks to respect.
    pub respect: RespectSettings,
    /// Emit verbose debug logs.
    pub debugger: bool,
    /// Chunk preload radius around safe location.
    pub preload_radius: i32,
    /// Maximum random coordinate attempts before failing.
    pub max_attempts: u32,
    /// First-join RTP settings.
    pub rtp_on_first_join: FirstJoinSettings,
    /// Cooldown settings.
    pub cooldown: CooldownSettings,
    /// Warmup delay settings.
    pub delay: DelaySettings,
    /// Whether pre-warmed safe-location queue is enabled.
    pub queue_enabled: bool,
    /// Disable update checks (no-op in native Rust).
    pub disable_updater: bool,
    /// RTP file/console logger settings.
    pub logger: LoggerSettings,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            respect: RespectSettings::default(),
            debugger: false,
            preload_radius: 5,
            max_attempts: 32,
            rtp_on_first_join: FirstJoinSettings::default(),
            cooldown: CooldownSettings::default(),
            delay: DelaySettings::default(),
            queue_enabled: true,
            disable_updater: false,
            logger: LoggerSettings::default(),
        }
    }
}

/// Default world sampling parameters from `Default:`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldDefaults {
    /// Use the Minecraft world border instead of configured center/max radius.
    pub use_world_border: bool,
    /// Allowed biome names (empty = all biomes allowed).
    pub biomes: Vec<String>,
    /// Maximum radius in blocks from center.
    pub max_radius: i32,
    /// Minimum radius in blocks from center.
    pub min_radius: i32,
    /// Center X block coordinate.
    pub center_x: i32,
    /// Center Z block coordinate.
    pub center_z: i32,
    /// Coordinate distribution shape (`square` or `circle`).
    pub shape: RtpShape,
    /// Highest Y coordinate to scan.
    pub max_y: i32,
    /// Lowest Y coordinate to scan.
    pub min_y: i32,
    /// Automatically RTP players when they respawn after death.
    pub rtp_on_death: bool,
}

impl Default for WorldDefaults {
    fn default() -> Self {
        Self {
            use_world_border: false,
            biomes: Vec::new(),
            max_radius: 1000,
            min_radius: 10,
            center_x: 0,
            center_z: 0,
            shape: RtpShape::Square,
            max_y: 320,
            min_y: 0,
            rtp_on_death: false,
        }
    }
}

/// Per-world override parameters from `CustomWorlds:`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CustomWorldConfig {
    /// Override `UseWorldBorder`.
    pub use_world_border: Option<bool>,
    /// Override `Biomes`.
    pub biomes: Option<Vec<String>>,
    /// Override `MaxRadius`.
    pub max_radius: Option<i32>,
    /// Override `MinRadius`.
    pub min_radius: Option<i32>,
    /// Override `CenterX`.
    pub center_x: Option<i32>,
    /// Override `CenterZ`.
    pub center_z: Option<i32>,
    /// Override `Price`.
    pub price: Option<f64>,
    /// Override `Shape`.
    pub shape: Option<RtpShape>,
    /// Override `MaxY`.
    pub max_y: Option<i32>,
    /// Override `MinY`.
    pub min_y: Option<i32>,
    /// Override `Cooldown` in seconds.
    pub cooldown_secs: Option<i64>,
    /// Override `RTPOnDeath`.
    pub rtp_on_death: Option<bool>,
    /// Optional priority (used inside `PermissionGroup`).
    pub priority: i32,
}

/// Permission group override block (`PermissionGroup:` in `config.yml`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PermissionGroupConfig {
    /// Whether permission groups are active.
    pub enabled: bool,
    /// Map of `group_name -> (world_name -> CustomWorldConfig)`.
    pub groups: BTreeMap<String, BTreeMap<String, CustomWorldConfig>>,
}

/// Parsed `config.yml`.
#[derive(Clone, Debug, PartialEq)]
pub struct MainConfig {
    /// Active language filename (e.g. `en.yml`).
    pub language_file: String,
    /// Global `Settings` section.
    pub settings: GeneralSettings,
    /// Global `Default` world parameters.
    pub default_world: WorldDefaults,
    /// Disallowed landing block names (normalized lowercase).
    pub blacklisted_blocks: Vec<String>,
    /// Worlds where `/rtp` is disabled unless overridden.
    pub disabled_worlds: Vec<String>,
    /// Custom per-world configurations.
    pub custom_worlds: BTreeMap<String, CustomWorldConfig>,
    /// World redirection map (`from_world -> to_world`).
    pub overrides: BTreeMap<String, String>,
    /// Explicit world terrain types (`world -> NORMAL | NETHER`).
    pub world_types: BTreeMap<String, RtpWorldType>,
    /// Optional permission-group overrides.
    pub permission_groups: PermissionGroupConfig,
}

impl Default for MainConfig {
    fn default() -> Self {
        Self {
            language_file: "en.yml".to_owned(),
            settings: GeneralSettings::default(),
            default_world: WorldDefaults::default(),
            blacklisted_blocks: default_blacklisted_blocks(),
            disabled_worlds: Vec::new(),
            custom_worlds: BTreeMap::new(),
            overrides: BTreeMap::new(),
            world_types: BTreeMap::new(),
            permission_groups: PermissionGroupConfig::default(),
        }
    }
}

/// Default BetterRTP blacklisted block list.
pub fn default_blacklisted_blocks() -> Vec<String> {
    [
        "stationary_water",
        "stationary_lava",
        "water",
        "flowing_water",
        "lava",
        "flowing_lava",
        "cactus",
        "leaves",
        "leaves_2",
        "air",
        "void_air",
        "bedrock",
        "oak_leaves",
        "jungle_leaves",
        "kelp",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

/// Parsed `economy.yml`.
#[derive(Clone, Debug, PartialEq)]
pub struct EconomyConfig {
    /// Global economy toggle.
    pub enabled: bool,
    /// Default RTP price.
    pub default_price: f64,
    /// Whether RTP consumes hunger.
    pub hunger_enabled: bool,
    /// Food points (honches) consumed per RTP.
    pub hunger_honches: i64,
    /// Whether per-world custom prices in `economy.yml` are active.
    pub custom_worlds_enabled: bool,
    /// Per-world prices from `economy.yml`.
    pub custom_world_prices: BTreeMap<String, f64>,
}

impl Default for EconomyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            default_price: 500.0,
            hunger_enabled: false,
            hunger_honches: 4,
            custom_worlds_enabled: true,
            custom_world_prices: BTreeMap::new(),
        }
    }
}

/// One title/subtitle preset from `effects.yml`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TitlePreset {
    /// Main title text (legacy `&` codes supported).
    pub title: String,
    /// Subtitle text (legacy `&` codes supported).
    pub subtitle: String,
    /// Whether to also send the corresponding chat message.
    pub send_message: bool,
}

/// A parsed potion effect entry from `effects.yml` (`Name:duration_ticks:amplifier`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PotionEffectEntry {
    /// Raw configured name (e.g. `Blindness`).
    pub raw_name: String,
    /// Normalized Minecraft registry key (e.g. `minecraft:blindness`).
    pub key: String,
    /// Duration in game ticks (default 60).
    pub duration_ticks: i32,
    /// Potion amplifier (0 = level I, default 1 matching BetterRTP).
    pub amplifier: i32,
}

/// Parsed `effects.yml` (ZERO ProtocolLib dependency).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffectsConfig {
    /// Whether teleport sounds are enabled.
    pub sounds_enabled: bool,
    /// Sound played when warmup delay starts.
    pub sound_delay: String,
    /// Sound played upon teleport completion.
    pub sound_success: String,
    /// Whether titles are enabled.
    pub titles_enabled: bool,
    /// Title shown when teleporting immediately with no delay.
    pub title_no_delay: TitlePreset,
    /// Title shown upon teleport completion.
    pub title_teleport: TitlePreset,
    /// Title shown during warmup delay.
    pub title_delay: TitlePreset,
    /// Title shown when RTP is cancelled (e.g. movement).
    pub title_cancelled: TitlePreset,
    /// Title shown while loading chunks.
    pub title_loading: TitlePreset,
    /// Title shown when no safe spot was found.
    pub title_failed: TitlePreset,
    /// Whether particle effects are enabled.
    pub particles_enabled: bool,
    /// Configured particle types.
    pub particle_types: Vec<String>,
    /// Particle emission pattern.
    pub particle_shape: ParticleShape,
    /// Whether temporary post-RTP invincibility is enabled.
    pub invincible_enabled: bool,
    /// Post-RTP invincibility duration in seconds.
    pub invincible_seconds: u64,
    /// Whether post-RTP potion effects are enabled.
    pub potions_enabled: bool,
    /// Post-RTP potion effects.
    pub potions: Vec<PotionEffectEntry>,
}

impl Default for EffectsConfig {
    fn default() -> Self {
        Self {
            sounds_enabled: true,
            sound_delay: "entity_tnt_primed".to_owned(),
            sound_success: "entity_generic_explode".to_owned(),
            titles_enabled: true,
            title_no_delay: TitlePreset {
                title: "&6Teleporting...".to_owned(),
                subtitle: "&8please wait".to_owned(),
                send_message: true,
            },
            title_teleport: TitlePreset {
                title: "&6Teleported!".to_owned(),
                subtitle: "&fx=%x% y=%y% z=%z%".to_owned(),
                send_message: true,
            },
            title_delay: TitlePreset {
                title: String::new(),
                subtitle: "&fTeleporting in %time% seconds...".to_owned(),
                send_message: true,
            },
            title_cancelled: TitlePreset {
                title: "&eYou moved...".to_owned(),
                subtitle: "&cRtp was cancelled!".to_owned(),
                send_message: true,
            },
            title_loading: TitlePreset {
                title: String::new(),
                subtitle: "&7loading chunks... please wait".to_owned(),
                send_message: true,
            },
            title_failed: TitlePreset {
                title: String::new(),
                subtitle: "&cFailed! No safe spots located".to_owned(),
                send_message: true,
            },
            particles_enabled: true,
            particle_types: vec!["EXPLOSION_NORMAL".to_owned(), "CRIT".to_owned()],
            particle_shape: ParticleShape::Explode,
            invincible_enabled: true,
            invincible_seconds: 5,
            potions_enabled: true,
            potions: vec![
                parse_potion_entry("Blindness:60:1"),
                parse_potion_entry("Invisibility:60:1"),
            ],
        }
    }
}

/// Named RTP location definition from `locations.yml`.
#[derive(Clone, Debug, PartialEq)]
pub struct RtpLocationConfig {
    /// Location identifier.
    pub name: String,
    /// Target world name.
    pub world: String,
    /// Center X coordinate.
    pub center_x: i32,
    /// Center Z coordinate.
    pub center_z: i32,
    /// Maximum sampling radius.
    pub max_radius: i32,
    /// Minimum sampling radius.
    pub min_radius: i32,
    /// Sampling shape.
    pub shape: RtpShape,
    /// Minimum Y bound.
    pub min_y: i32,
    /// Maximum Y bound.
    pub max_y: i32,
    /// Optional location-specific cooldown in seconds.
    pub cooldown_secs: Option<i64>,
    /// Optional biome restriction.
    pub biomes: Vec<String>,
    /// Optional price override.
    pub price: Option<f64>,
}

/// Parsed `locations.yml`.
#[derive(Clone, Debug, PartialEq)]
pub struct LocationsConfig {
    /// Whether named locations are enabled.
    pub enabled: bool,
    /// Whether `betterrtp.location.<name>` permission is required.
    pub require_permission: bool,
    /// Automatically pick a matching location on bare `/rtp` if available.
    pub use_location_if_available: bool,
    /// Restrict automatic/named locations to the player's current world unless bypassed.
    pub use_locations_in_same_world: bool,
    /// Named locations keyed by lowercase name.
    pub locations: BTreeMap<String, RtpLocationConfig>,
}

impl Default for LocationsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            require_permission: false,
            use_location_if_available: true,
            use_locations_in_same_world: true,
            locations: BTreeMap::new(),
        }
    }
}

/// Time formatting configuration from `placeholders.yml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeFormatConfig {
    /// Days template (e.g. `{0} Day(s)`).
    pub days: String,
    /// Hours template (e.g. `{0} Hour(s)`).
    pub hours: String,
    /// Minutes template (e.g. `{0} Min(s)`).
    pub minutes: String,
    /// Seconds template (e.g. `{0} Secs`).
    pub seconds: String,
    /// Output when duration is 0 (`None`).
    pub zero_all: String,
    /// Output when locked/infinite (`Inf`).
    pub infinite: String,
    /// Middle list separator (`, `).
    pub separator_middle: String,
    /// Final list separator (` and `).
    pub separator_last: String,
}

impl Default for TimeFormatConfig {
    fn default() -> Self {
        Self {
            days: "{0} Day(s)".to_owned(),
            hours: "{0} Hour(s)".to_owned(),
            minutes: "{0} Min(s)".to_owned(),
            seconds: "{0} Secs".to_owned(),
            zero_all: "None".to_owned(),
            infinite: "Inf".to_owned(),
            separator_middle: ", ".to_owned(),
            separator_last: " and ".to_owned(),
        }
    }
}

/// `CanRTP` placeholder output strings from `placeholders.yml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanRtpFormatConfig {
    /// Ready to RTP.
    pub success: String,
    /// Missing permission.
    pub no_permission: String,
    /// Active cooldown.
    pub cooldown: String,
    /// Insufficient balance.
    pub price: String,
    /// Insufficient hunger.
    pub hunger: String,
}

impl Default for CanRtpFormatConfig {
    fn default() -> Self {
        Self {
            success: "&aYes".to_owned(),
            no_permission: "&cNo Permission".to_owned(),
            cooldown: "&fCooling Down".to_owned(),
            price: "&cNo. &7Reason: &eBankrupt".to_owned(),
            hunger: "&cNo. &7Reason: &3Starvation".to_owned(),
        }
    }
}

/// Parsed `placeholders.yml`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlaceholdersConfig {
    /// Duration formatting templates.
    pub time_format: TimeFormatConfig,
    /// `%betterrtp_canrtp%` response strings.
    pub can_rtp: CanRtpFormatConfig,
}

/// Parsed `signs.yml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignsConfig {
    /// Whether RTP signs are active.
    pub enabled: bool,
    /// First-line header identifying an RTP sign (e.g. `[RTP]`).
    pub title: String,
}

impl Default for SignsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            title: "[RTP]".to_owned(),
        }
    }
}

/// Complete bundled BetterRTP configuration loaded from all YAML files.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BetterRtpBundle {
    /// `config.yml`
    pub main: MainConfig,
    /// `economy.yml`
    pub economy: EconomyConfig,
    /// `effects.yml`
    pub effects: EffectsConfig,
    /// `locations.yml`
    pub locations: LocationsConfig,
    /// `placeholders.yml`
    pub placeholders: PlaceholdersConfig,
    /// `signs.yml`
    pub signs: SignsConfig,
}

/// Fully resolved RTP parameters for a concrete target world / location / permission group.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedWorldParams {
    /// Effective target world name (after `Overrides`).
    pub world: String,
    /// World terrain scanning type.
    pub world_type: RtpWorldType,
    /// Use Minecraft world border for center/radius.
    pub use_world_border: bool,
    /// Allowed biome names (empty = all allowed).
    pub biomes: Vec<String>,
    /// Maximum sampling radius.
    pub max_radius: i32,
    /// Minimum sampling radius.
    pub min_radius: i32,
    /// Center X coordinate.
    pub center_x: i32,
    /// Center Z coordinate.
    pub center_z: i32,
    /// Sampling shape.
    pub shape: RtpShape,
    /// Highest Y to inspect.
    pub max_y: i32,
    /// Lowest Y to inspect.
    pub min_y: i32,
    /// Effective economy price (0.0 when economy disabled or free).
    pub price: f64,
    /// Effective cooldown duration in seconds.
    pub cooldown_secs: i64,
    /// Whether `RTPOnDeath` is enabled for this world.
    pub rtp_on_death: bool,
}

impl BetterRtpBundle {
    /// Loads all BetterRTP YAML files from `primary_dir`, falling back per file to `fallback_dir`.
    pub fn load_with_fallback(primary_dir: &Path, fallback_dir: &Path) -> (Self, Option<String>) {
        let mut warnings = Vec::new();
        let main = load_yaml_file(primary_dir, fallback_dir, "config.yml", parse_main_config, &mut warnings);
        let economy = load_yaml_file(primary_dir, fallback_dir, "economy.yml", parse_economy_config, &mut warnings);
        let effects = load_yaml_file(primary_dir, fallback_dir, "effects.yml", parse_effects_config, &mut warnings);
        let locations = load_yaml_file(primary_dir, fallback_dir, "locations.yml", parse_locations_config, &mut warnings);
        let placeholders = load_yaml_file(
            primary_dir,
            fallback_dir,
            "placeholders.yml",
            parse_placeholders_config,
            &mut warnings,
        );
        let signs = load_yaml_file(primary_dir, fallback_dir, "signs.yml", parse_signs_config, &mut warnings);

        let warning = (!warnings.is_empty()).then(|| warnings.join("; "));
        (
            Self {
                main,
                economy,
                effects,
                locations,
                placeholders,
                signs,
            },
            warning,
        )
    }

    /// Resolves `Overrides` starting from `source_world`, guarding against cycles.
    pub fn resolve_override_world(&self, source_world: &str) -> String {
        let mut current = source_world.to_owned();
        let mut seen = HashSet::new();
        while seen.insert(current.clone()) {
            if let Some(next) = self.main.overrides.get(&current) {
                current = next.clone();
            } else {
                break;
            }
        }
        current
    }

    /// Returns `true` if `world` is allowed for `/rtp` (not disabled, or has an override to an enabled world).
    pub fn is_world_enabled(&self, world: &str) -> bool {
        let target = self.resolve_override_world(world);
        !self
            .main
            .disabled_worlds
            .iter()
            .any(|d| d.eq_ignore_ascii_case(&target))
    }

    /// Returns `true` if `world` is explicitly listed in `DisabledWorlds` (without following overrides).
    pub fn is_world_directly_disabled(&self, world: &str) -> bool {
        self.main
            .disabled_worlds
            .iter()
            .any(|d| d.eq_ignore_ascii_case(world))
    }

    /// Determines the `RtpWorldType` for `world` (config override or name heuristic fallback).
    pub fn world_type_for(&self, world: &str) -> RtpWorldType {
        if let Some(wt) = self.main.world_types.get(world) {
            return *wt;
        }
        if let Some((_, wt)) = self
            .main
            .world_types
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(world))
        {
            return *wt;
        }
        if world.to_ascii_lowercase().contains("nether") {
            RtpWorldType::Nether
        } else {
            RtpWorldType::Normal
        }
    }

    /// Resolves effective parameters for `world`, optionally applying player permission groups and a named location.
    pub fn resolve_world_params(
        &self,
        source_world: &str,
        player_groups: &[String],
        named_location: Option<&str>,
    ) -> ResolvedWorldParams {
        if let Some(loc_name) = named_location
            && let Some(loc) = self.find_location(loc_name)
        {
            let base = self.resolve_world_params(&loc.world, player_groups, None);
            return ResolvedWorldParams {
                world: loc.world.clone(),
                world_type: self.world_type_for(&loc.world),
                use_world_border: false,
                biomes: if loc.biomes.is_empty() {
                    base.biomes
                } else {
                    loc.biomes.clone()
                },
                max_radius: loc.max_radius.max(1),
                min_radius: loc.min_radius.clamp(0, loc.max_radius.max(1) - 1),
                center_x: loc.center_x,
                center_z: loc.center_z,
                shape: loc.shape,
                max_y: loc.max_y,
                min_y: loc.min_y,
                price: loc.price.unwrap_or(base.price),
                cooldown_secs: loc.cooldown_secs.unwrap_or(base.cooldown_secs),
                rtp_on_death: base.rtp_on_death,
            };
        }

        let target = self.resolve_override_world(source_world);
        let d = &self.main.default_world;
        let mut resolved = ResolvedWorldParams {
            world: target.clone(),
            world_type: self.world_type_for(&target),
            use_world_border: d.use_world_border,
            biomes: d.biomes.clone(),
            max_radius: d.max_radius.max(1),
            min_radius: d.min_radius.max(0),
            center_x: d.center_x,
            center_z: d.center_z,
            shape: d.shape,
            max_y: d.max_y,
            min_y: d.min_y,
            price: self.resolve_price(&target, None),
            cooldown_secs: self.main.settings.cooldown.time_secs.max(0),
            rtp_on_death: d.rtp_on_death,
        };

        if let Some(custom) = self.find_custom_world(&target) {
            apply_custom_world(&mut resolved, custom, self.economy.enabled);
        }

        if self.main.permission_groups.enabled && !player_groups.is_empty() {
            let mut best: Option<&CustomWorldConfig> = None;
            for group_name in player_groups {
                if let Some(worlds) = self
                    .main
                    .permission_groups
                    .groups
                    .iter()
                    .find(|(g, _)| g.eq_ignore_ascii_case(group_name))
                    .map(|(_, w)| w)
                    && let Some(cfg) = worlds
                        .iter()
                        .find(|(w, _)| w.eq_ignore_ascii_case(&target))
                        .map(|(_, c)| c)
                    && best.is_none_or(|prev| cfg.priority > prev.priority)
                {
                    best = Some(cfg);
                }
            }
            if let Some(group_cfg) = best {
                apply_custom_world(&mut resolved, group_cfg, self.economy.enabled);
            }
        }

        if resolved.min_radius >= resolved.max_radius {
            resolved.min_radius = (resolved.max_radius - 1).max(0);
        }
        resolved
    }

    /// Finds a `CustomWorldConfig` matching `world` (case-insensitive).
    pub fn find_custom_world(&self, world: &str) -> Option<&CustomWorldConfig> {
        self.main.custom_worlds.get(world).or_else(|| {
            self.main
                .custom_worlds
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(world))
                .map(|(_, v)| v)
        })
    }

    /// Finds a named location from `locations.yml` (case-insensitive).
    pub fn find_location(&self, name: &str) -> Option<&RtpLocationConfig> {
        let lower = name.to_ascii_lowercase();
        self.locations.locations.get(&lower).or_else(|| {
            self.locations
                .locations
                .values()
                .find(|l| l.name.eq_ignore_ascii_case(name))
        })
    }

    /// Resolves economy price for a world from `economy.yml` and optional `CustomWorlds.Price`.
    pub fn resolve_price(&self, world: &str, custom_override: Option<f64>) -> f64 {
        if !self.economy.enabled {
            return 0.0;
        }
        if let Some(price) = custom_override {
            return price.max(0.0);
        }
        if self.economy.custom_worlds_enabled
            && let Some((_, price)) = self
                .economy
                .custom_world_prices
                .iter()
                .find(|(w, _)| w.eq_ignore_ascii_case(world))
        {
            return price.max(0.0);
        }
        self.economy.default_price.max(0.0)
    }

    /// Persists edited `config.yml` fields cleanly back to disk.
    pub fn save_main_config(&self, dir: &Path) -> std::result::Result<(), WildRtpError> {
        let path = dir.join("config.yml");
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut doc = if path.is_file() {
            let text = fs::read_to_string(&path)?;
            serde_yaml::from_str::<Value>(&text).unwrap_or(Value::Mapping(Default::default()))
        } else {
            Value::Mapping(Default::default())
        };

        let root = ensure_mapping(&mut doc);
        let def = ensure_child_mapping(root, "Default");
        def.insert(
            Value::String("UseWorldBorder".to_owned()),
            Value::Bool(self.main.default_world.use_world_border),
        );
        def.insert(
            Value::String("MaxRadius".to_owned()),
            Value::Number(self.main.default_world.max_radius.into()),
        );
        def.insert(
            Value::String("MinRadius".to_owned()),
            Value::Number(self.main.default_world.min_radius.into()),
        );
        def.insert(
            Value::String("CenterX".to_owned()),
            Value::Number(self.main.default_world.center_x.into()),
        );
        def.insert(
            Value::String("CenterZ".to_owned()),
            Value::Number(self.main.default_world.center_z.into()),
        );
        def.insert(
            Value::String("Shape".to_owned()),
            Value::String(self.main.default_world.shape.as_str().to_owned()),
        );
        def.insert(
            Value::String("MaxY".to_owned()),
            Value::Number(self.main.default_world.max_y.into()),
        );
        def.insert(
            Value::String("MinY".to_owned()),
            Value::Number(self.main.default_world.min_y.into()),
        );

        let bl: Vec<Value> = self
            .main
            .blacklisted_blocks
            .iter()
            .map(|b| Value::String(b.clone()))
            .collect();
        root.insert(
            Value::String("BlacklistedBlocks".to_owned()),
            Value::Sequence(bl),
        );

        let overrides: Vec<Value> = self
            .main
            .overrides
            .iter()
            .map(|(from, to)| {
                let mut m = serde_yaml::Mapping::new();
                m.insert(Value::String(from.clone()), Value::String(to.clone()));
                Value::Mapping(m)
            })
            .collect();
        root.insert(
            Value::String("Overrides".to_owned()),
            Value::Sequence(overrides),
        );

        let world_types: Vec<Value> = self
            .main
            .world_types
            .iter()
            .map(|(w, wt)| {
                let mut m = serde_yaml::Mapping::new();
                m.insert(
                    Value::String(w.clone()),
                    Value::String(wt.as_str().to_owned()),
                );
                Value::Mapping(m)
            })
            .collect();
        root.insert(
            Value::String("WorldType".to_owned()),
            Value::Sequence(world_types),
        );

        let custom_worlds: Vec<Value> = self
            .main
            .custom_worlds
            .iter()
            .map(|(w, cw)| {
                let mut inner = serde_yaml::Mapping::new();
                if let Some(v) = cw.use_world_border {
                    inner.insert(Value::String("UseWorldBorder".to_owned()), Value::Bool(v));
                }
                if let Some(v) = cw.max_radius {
                    inner.insert(Value::String("MaxRadius".to_owned()), Value::Number(v.into()));
                }
                if let Some(v) = cw.min_radius {
                    inner.insert(Value::String("MinRadius".to_owned()), Value::Number(v.into()));
                }
                if let Some(v) = cw.center_x {
                    inner.insert(Value::String("CenterX".to_owned()), Value::Number(v.into()));
                }
                if let Some(v) = cw.center_z {
                    inner.insert(Value::String("CenterZ".to_owned()), Value::Number(v.into()));
                }
                if let Some(v) = cw.price {
                    inner.insert(Value::String("Price".to_owned()), Value::Number(serde_yaml::Number::from(v)));
                }
                if let Some(v) = cw.shape {
                    inner.insert(Value::String("Shape".to_owned()), Value::String(v.as_str().to_owned()));
                }
                if let Some(v) = cw.max_y {
                    inner.insert(Value::String("MaxY".to_owned()), Value::Number(v.into()));
                }
                if let Some(v) = cw.min_y {
                    inner.insert(Value::String("MinY".to_owned()), Value::Number(v.into()));
                }
                if let Some(v) = cw.cooldown_secs {
                    inner.insert(Value::String("Cooldown".to_owned()), Value::Number(v.into()));
                }
                if let Some(v) = cw.rtp_on_death {
                    inner.insert(Value::String("RTPOnDeath".to_owned()), Value::Bool(v));
                }
                if let Some(ref biomes) = cw.biomes {
                    inner.insert(
                        Value::String("Biomes".to_owned()),
                        Value::Sequence(biomes.iter().map(|b| Value::String(b.clone())).collect()),
                    );
                }
                let mut outer = serde_yaml::Mapping::new();
                outer.insert(Value::String(w.clone()), Value::Mapping(inner));
                Value::Mapping(outer)
            })
            .collect();
        root.insert(
            Value::String("CustomWorlds".to_owned()),
            Value::Sequence(custom_worlds),
        );

        let serialized = serde_yaml::to_string(&doc)?;
        fs::write(&path, serialized)?;
        Ok(())
    }
}

fn apply_custom_world(
    target: &mut ResolvedWorldParams,
    custom: &CustomWorldConfig,
    economy_enabled: bool,
) {
    if let Some(v) = custom.use_world_border {
        target.use_world_border = v;
    }
    if let Some(ref b) = custom.biomes {
        target.biomes = b.clone();
    }
    if let Some(v) = custom.max_radius {
        target.max_radius = v.max(1);
    }
    if let Some(v) = custom.min_radius {
        target.min_radius = v.max(0);
    }
    if let Some(v) = custom.center_x {
        target.center_x = v;
    }
    if let Some(v) = custom.center_z {
        target.center_z = v;
    }
    if let Some(v) = custom.shape {
        target.shape = v;
    }
    if let Some(v) = custom.max_y {
        target.max_y = v;
    }
    if let Some(v) = custom.min_y {
        target.min_y = v;
    }
    if let Some(v) = custom.cooldown_secs {
        target.cooldown_secs = v.max(0);
    }
    if let Some(v) = custom.rtp_on_death {
        target.rtp_on_death = v;
    }
    if economy_enabled && let Some(v) = custom.price {
        target.price = v.max(0.0);
    }
}

fn ensure_mapping(val: &mut Value) -> &mut serde_yaml::Mapping {
    if let Value::Mapping(m) = val {
        return m;
    }
    *val = Value::Mapping(serde_yaml::Mapping::new());
    if let Value::Mapping(m) = val {
        return m;
    }
    // Just assigned `Value::Mapping` above; cannot fail without panicking.
    std::process::abort()
}

fn ensure_child_mapping<'a>(
    parent: &'a mut serde_yaml::Mapping,
    key: &str,
) -> &'a mut serde_yaml::Mapping {
    let k = Value::String(key.to_owned());
    let entry = parent
        .entry(k)
        .or_insert_with(|| Value::Mapping(serde_yaml::Mapping::new()));
    ensure_mapping(entry)
}

fn load_yaml_file<T: Default>(
    primary_dir: &Path,
    fallback_dir: &Path,
    filename: &str,
    parser: fn(&Value) -> T,
    warnings: &mut Vec<String>,
) -> T {
    let primary = primary_dir.join(filename);
    let path = if primary.is_file() {
        primary
    } else {
        let fb = fallback_dir.join(filename);
        if fb.is_file() {
            fb
        } else {
            return T::default();
        }
    };
    match fs::read_to_string(&path) {
        Ok(text) => match serde_yaml::from_str::<Value>(&text) {
            Ok(val) => parser(&val),
            Err(e) => {
                warnings.push(format!("failed to parse {}: {e}", path.display()));
                T::default()
            }
        },
        Err(e) => {
            warnings.push(format!("failed to read {}: {e}", path.display()));
            T::default()
        }
    }
}

/// Parses a BetterRTP `config.yml` YAML tree.
pub fn parse_main_config(root: &Value) -> MainConfig {
    let mut cfg = MainConfig::default();

    if let Some(lang) = get_str(root, &["Language-File"]) {
        cfg.language_file = lang.to_owned();
    }

    if let Some(settings) = get_val(root, &["Settings"]) {
        if let Some(r) = get_val(settings, &["Respect"]) {
            cfg.settings.respect = RespectSettings {
                mine_plots: get_bool(r, &["MinePlots"]).unwrap_or(false),
                world_guard: get_bool(r, &["WorldGuard"]).unwrap_or(false),
                grief_prevention: get_bool(r, &["GriefPrevention"]).unwrap_or(false),
                towny: get_bool(r, &["Towny"]).unwrap_or(false),
                red_protect: get_bool(r, &["RedProtect"]).unwrap_or(false),
                factions_uuid: get_bool(r, &["FactionsUUID"]).unwrap_or(false),
                lands: get_bool(r, &["Lands"]).unwrap_or(false),
                residence: get_bool(r, &["Residence"]).unwrap_or(false),
                kingdoms_x: get_bool(r, &["KingdomsX"]).unwrap_or(false),
                h_claims: get_bool(r, &["hClaims"]).unwrap_or(false),
                grief_defender: get_bool(r, &["GriefDefender"]).unwrap_or(false),
                ultimate_claims: get_bool(r, &["UltimateClaims"]).unwrap_or(false),
                pueblos: get_bool(r, &["Pueblos"]).unwrap_or(false),
                saber_factions: get_bool(r, &["SaberFactions"]).unwrap_or(false),
                husk_towns: get_bool(r, &["HuskTowns"]).unwrap_or(false),
                factions_bridge: get_bool(r, &["FactionsBridge"]).unwrap_or(false),
                crash_claim: get_bool(r, &["CrashClaim"]).unwrap_or(false),
            };
        }
        if let Some(v) = get_bool(settings, &["Debugger"]) {
            cfg.settings.debugger = v;
        }
        if let Some(v) = get_i64(settings, &["PreloadRadius"]) {
            cfg.settings.preload_radius = v.clamp(0, 16) as i32;
        }
        if let Some(v) = get_i64(settings, &["MaxAttempts"]) {
            cfg.settings.max_attempts = v.clamp(1, 512) as u32;
        }
        if let Some(fj) = get_val(settings, &["RtpOnFirstJoin"]) {
            if let Some(v) = get_bool(fj, &["Enabled"]) {
                cfg.settings.rtp_on_first_join.enabled = v;
            }
            if let Some(v) = get_str(fj, &["World"]) {
                cfg.settings.rtp_on_first_join.world = v.to_owned();
            }
            if let Some(v) = get_bool(fj, &["SetAsRespawn"]) {
                cfg.settings.rtp_on_first_join.set_as_respawn = v;
            }
        }
        if let Some(cd) = get_val(settings, &["Cooldown"]) {
            if let Some(v) = get_bool(cd, &["Enabled"]) {
                cfg.settings.cooldown.enabled = v;
            }
            if let Some(v) = get_i64(cd, &["LockAfter"]) {
                cfg.settings.cooldown.lock_after = v.max(0);
            }
            if let Some(v) = get_i64(cd, &["Time"]) {
                cfg.settings.cooldown.time_secs = v.max(0);
            }
            if let Some(v) = get_bool(cd, &["PerWorld"]) {
                cfg.settings.cooldown.per_world = v;
            }
        }
        if let Some(dl) = get_val(settings, &["Delay"]) {
            if let Some(v) = get_bool(dl, &["Enabled"]) {
                cfg.settings.delay.enabled = v;
            }
            if let Some(v) = get_i64(dl, &["Time"]) {
                cfg.settings.delay.time_secs = v.max(0) as u64;
            }
            if let Some(v) = get_bool(dl, &["CancelOnMove"]) {
                cfg.settings.delay.cancel_on_move = v;
            }
        }
        if let Some(v) = get_bool(settings, &["Queue", "Enabled"]) {
            cfg.settings.queue_enabled = v;
        }
        if let Some(v) = get_bool(settings, &["DisableUpdater"]) {
            cfg.settings.disable_updater = v;
        }
        if let Some(lg) = get_val(settings, &["Logger"]) {
            if let Some(v) = get_bool(lg, &["Enabled"]) {
                cfg.settings.logger.enabled = v;
            }
            if let Some(v) = get_bool(lg, &["LogToConsole"]) {
                cfg.settings.logger.log_to_console = v;
            }
            if let Some(v) = get_str(lg, &["Format"]) {
                cfg.settings.logger.format = v.to_owned();
            }
        }
    }

    if let Some(def) = get_val(root, &["Default"]) {
        if let Some(v) = get_bool(def, &["UseWorldBorder"]) {
            cfg.default_world.use_world_border = v;
        }
        if let Some(v) = get_str_list(def, &["Biomes"]) {
            cfg.default_world.biomes = v;
        }
        if let Some(v) = get_i64(def, &["MaxRadius"]) {
            cfg.default_world.max_radius = v.max(1) as i32;
        }
        if let Some(v) = get_i64(def, &["MinRadius"]) {
            cfg.default_world.min_radius = v.max(0) as i32;
        }
        if let Some(v) = get_i64(def, &["CenterX"]) {
            cfg.default_world.center_x = v as i32;
        }
        if let Some(v) = get_i64(def, &["CenterZ"]) {
            cfg.default_world.center_z = v as i32;
        }
        if let Some(v) = get_str(def, &["Shape"]).and_then(RtpShape::parse) {
            cfg.default_world.shape = v;
        }
        if let Some(v) = get_i64(def, &["MaxY"]) {
            cfg.default_world.max_y = v as i32;
        }
        if let Some(v) = get_i64(def, &["MinY"]) {
            cfg.default_world.min_y = v as i32;
        }
        if let Some(v) = get_bool(def, &["RTPOnDeath"]) {
            cfg.default_world.rtp_on_death = v;
        }
    }

    if let Some(blocks) = get_str_list(root, &["BlacklistedBlocks"]) {
        cfg.blacklisted_blocks = blocks
            .into_iter()
            .map(|b| b.trim().to_ascii_lowercase())
            .filter(|b| !b.is_empty())
            .collect();
    }

    if let Some(disabled) = get_str_list(root, &["DisabledWorlds"]) {
        cfg.disabled_worlds = disabled;
    }

    if let Some(cw_val) = get_val(root, &["CustomWorlds"]) {
        for (world_name, entry_val) in iter_named_entries(cw_val) {
            cfg.custom_worlds
                .insert(world_name, parse_custom_world(entry_val));
        }
    }

    if let Some(ov_val) = get_val(root, &["Overrides"]) {
        for (from_world, to_val) in iter_named_entries(ov_val) {
            if let Some(to_world) = to_val.as_str() {
                cfg.overrides.insert(from_world, to_world.to_owned());
            }
        }
    }

    if let Some(wt_val) = get_val(root, &["WorldType"]) {
        for (world, ty_val) in iter_named_entries(wt_val) {
            if let Some(wt) = ty_val.as_str().and_then(RtpWorldType::parse) {
                cfg.world_types.insert(world, wt);
            }
        }
    }

    if let Some(pg) = get_val(root, &["PermissionGroup"]) {
        cfg.permission_groups.enabled = get_bool(pg, &["Enabled"]).unwrap_or(false);
        if let Some(groups_val) = get_val(pg, &["Groups"]) {
            for (group_name, group_worlds_val) in iter_named_entries(groups_val) {
                let mut world_map = BTreeMap::new();
                for (world_name, w_cfg_val) in iter_named_entries(group_worlds_val) {
                    world_map.insert(world_name, parse_custom_world(w_cfg_val));
                }
                cfg.permission_groups.groups.insert(group_name, world_map);
            }
        }
    }

    cfg
}

fn parse_custom_world(val: &Value) -> CustomWorldConfig {
    CustomWorldConfig {
        use_world_border: get_bool(val, &["UseWorldBorder"]),
        biomes: get_str_list(val, &["Biomes"]),
        max_radius: get_i64(val, &["MaxRadius"]).map(|v| v as i32),
        min_radius: get_i64(val, &["MinRadius"]).map(|v| v as i32),
        center_x: get_i64(val, &["CenterX"]).map(|v| v as i32),
        center_z: get_i64(val, &["CenterZ"]).map(|v| v as i32),
        price: get_f64(val, &["Price"]),
        shape: get_str(val, &["Shape"]).and_then(RtpShape::parse),
        max_y: get_i64(val, &["MaxY"]).map(|v| v as i32),
        min_y: get_i64(val, &["MinY"]).map(|v| v as i32),
        cooldown_secs: get_i64(val, &["Cooldown"]),
        rtp_on_death: get_bool(val, &["RTPOnDeath"]),
        priority: get_i64(val, &["Priority"]).unwrap_or(0) as i32,
    }
}

/// Parses a BetterRTP `economy.yml` YAML tree.
pub fn parse_economy_config(root: &Value) -> EconomyConfig {
    let mut cfg = EconomyConfig::default();
    if let Some(v) = get_bool(root, &["Economy", "Enabled"]) {
        cfg.enabled = v;
    }
    if let Some(v) = get_f64(root, &["Economy", "Price"]) {
        cfg.default_price = v.max(0.0);
    }
    if let Some(v) = get_bool(root, &["Hunger", "Enabled"]) {
        cfg.hunger_enabled = v;
    }
    if let Some(v) = get_i64(root, &["Hunger", "Honches"]) {
        cfg.hunger_honches = v.clamp(0, 20);
    }
    if let Some(v) = get_bool(root, &["CustomWorlds", "Enabled"]) {
        cfg.custom_worlds_enabled = v;
    }
    if let Some(prices_val) = get_val(root, &["CustomWorlds", "Prices"]) {
        for (world, price_val) in iter_named_entries(prices_val) {
            if let Some(price) = value_as_f64(price_val) {
                cfg.custom_world_prices.insert(world, price.max(0.0));
            }
        }
    }
    cfg
}

/// Parses a BetterRTP `effects.yml` YAML tree.
pub fn parse_effects_config(root: &Value) -> EffectsConfig {
    let mut cfg = EffectsConfig::default();
    if let Some(s) = get_val(root, &["Sounds"]) {
        if let Some(v) = get_bool(s, &["Enabled"]) {
            cfg.sounds_enabled = v;
        }
        if let Some(v) = get_str(s, &["Delay"]) {
            cfg.sound_delay = v.to_owned();
        }
        if let Some(v) = get_str(s, &["Success"]) {
            cfg.sound_success = v.to_owned();
        }
    }
    if let Some(t) = get_val(root, &["Titles"]) {
        if let Some(v) = get_bool(t, &["Enabled"]) {
            cfg.titles_enabled = v;
        }
        if let Some(sub) = get_val(t, &["NoDelay"]) {
            cfg.title_no_delay = parse_title_preset(sub, &cfg.title_no_delay);
        }
        if let Some(sub) = get_val(t, &["Teleport"]) {
            cfg.title_teleport = parse_title_preset(sub, &cfg.title_teleport);
        }
        if let Some(sub) = get_val(t, &["Delay"]) {
            cfg.title_delay = parse_title_preset(sub, &cfg.title_delay);
        }
        if let Some(sub) = get_val(t, &["Cancelled"]) {
            cfg.title_cancelled = parse_title_preset(sub, &cfg.title_cancelled);
        }
        if let Some(sub) = get_val(t, &["Loading"]) {
            cfg.title_loading = parse_title_preset(sub, &cfg.title_loading);
        }
        if let Some(sub) = get_val(t, &["Failed"]) {
            cfg.title_failed = parse_title_preset(sub, &cfg.title_failed);
        }
    }
    if let Some(p) = get_val(root, &["Particles"]) {
        if let Some(v) = get_bool(p, &["Enabled"]) {
            cfg.particles_enabled = v;
        }
        if let Some(v) = get_str_list(p, &["Type"]) {
            cfg.particle_types = v;
        }
        if let Some(v) = get_str(p, &["Shape"]) {
            cfg.particle_shape = ParticleShape::parse(v);
        }
    }
    if let Some(inv) = get_val(root, &["Invincible"]) {
        if let Some(v) = get_bool(inv, &["Enabled"]) {
            cfg.invincible_enabled = v;
        }
        if let Some(v) = get_i64(inv, &["Seconds"]) {
            cfg.invincible_seconds = v.max(0) as u64;
        }
    }
    if let Some(pot) = get_val(root, &["Potions"]) {
        if let Some(v) = get_bool(pot, &["Enabled"]) {
            cfg.potions_enabled = v;
        }
        if let Some(types) = get_str_list(pot, &["Types"]) {
            cfg.potions = types.iter().map(|s| parse_potion_entry(s)).collect();
        }
    }
    cfg
}

fn parse_title_preset(val: &Value, fallback: &TitlePreset) -> TitlePreset {
    TitlePreset {
        title: get_str(val, &["Title"])
            .map(str::to_owned)
            .unwrap_or_else(|| fallback.title.clone()),
        subtitle: get_str(val, &["Subtitle"])
            .map(str::to_owned)
            .unwrap_or_else(|| fallback.subtitle.clone()),
        send_message: get_bool(val, &["SendMessage"]).unwrap_or(fallback.send_message),
    }
}

/// Parses `<potion_name>[:duration_ticks[:amplifier]]` into a normalized [`PotionEffectEntry`].
pub fn parse_potion_entry(spec: &str) -> PotionEffectEntry {
    let mut parts = spec.split(':');
    let raw_name = parts.next().unwrap_or("blindness").trim().to_owned();
    let duration_ticks = parts
        .next()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .unwrap_or(60)
        .max(1);
    let amplifier = parts
        .next()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .unwrap_or(1)
        .max(0);
    let key = normalize_potion_key(&raw_name);
    PotionEffectEntry {
        raw_name,
        key,
        duration_ticks,
        amplifier,
    }
}

/// Normalizes a Bukkit/BetterRTP potion effect name to a Minecraft 1.21 registry key.
pub fn normalize_potion_key(name: &str) -> String {
    let clean = name
        .trim()
        .strip_prefix("minecraft:")
        .unwrap_or(name.trim())
        .to_ascii_lowercase()
        .replace([' ', '-'], "_");
    let mapped = match clean.as_str() {
        "slow" => "slowness",
        "fast_digging" => "haste",
        "slow_digging" => "mining_fatigue",
        "increase_damage" => "strength",
        "heal" => "instant_health",
        "harm" => "instant_damage",
        "jump" => "jump_boost",
        "confusion" => "nausea",
        "damage_resistance" => "resistance",
        other => other,
    };
    format!("minecraft:{mapped}")
}

/// Parses a BetterRTP `locations.yml` YAML tree.
pub fn parse_locations_config(root: &Value) -> LocationsConfig {
    let mut cfg = LocationsConfig::default();
    if let Some(v) = get_bool(root, &["Enabled"]) {
        cfg.enabled = v;
    }
    if let Some(v) = get_bool(root, &["RequirePermission"]) {
        cfg.require_permission = v;
    }
    if let Some(v) = get_bool(root, &["UseLocationIfAvailable"]) {
        cfg.use_location_if_available = v;
    }
    if let Some(v) = get_bool(root, &["UseLocationsInSameWorld"]) {
        cfg.use_locations_in_same_world = v;
    }
    if let Some(locs_val) = get_val(root, &["Locations"]) {
        for (name, val) in iter_named_entries(locs_val) {
            let world = get_str(val, &["World"]).unwrap_or("world").to_owned();
            let loc = RtpLocationConfig {
                name: name.clone(),
                world,
                center_x: get_i64(val, &["CenterX"]).unwrap_or(0) as i32,
                center_z: get_i64(val, &["CenterZ"])
                    .or_else(|| get_i64(val, &["CenterY"]))
                    .unwrap_or(0) as i32,
                max_radius: get_i64(val, &["MaxRadius"]).unwrap_or(1000).max(1) as i32,
                min_radius: get_i64(val, &["MinRadius"]).unwrap_or(10).max(0) as i32,
                shape: get_str(val, &["Shape"])
                    .and_then(RtpShape::parse)
                    .unwrap_or(RtpShape::Square),
                min_y: get_i64(val, &["MinY"]).unwrap_or(0) as i32,
                max_y: get_i64(val, &["MaxY"]).unwrap_or(320) as i32,
                cooldown_secs: get_i64(val, &["Cooldown"]),
                biomes: get_str_list(val, &["Biomes"]).unwrap_or_default(),
                price: get_f64(val, &["Price"]),
            };
            cfg.locations.insert(name.to_ascii_lowercase(), loc);
        }
    }
    cfg
}

/// Parses a BetterRTP `placeholders.yml` YAML tree.
pub fn parse_placeholders_config(root: &Value) -> PlaceholdersConfig {
    let mut cfg = PlaceholdersConfig::default();
    if let Some(tf) = get_val(root, &["Config", "TimeFormat"]) {
        if let Some(v) = get_str(tf, &["Days"]) {
            cfg.time_format.days = v.to_owned();
        }
        if let Some(v) = get_str(tf, &["Hours"]) {
            cfg.time_format.hours = v.to_owned();
        }
        if let Some(v) = get_str(tf, &["Minutes"]) {
            cfg.time_format.minutes = v.to_owned();
        }
        if let Some(v) = get_str(tf, &["Seconds"]) {
            cfg.time_format.seconds = v.to_owned();
        }
        if let Some(v) = get_str(tf, &["ZeroAll"]) {
            cfg.time_format.zero_all = v.to_owned();
        }
        if let Some(v) = get_str(tf, &["Infinite"]) {
            cfg.time_format.infinite = v.to_owned();
        }
        if let Some(v) = get_str(tf, &["Separator", "Middle"]) {
            cfg.time_format.separator_middle = v.to_owned();
        }
        if let Some(v) = get_str(tf, &["Separator", "Last"]) {
            cfg.time_format.separator_last = v.to_owned();
        }
    }
    if let Some(can) = get_val(root, &["Config", "CanRTP"]) {
        if let Some(v) = get_str(can, &["Success"]) {
            cfg.can_rtp.success = v.to_owned();
        }
        if let Some(v) = get_str(can, &["NoPermission"]) {
            cfg.can_rtp.no_permission = v.to_owned();
        }
        if let Some(v) = get_str(can, &["Cooldown"]) {
            cfg.can_rtp.cooldown = v.to_owned();
        }
        if let Some(v) = get_str(can, &["Price"]) {
            cfg.can_rtp.price = v.to_owned();
        }
        if let Some(v) = get_str(can, &["Hunger"]) {
            cfg.can_rtp.hunger = v.to_owned();
        }
    }
    cfg
}

/// Parses a BetterRTP `signs.yml` YAML tree.
pub fn parse_signs_config(root: &Value) -> SignsConfig {
    let mut cfg = SignsConfig::default();
    if let Some(v) = get_bool(root, &["Settings", "Enabled"]) {
        cfg.enabled = v;
    }
    if let Some(v) = get_str(root, &["Settings", "Title"]) {
        cfg.title = v.to_owned();
    }
    cfg
}

/// Extracts `(key, value)` entries from either a YAML sequence of single-entry maps
/// (`- name: value`) or a plain YAML mapping (`name: value`).
fn iter_named_entries(val: &Value) -> Vec<(String, &Value)> {
    let mut out = Vec::new();
    match val {
        Value::Sequence(seq) => {
            for item in seq {
                if let Value::Mapping(map) = item {
                    for (k, v) in map {
                        if let Some(key) = k.as_str() {
                            out.push((key.to_owned(), v));
                        }
                    }
                }
            }
        }
        Value::Mapping(map) => {
            for (k, v) in map {
                if let Some(key) = k.as_str() {
                    out.push((key.to_owned(), v));
                }
            }
        }
        _ => {}
    }
    out
}

fn get_val<'a>(mut cur: &'a Value, path: &[&str]) -> Option<&'a Value> {
    for seg in path {
        cur = match cur {
            Value::Mapping(m) => m
                .get(Value::String((*seg).to_owned()))
                .or_else(|| {
                    m.iter()
                        .find(|(k, _)| k.as_str().is_some_and(|s| s.eq_ignore_ascii_case(seg)))
                        .map(|(_, v)| v)
                })?,
            _ => return None,
        };
    }
    Some(cur)
}

fn get_str<'a>(val: &'a Value, path: &[&str]) -> Option<&'a str> {
    get_val(val, path)?.as_str()
}

fn get_bool(val: &Value, path: &[&str]) -> Option<bool> {
    get_val(val, path)?.as_bool()
}

fn get_i64(val: &Value, path: &[&str]) -> Option<i64> {
    let v = get_val(val, path)?;
    v.as_i64()
        .or_else(|| v.as_u64().and_then(|u| i64::try_from(u).ok()))
        .or_else(|| v.as_f64().map(|f| f as i64))
}

fn value_as_f64(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_i64().map(|n| n as f64))
        .or_else(|| v.as_u64().map(|n| n as f64))
}

fn get_f64(val: &Value, path: &[&str]) -> Option<f64> {
    value_as_f64(get_val(val, path)?)
}

fn get_str_list(val: &Value, path: &[&str]) -> Option<Vec<String>> {
    let seq = get_val(val, path)?.as_sequence()?;
    Some(
        seq.iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect(),
    )
}
