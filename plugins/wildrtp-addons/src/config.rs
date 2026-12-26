//! Configuration loading with 1:1 `BetterRTPAddons/config.yml` parity and `config.toml` overrides.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_yaml::Value as YamlValue;

/// Default `plugins/wildrtp-addons/config.toml` wrapper configuration.
pub const DEFAULT_PLUGIN_CONFIG_TOML: &str = r#"# WildRtpAddons host wrapper configuration.
# When sibling `../BetterRTPAddons/` exists, config.yml, lang/*.yml,
# data/addon_logger.db, and data/addon_portals.db are read directly from it
# unless explicitly overridden below.
# addons_dir = ""
# logger_db_path = ""
# portals_db_path = ""
# language_file = ""
"#;

/// Optional plugin-level TOML overrides (`plugins/wildrtp-addons/config.toml`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct PluginConfig {
    /// Explicit path to a `BetterRTPAddons` plugin directory.
    pub addons_dir: String,
    /// Explicit path to `addon_logger.db`.
    pub logger_db_path: String,
    /// Explicit path to `addon_portals.db`.
    pub portals_db_path: String,
    /// Optional language file override (e.g. `"en.yml"`).
    pub language_file: Option<String>,
}

impl PluginConfig {
    /// Loads `config.toml` from `path`, falling back to defaults if missing or invalid.
    pub fn load_from_path(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|s| toml::from_str::<Self>(&s).ok())
            .unwrap_or_default()
    }

    /// Resolves the active `BetterRTPAddons` directory (sibling `../BetterRTPAddons` if present,
    /// else `data_dir`).
    pub fn resolve_addons_dir(&self, data_dir: &Path) -> PathBuf {
        let trimmed = self.addons_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
        if let Some(parent) = data_dir.parent() {
            let sibling = parent.join("BetterRTPAddons");
            if sibling.is_dir() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Resolves the active `data/addon_logger.db` path.
    pub fn resolve_logger_db_path(&self, addons_dir: &Path, data_dir: &Path) -> PathBuf {
        let trimmed = self.logger_db_path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
        let primary = addons_dir.join("data").join("addon_logger.db");
        if addons_dir.is_dir() || primary.is_file() {
            return primary;
        }
        data_dir.join("data").join("addon_logger.db")
    }

    /// Resolves the active `data/addon_portals.db` path.
    pub fn resolve_portals_db_path(&self, addons_dir: &Path, data_dir: &Path) -> PathBuf {
        let trimmed = self.portals_db_path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
        let primary = addons_dir.join("data").join("addon_portals.db");
        if addons_dir.is_dir() || primary.is_file() {
            return primary;
        }
        data_dir.join("data").join("addon_portals.db")
    }
}

/// Warning trigger inside `Flashback.Timer.Warnings`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlashbackWarning {
    /// Seconds remaining when this warning should be sent.
    pub seconds_left: u64,
    /// Legacy/MiniMessage formatted warning message.
    pub message: String,
}

/// `Flashback` addon configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlashbackConfig {
    /// Whether the Flashback addon is enabled.
    pub enabled: bool,
    /// Delay in seconds before returning the player to their pre-RTP location.
    pub delay_seconds: u64,
    /// Warning thresholds sorted descending by `seconds_left`.
    pub warnings: Vec<FlashbackWarning>,
}

impl Default for FlashbackConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            delay_seconds: 600,
            warnings: vec![
                FlashbackWarning {
                    seconds_left: 600,
                    message: "&cYou have 10 minutes here, collect and explore and much as you can!"
                        .to_owned(),
                },
                FlashbackWarning {
                    seconds_left: 60,
                    message: "&eYou have 60 seconds left! Grab all your materials quick!".to_owned(),
                },
                FlashbackWarning {
                    seconds_left: 1,
                    message: "&eHang on! It's going to get bumpy!".to_owned(),
                },
            ],
        }
    }
}

/// `Logger` addon configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoggerConfig {
    /// Whether the Logger addon is enabled.
    pub enabled: bool,
    /// Whether to mirror RTP log lines to server console.
    pub log_to_console: bool,
    /// Whether to append RTP log lines to `log.txt`.
    pub log_to_file: bool,
    /// Java-style date/time format string (e.g. `yyyy-MM-dd HH:mm:ss`).
    pub format: String,
}

impl Default for LoggerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            log_to_console: true,
            log_to_file: true,
            format: "yyyy-MM-dd HH:mm:ss".to_owned(),
        }
    }
}

/// `Portals` addon configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortalsConfig {
    /// Whether the Portals addon is enabled.
    pub enabled: bool,
    /// Whether portals bypass BetterRTP warmup delay/cost.
    pub ignore_delay: bool,
    /// Whether portals bypass BetterRTP cooldown.
    pub ignore_cooldown: bool,
    /// Minimum milliseconds between portal triggers for the same player (anti-spam debounce).
    pub trigger_cooldown_ms: i64,
}

impl Default for PortalsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            ignore_delay: true,
            ignore_cooldown: true,
            trigger_cooldown_ms: 2_000,
        }
    }
}

/// `ExtraEffects` addon configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtraEffectsConfig {
    /// Whether the ExtraEffects addon is enabled.
    pub enabled: bool,
    /// Whether Y-offset drop/effect is enabled.
    pub y_offset_enabled: bool,
    /// Vertical offset in blocks.
    pub y_offset: i32,
}

impl Default for ExtraEffectsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            y_offset_enabled: true,
            y_offset: 50,
        }
    }
}

/// `MagicStick` item appearance & behavior configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MagicStickConfig {
    /// Whether the MagicStick addon is enabled.
    pub enabled: bool,
    /// Whether to grant a MagicStick to players on their first join.
    pub give_first_join: bool,
    /// Stack amount given on first join.
    pub first_join_amount: u32,
    /// Custom display name (`&` legacy or MiniMessage).
    pub item_name: String,
    /// Minecraft item material (e.g. `Stick` -> `minecraft:stick`).
    pub item_material: String,
    /// Lore lines on the item.
    pub item_lore: Vec<String>,
    /// Whether right-clicking consumes 1 MagicStick.
    pub take: bool,
}

impl Default for MagicStickConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            give_first_join: true,
            first_join_amount: 1,
            item_name: "&d&lMagic RTP Stick &8(Right-Click)".to_owned(),
            item_material: "Stick".to_owned(),
            item_lore: vec![
                String::new(),
                "&7Right click this stick and unlock".to_owned(),
                "&7a brand new adventure!".to_owned(),
            ],
            take: true,
        }
    }
}

/// `Commands` / `ExtraCommands` addon configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandsAddonConfig {
    /// Whether post-RTP / event command execution is enabled.
    pub enabled: bool,
    /// Whether teleport-event commands are enabled.
    pub on_teleport_enabled: bool,
    /// Console commands executed on successful RTP (`%player_name%`, `%world%`, `%x%`, `%y%`, `%z%`).
    pub on_teleport_commands: Vec<String>,
    /// Whether cancelled-event commands are enabled.
    pub on_cancelled_enabled: bool,
    /// Console commands executed when an RTP is cancelled.
    pub on_cancelled_commands: Vec<String>,
}

impl Default for CommandsAddonConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            on_teleport_enabled: true,
            on_teleport_commands: vec![
                "broadcast &cThe player %player_name% just teleported!".to_owned(),
            ],
            on_cancelled_enabled: false,
            on_cancelled_commands: vec![
                "broadcast &e%player_name% moved while trying to rtp, chump!".to_owned(),
            ],
        }
    }
}

/// `Parties` / `Party` addon configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartiesConfig {
    /// Whether RTP-together Parties addon is enabled.
    pub enabled: bool,
}

impl Default for PartiesConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// One world button entry inside `RTPMenu.WorldList` / `Interfaces`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RtpMenuWorldEntry {
    /// Target world name.
    pub world: String,
    /// Button display name.
    pub name: String,
    /// Button item material.
    pub item: String,
    /// Inventory slot index.
    pub slot: u32,
    /// Button lore lines.
    pub lore: Vec<String>,
}

/// `RTPMenu` / `Interfaces` addon configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RtpMenuConfig {
    /// Whether the RTP world-select interface addon is enabled.
    pub enabled: bool,
    /// Menu auto-refresh interval in ticks (`0` disables auto-refresh).
    pub auto_refresh: u32,
    /// Menu title.
    pub title: String,
    /// Auto-center items if fewer than 9 worlds.
    pub auto_center: bool,
    /// Number of inventory rows (1..=6).
    pub lines: u32,
    /// Configured world menu entries.
    pub world_list: Vec<RtpMenuWorldEntry>,
}

impl Default for RtpMenuConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            auto_refresh: 0,
            title: "Choose World".to_owned(),
            auto_center: true,
            lines: 3,
            world_list: Vec::new(),
        }
    }
}

/// `FirstJoin` automatic RTP addon configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirstJoinConfig {
    /// Whether to automatically trigger RTP when a brand-new player joins for the first time.
    pub enabled: bool,
    /// Optional target world name (empty = player's current world).
    pub world: String,
    /// Whether first-join RTP bypasses cooldown.
    pub bypass_cooldown: bool,
    /// Whether first-join RTP bypasses economy cost.
    pub bypass_cost: bool,
    /// Delay in server ticks after `PlayerJoin` before triggering RTP.
    pub delay_ticks: u64,
}

impl Default for FirstJoinConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            world: String::new(),
            bypass_cooldown: true,
            bypass_cost: true,
            delay_ticks: 20,
        }
    }
}

/// `Worlds` addon configuration (per-world addon toggle or whitelist).
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WorldsAddonConfig {
    /// Whether the Worlds addon toggle is enabled.
    pub enabled: bool,
    /// Optional per-world enabled overrides (`world_name -> enabled`).
    pub overrides: BTreeMap<String, bool>,
}

/// Complete parsed `BetterRTPAddons/config.yml` configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddonsConfig {
    /// Language file name under `lang/` (e.g. `en.yml`).
    pub language_file: String,
    /// Flashback addon config.
    pub flashback: FlashbackConfig,
    /// Logger addon config.
    pub logger: LoggerConfig,
    /// Portals addon config.
    pub portals: PortalsConfig,
    /// ExtraEffects addon config.
    pub extra_effects: ExtraEffectsConfig,
    /// MagicStick addon config.
    pub magic_stick: MagicStickConfig,
    /// Commands / ExtraCommands addon config.
    pub commands: CommandsAddonConfig,
    /// Parties / Party addon config.
    pub parties: PartiesConfig,
    /// RTPMenu / Interfaces addon config.
    pub rtp_menu: RtpMenuConfig,
    /// FirstJoin auto-RTP addon config.
    pub first_join: FirstJoinConfig,
    /// Worlds addon config.
    pub worlds: WorldsAddonConfig,
}

impl Default for AddonsConfig {
    fn default() -> Self {
        Self {
            language_file: "en.yml".to_owned(),
            flashback: FlashbackConfig::default(),
            logger: LoggerConfig::default(),
            portals: PortalsConfig::default(),
            extra_effects: ExtraEffectsConfig::default(),
            magic_stick: MagicStickConfig::default(),
            commands: CommandsAddonConfig::default(),
            parties: PartiesConfig::default(),
            rtp_menu: RtpMenuConfig::default(),
            first_join: FirstJoinConfig::default(),
            worlds: WorldsAddonConfig::default(),
        }
    }
}

impl AddonsConfig {
    /// Loads `config.yml` from `addons_dir`, falling back to `data_dir`, then defaults.
    pub fn load_with_fallback(
        addons_dir: &Path,
        data_dir: &Path,
    ) -> (Self, Option<PathBuf>, Option<String>) {
        let candidates = [addons_dir.join("config.yml"), data_dir.join("config.yml")];
        for path in candidates {
            if path.is_file() {
                match fs::read_to_string(&path) {
                    Ok(raw) => match Self::from_yaml_str(&raw) {
                        Ok(cfg) => return (cfg, Some(path), None),
                        Err(err) => {
                            return (
                                Self::default(),
                                Some(path.clone()),
                                Some(format!("failed to parse {}: {err}", path.display())),
                            );
                        }
                    },
                    Err(err) => {
                        return (
                            Self::default(),
                            Some(path.clone()),
                            Some(format!("failed to read {}: {err}", path.display())),
                        );
                    }
                }
            }
        }
        (Self::default(), None, None)
    }

    /// Parses a `BetterRTPAddons/config.yml` YAML string with tolerant handling for
    /// Bukkit integer-keyed lists (`Flashback.Timer.Warnings`, `RTPMenu.WorldList`) and
    /// alternate section aliases (`ExtraCommands`, `Interfaces`, `Party`, `FirstJoin`, `Worlds`).
    pub fn from_yaml_str(raw: &str) -> Result<Self, String> {
        let root: YamlValue =
            serde_yaml::from_str(raw).map_err(|e| format!("YAML syntax error: {e}"))?;
        let mut cfg = Self::default();

        if let Some(lang) = get_str(&root, &["Language-File"])
            .or_else(|| get_str(&root, &["LanguageFile"]))
            .or_else(|| get_str(&root, &["Language"]))
        {
            cfg.language_file = lang;
        }

        // Flashback
        if let Some(fb) = get_map_ci(&root, "Flashback") {
            if let Some(v) = get_bool_ci(fb, "Enabled") {
                cfg.flashback.enabled = v;
            }
            if let Some(timer) = get_map_ci(fb, "Timer") {
                if let Some(delay) = get_u64_ci(timer, "Delay") {
                    cfg.flashback.delay_seconds = delay;
                }
                if let Some(warnings_val) = get_ci(timer, "Warnings")
                    && let Some(seq) = warnings_val.as_sequence()
                {
                    let mut parsed = Vec::new();
                    for item in seq {
                        if let Some(map) = item.as_mapping() {
                            for (k, v) in map {
                                let secs = k.as_u64().or_else(|| {
                                    k.as_str().and_then(|s| s.trim().parse::<u64>().ok())
                                });
                                if let (Some(seconds_left), Some(msg)) = (secs, v.as_str()) {
                                    parsed.push(FlashbackWarning {
                                        seconds_left,
                                        message: msg.to_owned(),
                                    });
                                }
                            }
                        }
                    }
                    parsed.sort_by_key(|a| std::cmp::Reverse(a.seconds_left));
                    cfg.flashback.warnings = parsed;
                }
            }
        }

        // Logger
        if let Some(log) = get_map_ci(&root, "Logger") {
            if let Some(v) = get_bool_ci(log, "Enabled") {
                cfg.logger.enabled = v;
            }
            if let Some(v) = get_bool_ci(log, "LogToConsole") {
                cfg.logger.log_to_console = v;
            }
            if let Some(v) = get_bool_ci(log, "LogToFile") {
                cfg.logger.log_to_file = v;
            }
            if let Some(v) = get_str_ci(log, "Format") {
                cfg.logger.format = v;
            }
        }

        // Portals
        if let Some(portals) = get_map_ci(&root, "Portals") {
            if let Some(v) = get_bool_ci(portals, "Enabled") {
                cfg.portals.enabled = v;
            }
            if let Some(v) = get_bool_ci(portals, "IgnoreDelay") {
                cfg.portals.ignore_delay = v;
            }
            if let Some(v) = get_bool_ci(portals, "IgnoreCooldown") {
                cfg.portals.ignore_cooldown = v;
            }
            if let Some(v) = get_u64_ci(portals, "TriggerCooldownMs") {
                cfg.portals.trigger_cooldown_ms = i64::try_from(v).unwrap_or(2_000);
            }
        }

        // ExtraEffects
        if let Some(fx) = get_map_ci(&root, "ExtraEffects") {
            if let Some(v) = get_bool_ci(fx, "Enabled") {
                cfg.extra_effects.enabled = v;
            }
            if let Some(yoff) = get_map_ci(fx, "YOffset") {
                if let Some(v) = get_bool_ci(yoff, "Enabled") {
                    cfg.extra_effects.y_offset_enabled = v;
                }
                if let Some(v) = get_i64_ci(yoff, "Offset") {
                    cfg.extra_effects.y_offset = i32::try_from(v).unwrap_or(50);
                }
            }
        }

        // MagicStick
        if let Some(ms) = get_map_ci(&root, "MagicStick") {
            if let Some(v) = get_bool_ci(ms, "Enabled") {
                cfg.magic_stick.enabled = v;
            }
            if let Some(v) = get_bool_ci(ms, "Take") {
                cfg.magic_stick.take = v;
            }
            if let Some(gfj) = get_map_ci(ms, "GiveFirstJoin") {
                if let Some(v) = get_bool_ci(gfj, "Enabled") {
                    cfg.magic_stick.give_first_join = v;
                }
                if let Some(v) = get_u64_ci(gfj, "Amount") {
                    cfg.magic_stick.first_join_amount = u32::try_from(v).unwrap_or(1).max(1);
                }
            }
            if let Some(item) = get_map_ci(ms, "Item") {
                if let Some(v) = get_str_ci(item, "Name") {
                    cfg.magic_stick.item_name = v;
                }
                if let Some(v) = get_str_ci(item, "Material") {
                    cfg.magic_stick.item_material = v;
                }
                if let Some(lore) = get_string_list_ci(item, "Lore") {
                    cfg.magic_stick.item_lore = lore;
                }
            }
        }

        // Commands / ExtraCommands
        if let Some(cmds) = get_map_ci(&root, "Commands").or_else(|| get_map_ci(&root, "ExtraCommands"))
        {
            if let Some(v) = get_bool_ci(cmds, "Enabled") {
                cfg.commands.enabled = v;
            }
            if let Some(events) = get_map_ci(cmds, "Events") {
                if let Some(tp) = get_map_ci(events, "Teleport") {
                    if let Some(v) = get_bool_ci(tp, "Enabled") {
                        cfg.commands.on_teleport_enabled = v;
                    }
                    if let Some(list) = get_string_list_ci(tp, "Commands") {
                        cfg.commands.on_teleport_commands = list;
                    }
                }
                if let Some(cancel) = get_map_ci(events, "Cancelled") {
                    if let Some(v) = get_bool_ci(cancel, "Enabled") {
                        cfg.commands.on_cancelled_enabled = v;
                    }
                    if let Some(list) = get_string_list_ci(cancel, "Commands") {
                        cfg.commands.on_cancelled_commands = list;
                    }
                }
            }
            if let Some(list) = get_string_list_ci(cmds, "Commands")
                && !list.is_empty()
            {
                cfg.commands.on_teleport_commands = list;
            }
        }

        // Parties / Party
        if let Some(parties) = get_map_ci(&root, "Parties").or_else(|| get_map_ci(&root, "Party"))
            && let Some(v) = get_bool_ci(parties, "Enabled")
        {
            cfg.parties.enabled = v;
        }

        // RTPMenu / Interfaces
        if let Some(menu) = get_map_ci(&root, "RTPMenu").or_else(|| get_map_ci(&root, "Interfaces"))
        {
            if let Some(v) = get_bool_ci(menu, "Enabled") {
                cfg.rtp_menu.enabled = v;
            }
            if let Some(v) = get_u64_ci(menu, "AutoRefresh") {
                cfg.rtp_menu.auto_refresh = u32::try_from(v).unwrap_or(0);
            }
            if let Some(v) = get_str_ci(menu, "Title") {
                cfg.rtp_menu.title = v;
            }
            if let Some(v) = get_bool_ci(menu, "AutoCenter") {
                cfg.rtp_menu.auto_center = v;
            }
            if let Some(v) = get_u64_ci(menu, "Lines") {
                cfg.rtp_menu.lines = u32::try_from(v).unwrap_or(3).clamp(1, 6);
            }
            if let Some(wl) = get_ci(menu, "WorldList")
                && let Some(seq) = wl.as_sequence()
            {
                let mut entries = Vec::new();
                for item in seq {
                    if let Some(map) = item.as_mapping() {
                        for (wk, wv) in map {
                            if let Some(world_name) = wk.as_str() {
                                entries.push(RtpMenuWorldEntry {
                                    world: world_name.to_owned(),
                                    name: get_str_ci(wv, "Name")
                                        .unwrap_or_else(|| world_name.to_owned()),
                                    item: get_str_ci(wv, "Item")
                                        .unwrap_or_else(|| "map".to_owned()),
                                    slot: get_u64_ci(wv, "Slot")
                                        .and_then(|s| u32::try_from(s).ok())
                                        .unwrap_or(0),
                                    lore: get_string_list_ci(wv, "Lore").unwrap_or_default(),
                                });
                            }
                        }
                    }
                }
                cfg.rtp_menu.world_list = entries;
            }
        }

        // FirstJoin
        if let Some(fj) = get_map_ci(&root, "FirstJoin") {
            if let Some(v) = get_bool_ci(fj, "Enabled") {
                cfg.first_join.enabled = v;
            }
            if let Some(v) = get_str_ci(fj, "World") {
                cfg.first_join.world = v;
            }
            if let Some(v) = get_bool_ci(fj, "BypassCooldown") {
                cfg.first_join.bypass_cooldown = v;
            }
            if let Some(v) = get_bool_ci(fj, "BypassCost") {
                cfg.first_join.bypass_cost = v;
            }
            if let Some(v) = get_u64_ci(fj, "DelayTicks") {
                cfg.first_join.delay_ticks = v;
            }
        }

        // Worlds
        if let Some(worlds) = get_map_ci(&root, "Worlds") {
            if let Some(v) = get_bool_ci(worlds, "Enabled") {
                cfg.worlds.enabled = v;
            }
            if let Some(map) = worlds.as_mapping() {
                for (k, v) in map {
                    if let Some(name) = k.as_str()
                        && !name.eq_ignore_ascii_case("Enabled")
                        && let Some(flag) = v.as_bool()
                    {
                        cfg.worlds.overrides.insert(name.to_owned(), flag);
                    }
                }
            }
        }

        Ok(cfg)
    }

    /// Applies optional overrides from `config.toml`.
    pub fn apply_overrides(&mut self, plugin_cfg: &PluginConfig) {
        if let Some(ref lang) = plugin_cfg.language_file
            && !lang.trim().is_empty()
        {
            self.language_file = lang.trim().to_owned();
        }
    }

    /// Returns `(addon_name, enabled)` pairs for `/rtpa list` and `/rtpa info`.
    pub fn addon_statuses(&self) -> Vec<(&'static str, bool)> {
        vec![
            ("Logger", self.logger.enabled),
            ("Portals", self.portals.enabled),
            ("Flashback", self.flashback.enabled),
            ("ExtraEffects", self.extra_effects.enabled),
            ("MagicStick", self.magic_stick.enabled),
            ("Commands", self.commands.enabled),
            ("Parties", self.parties.enabled),
            ("RTPMenu", self.rtp_menu.enabled),
            ("FirstJoin", self.first_join.enabled),
            ("Worlds", self.worlds.enabled),
        ]
    }
}

/// Converts a Bukkit/Java material token like `"Stick"` or `"ENDER_PEARL"` into a valid
/// Minecraft item key (`"minecraft:stick"`, `"minecraft:ender_pearl"`).
pub fn normalize_material_key(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return "minecraft:stick".to_owned();
    }
    if trimmed.contains(':') {
        trimmed
    } else {
        format!("minecraft:{trimmed}")
    }
}

/// Converts a Java `SimpleDateFormat` pattern (like `yyyy-MM-dd HH:mm:ss`) into a `chrono`
/// strftime format string.
pub fn java_date_format_to_chrono(pattern: &str) -> String {
    if pattern.trim().is_empty() {
        return "%Y-%m-%d %H:%M:%S".to_owned();
    }
    pattern
        .replace("yyyy", "%Y")
        .replace("yy", "%y")
        .replace("MM", "%m")
        .replace("dd", "%d")
        .replace("HH", "%H")
        .replace("hh", "%I")
        .replace("mm", "%M")
        .replace("ss", "%S")
}

fn get_ci<'a>(val: &'a YamlValue, key: &str) -> Option<&'a YamlValue> {
    let map = val.as_mapping()?;
    for (k, v) in map {
        if let Some(ks) = k.as_str()
            && ks.eq_ignore_ascii_case(key)
        {
            return Some(v);
        }
    }
    None
}

fn get_map_ci<'a>(val: &'a YamlValue, key: &str) -> Option<&'a YamlValue> {
    get_ci(val, key).filter(|v| v.is_mapping())
}

fn get_str(val: &YamlValue, path: &[&str]) -> Option<String> {
    let mut cur = val;
    for seg in path {
        cur = get_ci(cur, seg)?;
    }
    cur.as_str().map(str::to_owned)
}

fn get_str_ci(val: &YamlValue, key: &str) -> Option<String> {
    get_ci(val, key).and_then(|v| v.as_str()).map(str::to_owned)
}

fn get_bool_ci(val: &YamlValue, key: &str) -> Option<bool> {
    get_ci(val, key).and_then(YamlValue::as_bool)
}

fn get_u64_ci(val: &YamlValue, key: &str) -> Option<u64> {
    get_ci(val, key).and_then(|v| {
        v.as_u64()
            .or_else(|| v.as_i64().and_then(|i| u64::try_from(i).ok()))
    })
}

fn get_i64_ci(val: &YamlValue, key: &str) -> Option<i64> {
    get_ci(val, key).and_then(YamlValue::as_i64)
}

fn get_string_list_ci(val: &YamlValue, key: &str) -> Option<Vec<String>> {
    let seq = get_ci(val, key)?.as_sequence()?;
    Some(
        seq.iter()
            .filter_map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .or_else(|| v.as_i64().map(|n| n.to_string()))
            })
            .collect(),
    )
}
