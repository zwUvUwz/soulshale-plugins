//! Direct YAML configuration compatibility with sibling `../AxInventoryRestore/`.
//!
//! Reads `config.yml`, `messages.yml`, and `discord.yml` with forgiving defaults so the lab
//! files load cleanly without modification.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize};

/// Deserializes a YAML schema version that may be written as an integer (`9`) or string (`"9"`).
fn de_version_u32<'de, D>(deserializer: D) -> std::result::Result<u32, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum VersionVal {
        Int(u32),
        Str(String),
    }
    match VersionVal::deserialize(deserializer)? {
        VersionVal::Int(v) => Ok(v),
        VersionVal::Str(s) => s.trim().parse::<u32>().map_err(serde::de::Error::custom),
    }
}

/// Canonical backup reason / category identifiers matching AxInventoryRestore.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BackupReason {
    /// All categories (filter sentinel for GUIs/queries).
    All,
    /// Player died.
    Death,
    /// Player joined the server.
    Join,
    /// Player left the server.
    Quit,
    /// Player changed worlds.
    WorldChange,
    /// Player changed game mode.
    GamemodeChange,
    /// Player closed a container.
    ContainerClose,
    /// Ender chest snapshot.
    EnderChest,
    /// Manual admin/command snapshot.
    Manual,
    /// Periodic automatic snapshot.
    Automatic,
    /// Custom API/service reason.
    Custom(String),
}

impl BackupReason {
    /// Canonical uppercase string stored in SQLite (`ir_backups.reason`).
    pub fn as_str(&self) -> &str {
        match self {
            Self::All => "ALL",
            Self::Death => "DEATH",
            Self::Join => "JOIN",
            Self::Quit => "QUIT",
            Self::WorldChange => "WORLD_CHANGE",
            Self::GamemodeChange => "GAMEMODE_CHANGE",
            Self::ContainerClose => "CONTAINER_CLOSE",
            Self::EnderChest => "ENDER_CHEST",
            Self::Manual => "MANUAL",
            Self::Automatic => "AUTOMATIC",
            Self::Custom(s) => s.as_str(),
        }
    }

    /// Parses a user/command/config reason string (case-insensitive).
    pub fn parse(raw: &str) -> Self {
        let norm = raw.trim().to_ascii_uppercase().replace(['-', ' '], "_");
        match norm.as_str() {
            "ALL" => Self::All,
            "DEATH" | "DEATHS" => Self::Death,
            "JOIN" | "JOINS" => Self::Join,
            "QUIT" | "QUITS" | "LEAVE" => Self::Quit,
            "WORLD_CHANGE" | "WORLD" => Self::WorldChange,
            "GAMEMODE_CHANGE" | "GAMEMODE" => Self::GamemodeChange,
            "CONTAINER_CLOSE" | "CONTAINER" => Self::ContainerClose,
            "ENDER_CHEST" | "ENDER" | "ECHEST" => Self::EnderChest,
            "MANUAL" | "ADMIN" | "COMMAND" => Self::Manual,
            "AUTOMATIC" | "AUTO" => Self::Automatic,
            "" => Self::Manual,
            other => Self::Custom(other.to_owned()),
        }
    }

    /// Returns the `config.yml` lowercase kebab key for enabled/limit lookups.
    pub fn config_key(&self) -> String {
        self.as_str().to_ascii_lowercase().replace('_', "-")
    }

    /// Default categories shown in the main Categories GUI.
    pub fn gui_categories(include_all: bool) -> Vec<Self> {
        let mut out = Vec::new();
        if include_all {
            out.push(Self::All);
        }
        out.extend([
            Self::Death,
            Self::Join,
            Self::Quit,
            Self::WorldChange,
            Self::Manual,
        ]);
        out
    }

    /// Returns the default material for this category button.
    pub fn default_material(&self) -> &'static str {
        match self {
            Self::All => "minecraft:nether_star",
            Self::Death => "minecraft:totem_of_undying",
            Self::Join => "minecraft:lime_wool",
            Self::Quit => "minecraft:red_wool",
            Self::WorldChange => "minecraft:end_portal_frame",
            Self::GamemodeChange => "minecraft:golden_apple",
            Self::ContainerClose => "minecraft:chest",
            Self::EnderChest => "minecraft:ender_chest",
            Self::Manual => "minecraft:lever",
            Self::Automatic => "minecraft:clock",
            Self::Custom(_) => "minecraft:barrel",
        }
    }
}

/// Top-level `config.yml` schema matching AxInventoryRestore v9.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AxConfig {
    /// Chat prefix (MiniMessage/legacy formatting).
    pub prefix: String,
    /// Database section (migrated to SQLite WAL locally).
    pub database: DatabaseConfig,
    /// Days to retain backups during cleanup.
    #[serde(rename = "cleanup-after-days")]
    pub cleanup_after_days: i64,
    /// Display date format (Java SimpleDateFormat style mapped to chrono).
    #[serde(rename = "date-format")]
    pub date_format: String,
    /// Whether the ALL category appears in the main GUI.
    #[serde(rename = "enable-all-category")]
    pub enable_all_category: bool,
    /// Periodic automatic backup settings.
    #[serde(rename = "automatic-backup")]
    pub automatic_backup: AutomaticBackupConfig,
    /// GUI row counts.
    #[serde(rename = "menu-rows")]
    pub menu_rows: MenuRowsConfig,
    /// Whether to run SQLite VACUUM on cleanup/compact.
    #[serde(rename = "compact-database")]
    pub compact_database: bool,
    /// Enabled backup triggers.
    #[serde(rename = "enabled-backups")]
    pub enabled_backups: EnabledBackupsConfig,
    /// Per-category max saves per player (`-1` = unlimited).
    #[serde(rename = "save-limits")]
    pub save_limits: BTreeMap<String, i64>,
    /// Discord addon toggle.
    #[serde(rename = "enable-discord-addon")]
    pub enable_discord_addon: bool,
    /// Search limits.
    pub search: SearchConfig,
    /// Debug logging toggle.
    pub debug: bool,
    /// Config schema version.
    #[serde(deserialize_with = "de_version_u32")]
    pub version: u32,
}

impl Default for AxConfig {
    fn default() -> Self {
        let mut save_limits = BTreeMap::new();
        for key in [
            "ender-chest",
            "death",
            "join",
            "quit",
            "world-change",
            "gamemode-change",
            "container-close",
            "manual",
            "automatic",
            "total",
        ] {
            save_limits.insert(key.to_owned(), -1);
        }
        Self {
            prefix: "<gradient:#00AAFF:#00CCFF><b>AxInventoryRestore</b></gradient> &7» ".to_owned(),
            database: DatabaseConfig::default(),
            cleanup_after_days: 14,
            date_format: "yyyy/MM/dd HH:mm:ss".to_owned(),
            enable_all_category: true,
            automatic_backup: AutomaticBackupConfig::default(),
            menu_rows: MenuRowsConfig::default(),
            compact_database: true,
            enabled_backups: EnabledBackupsConfig::default(),
            save_limits,
            enable_discord_addon: false,
            search: SearchConfig::default(),
            debug: false,
            version: 9,
        }
    }
}

impl AxConfig {
    /// Returns whether a given [`BackupReason`] is enabled by `config.yml`.
    pub fn is_reason_enabled(&self, reason: &BackupReason) -> bool {
        match reason {
            BackupReason::All => true,
            BackupReason::Death => self.enabled_backups.death,
            BackupReason::Join => self.enabled_backups.join,
            BackupReason::Quit => self.enabled_backups.quit,
            BackupReason::WorldChange => self.enabled_backups.world_change,
            BackupReason::GamemodeChange => self.enabled_backups.gamemode_change,
            BackupReason::ContainerClose => self.enabled_backups.container_close,
            BackupReason::EnderChest => self.enabled_backups.ender_chest,
            BackupReason::Automatic => self.automatic_backup.enabled,
            BackupReason::Manual | BackupReason::Custom(_) => true,
        }
    }

    /// Returns the per-player max save limit for `reason`, or `None` if unlimited (`<= 0` / `-1`).
    pub fn save_limit_for(&self, reason: &BackupReason) -> Option<i64> {
        let key = reason.config_key();
        self.save_limits.get(&key).copied().filter(|&v| v > 0)
    }

    /// Returns the total per-player max save limit, or `None` if unlimited.
    pub fn total_save_limit(&self) -> Option<i64> {
        self.save_limits.get("total").copied().filter(|&v| v > 0)
    }

    /// Converts Java's `SimpleDateFormat` subset used in `config.yml` to a `chrono` format string.
    pub fn chrono_date_format(&self) -> String {
        self.date_format
            .replace("yyyy", "%Y")
            .replace("MM", "%m")
            .replace("dd", "%d")
            .replace("HH", "%H")
            .replace("hh", "%I")
            .replace("mm", "%M")
            .replace("ss", "%S")
            .replace('a', "%p")
    }
}

/// `database:` block from `config.yml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct DatabaseConfig {
    /// Original backend type (`h2`, `mysql`, or `sqlite`).
    #[serde(rename = "type")]
    pub db_type: String,
    /// Host address (unused for local SQLite WAL).
    pub address: String,
    /// Port (unused for local SQLite WAL).
    pub port: u16,
    /// Database name.
    pub database: String,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            db_type: "h2".to_owned(),
            address: "127.0.0.1".to_owned(),
            port: 3306,
            database: "admin".to_owned(),
        }
    }
}

/// `automatic-backup:` block from `config.yml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AutomaticBackupConfig {
    /// Whether periodic automatic backups are enabled.
    pub enabled: bool,
    /// Interval in seconds between periodic backups.
    pub seconds: u64,
}

impl Default for AutomaticBackupConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            seconds: 180,
        }
    }
}

/// `menu-rows:` block from `config.yml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct MenuRowsConfig {
    /// Main categories menu rows (clamped 2..=6).
    #[serde(rename = "main-menu")]
    pub main_menu: u32,
    /// Backup selector menu rows (clamped 2..=6).
    #[serde(rename = "backup-selector")]
    pub backup_selector: u32,
}

impl Default for MenuRowsConfig {
    fn default() -> Self {
        Self {
            main_menu: 4,
            backup_selector: 4,
        }
    }
}

impl MenuRowsConfig {
    /// Returns safe main-menu row count clamped to `2..=6`.
    pub fn safe_main(&self) -> u32 {
        self.main_menu.clamp(2, 6)
    }

    /// Returns safe backup-selector row count clamped to `2..=6`.
    pub fn safe_selector(&self) -> u32 {
        self.backup_selector.clamp(2, 6)
    }
}

/// `enabled-backups:` block from `config.yml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct EnabledBackupsConfig {
    /// Capture ender chest snapshots.
    #[serde(rename = "ender-chest")]
    pub ender_chest: bool,
    /// Capture on player death.
    pub death: bool,
    /// Capture on player join.
    pub join: bool,
    /// Capture on player quit.
    pub quit: bool,
    /// Capture on world change.
    #[serde(rename = "world-change")]
    pub world_change: bool,
    /// Capture on gamemode change.
    #[serde(rename = "gamemode-change")]
    pub gamemode_change: bool,
    /// Capture on container close.
    #[serde(rename = "container-close")]
    pub container_close: bool,
}

impl Default for EnabledBackupsConfig {
    fn default() -> Self {
        Self {
            ender_chest: true,
            death: true,
            join: true,
            quit: true,
            world_change: true,
            gamemode_change: true,
            container_close: true,
        }
    }
}

/// `search:` block from `config.yml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchConfig {
    /// Maximum search matches.
    #[serde(rename = "maximum-matches")]
    pub maximum_matches: usize,
    /// Timeout in seconds.
    #[serde(rename = "timeout-seconds")]
    pub timeout_seconds: u64,
    /// Maximum concurrent search tasks.
    #[serde(rename = "maximum-tasks")]
    pub maximum_tasks: usize,
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            maximum_matches: 1000,
            timeout_seconds: 60,
            maximum_tasks: 4,
        }
    }
}

/// Subset of `messages.yml` used across commands and GUIs.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AxMessages {
    /// Reload success message.
    pub reloaded: String,
    /// Reload failure template.
    #[serde(rename = "reload-fail")]
    pub reload_fail: String,
    /// Cleanup success message.
    #[serde(rename = "cleaned-up")]
    pub cleaned_up: String,
    /// Manual backup message.
    #[serde(rename = "manual-backup")]
    pub manual_backup: String,
    /// Manual backup-all message.
    #[serde(rename = "manual-backup-all")]
    pub manual_backup_all: String,
    /// Error messages.
    pub errors: MessageErrors,
    /// GUI title/item definitions.
    pub guis: MessageGuis,
    /// Category display metadata.
    pub categories: BTreeMap<String, CategoryDisplay>,
    /// Schema version.
    #[serde(deserialize_with = "de_version_u32")]
    pub version: u32,
}

impl Default for AxMessages {
    fn default() -> Self {
        Self {
            reloaded: "&#33FF33Successfully reloaded plugin!".to_owned(),
            reload_fail: "&#FF3333Failed to reload %file%!".to_owned(),
            cleaned_up: "&#33FF33Successfully cleaned up database!".to_owned(),
            manual_backup: "&#33FF33Successfully made a manual backup for &f%player%&#33FF33!"
                .to_owned(),
            manual_backup_all: "&#33FF33Successfully made a manual backup for all players!"
                .to_owned(),
            errors: MessageErrors::default(),
            guis: MessageGuis::default(),
            categories: BTreeMap::new(),
            version: 9,
        }
    }
}

/// `errors:` block from `messages.yml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct MessageErrors {
    /// Missing permission.
    #[serde(rename = "no-permission")]
    pub no_permission: String,
    /// Target player is offline.
    #[serde(rename = "player-offline")]
    pub player_offline: String,
    /// Player has no saved backups.
    #[serde(rename = "unknown-player")]
    pub unknown_player: String,
    /// Console attempted a player-only command.
    #[serde(rename = "not-player")]
    pub not_player: String,
    /// World not loaded.
    #[serde(rename = "world-not-found")]
    pub world_not_found: String,
}

impl Default for MessageErrors {
    fn default() -> Self {
        Self {
            no_permission: "&#FF3333You don't have permission to run this command!".to_owned(),
            player_offline: "&#FF3333The player must be online to restore their inventory!"
                .to_owned(),
            unknown_player: "&#FF3333This player has no backups saved!".to_owned(),
            not_player: "&#FF3333You must be a player to execute this command!".to_owned(),
            world_not_found: "&#FF3333The world of this location doesn't exist or it isn't loaded."
                .to_owned(),
        }
    }
}

/// `guis:` block from `messages.yml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct MessageGuis {
    /// Main categories menu.
    pub maingui: GuiTitle,
    /// Category backup list menu.
    pub categorygui: GuiTitle,
    /// Backup preview menu.
    pub previewgui: GuiTitle,
}

impl Default for MessageGuis {
    fn default() -> Self {
        Self {
            maingui: GuiTitle {
                title: "&0&lRestore > &8%player%".to_owned(),
            },
            categorygui: GuiTitle {
                title: "&0&lRestore > &8%player%".to_owned(),
            },
            previewgui: GuiTitle {
                title: "&0&lRestore > &8%player%".to_owned(),
            },
        }
    }
}

/// Minimal title container.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct GuiTitle {
    /// GUI title template.
    pub title: String,
}

impl Default for GuiTitle {
    fn default() -> Self {
        Self {
            title: "&0&lRestore > &8%player%".to_owned(),
        }
    }
}

/// Category display metadata from `messages.yml`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CategoryDisplay {
    /// Raw category name.
    pub raw: String,
    /// Item material name.
    pub material: String,
    /// Display name template.
    pub name: String,
    /// Lore lines.
    pub lore: Vec<String>,
}

/// Subset of `discord.yml` for webhook compatibility.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AxDiscordConfig {
    /// Discord webhook URL.
    pub url: String,
    /// Bot token (optional, disabled unless `enable-discord-addon: true`).
    pub token: String,
    /// Bot activity text.
    #[serde(rename = "bot-activity")]
    pub bot_activity: String,
    /// Target channel id.
    #[serde(rename = "channel-id")]
    pub channel_id: String,
    /// Backup creation webhook settings.
    #[serde(rename = "backup-create")]
    pub backup_create: WebhookToggle,
    /// Backup restore webhook settings.
    #[serde(rename = "backup-restore")]
    pub backup_restore: WebhookToggle,
    /// Backup export webhook settings.
    #[serde(rename = "backup-export")]
    pub backup_export: WebhookToggle,
    /// Schema version.
    #[serde(deserialize_with = "de_version_u32")]
    pub version: u32,
}

/// Minimal webhook toggle.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WebhookToggle {
    /// Whether this webhook trigger is enabled.
    pub enabled: bool,
}

/// Bundle of resolved paths and loaded YAML configs.
#[derive(Clone, Debug)]
pub struct ConfigBundle {
    /// Resolved AxInventoryRestore directory (`../AxInventoryRestore` if present, else `data_dir`).
    pub ax_dir: PathBuf,
    /// Active SQLite WAL database path (`data_dir/invrestore.db`).
    pub db_path: PathBuf,
    /// Parsed `config.yml`.
    pub config: AxConfig,
    /// Parsed `messages.yml`.
    pub messages: AxMessages,
    /// Parsed `discord.yml`.
    pub discord: AxDiscordConfig,
    /// Optional non-fatal load warnings.
    pub warnings: Vec<String>,
}

impl ConfigBundle {
    /// Resolves sibling `../AxInventoryRestore/` when present, falling back to `data_dir`.
    pub fn resolve_ax_dir(data_dir: &Path) -> PathBuf {
        if let Some(parent) = data_dir.parent() {
            let sibling = parent.join("AxInventoryRestore");
            if sibling.is_dir() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Loads `config.yml`, `messages.yml`, and `discord.yml` with forgiving fallback.
    pub fn load_from_disk(data_dir: &Path) -> Self {
        let ax_dir = Self::resolve_ax_dir(data_dir);
        let db_path = data_dir.join("invrestore.db");
        let mut warnings = Vec::new();

        let config = load_yaml_or_default::<AxConfig>(&ax_dir, data_dir, "config.yml", &mut warnings);
        let messages =
            load_yaml_or_default::<AxMessages>(&ax_dir, data_dir, "messages.yml", &mut warnings);
        let discord = load_yaml_or_default::<AxDiscordConfig>(
            &ax_dir,
            data_dir,
            "discord.yml",
            &mut warnings,
        );

        Self {
            ax_dir,
            db_path,
            config,
            messages,
            discord,
            warnings,
        }
    }
}

fn load_yaml_or_default<T>(
    primary_dir: &Path,
    fallback_dir: &Path,
    filename: &str,
    warnings: &mut Vec<String>,
) -> T
where
    T: for<'de> Deserialize<'de> + Default,
{
    let primary = primary_dir.join(filename);
    let path = if primary.is_file() {
        primary
    } else {
        fallback_dir.join(filename)
    };
    if !path.is_file() {
        return T::default();
    }
    match std::fs::read_to_string(&path) {
        Ok(raw) => match serde_yaml::from_str::<T>(&raw) {
            Ok(parsed) => parsed,
            Err(err) => {
                warnings.push(format!("failed to parse {}: {err}", path.display()));
                T::default()
            }
        },
        Err(err) => {
            warnings.push(format!("failed to read {}: {err}", path.display()));
            T::default()
        }
    }
}
