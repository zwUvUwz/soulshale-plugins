//! Exact YAML configuration loaders for `PlayTime` (`config.yml`, `messages.yml`, and
//! `rewards/{constant,daily,session,streaks,unique}.yml`).

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_yaml::Value;

use crate::error::PlayTimeError;

/// The 5 reward categories supported by `PlayTime`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RewardType {
    /// Repeatable rewards earned every `interval` seconds of total playtime.
    Constant,
    /// One-time milestone rewards at `at` seconds of total playtime.
    Unique,
    /// Stay online continuously for `at` seconds in a single session.
    Session,
    /// Earn once per calendar day after playing `interval` seconds today.
    Daily,
    /// Play at least `Duration` minutes per day for `Days` consecutive days.
    Streaks,
}

impl RewardType {
    /// All 5 reward types in menu display order.
    pub const ALL: [Self; 5] = [
        Self::Constant,
        Self::Unique,
        Self::Session,
        Self::Daily,
        Self::Streaks,
    ];

    /// Lowercase key (`constant`, `unique`, `session`, `daily`, `streaks`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Constant => "constant",
            Self::Unique => "unique",
            Self::Session => "session",
            Self::Daily => "daily",
            Self::Streaks => "streaks",
        }
    }

    /// Parses a reward type string (case-insensitive).
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "constant" => Some(Self::Constant),
            "unique" => Some(Self::Unique),
            "session" => Some(Self::Session),
            "daily" => Some(Self::Daily),
            "streak" | "streaks" => Some(Self::Streaks),
            _ => None,
        }
    }

    /// Reward YAML filename inside `rewards/`.
    #[must_use]
    pub const fn file_name(self) -> &'static str {
        match self {
            Self::Constant => "constant.yml",
            Self::Unique => "unique.yml",
            Self::Session => "session.yml",
            Self::Daily => "daily.yml",
            Self::Streaks => "streaks.yml",
        }
    }
}

/// Complete hot-reloadable configuration bundle for `playtime`.
#[derive(Clone, Debug)]
pub struct LoadedBundle {
    /// Resolved `PlayTime` config directory (sibling `../PlayTime` if present, else `data_dir`).
    pub config_dir: PathBuf,
    /// Parsed `config.yml`.
    pub config: PlayTimeConfig,
    /// Parsed `messages.yml`.
    pub messages: MessagesConfig,
    /// Parsed reward definitions grouped by [`RewardType`].
    pub rewards: BTreeMap<RewardType, RewardCategoryFile>,
    /// Non-fatal warnings encountered while parsing YAML files.
    pub warnings: Vec<String>,
}

impl LoadedBundle {
    /// Resolves `../PlayTime` when running in Soulshale next to the migrated lab folder,
    /// falling back to `data_dir`.
    #[must_use]
    pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
        if let Some(parent) = data_dir.parent() {
            let sibling = parent.join("PlayTime");
            if sibling.is_dir() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Loads `config.yml`, `messages.yml`, and all 5 `rewards/*.yml` files from `dir`.
    pub fn load_from_dir(dir: &Path) -> Result<Self, PlayTimeError> {
        let mut warnings = Vec::new();

        let config_path = dir.join("config.yml");
        let config = if config_path.is_file() {
            match read_yaml_file(&config_path) {
                Ok(v) => PlayTimeConfig::from_yaml(&v),
                Err(e) => {
                    warnings.push(format!("{e}; using default config"));
                    PlayTimeConfig::default()
                }
            }
        } else {
            PlayTimeConfig::default()
        };

        let messages_path = dir.join("messages.yml");
        let messages = if messages_path.is_file() {
            match read_yaml_file(&messages_path) {
                Ok(v) => MessagesConfig::from_yaml(&v),
                Err(e) => {
                    warnings.push(format!("{e}; using default messages"));
                    MessagesConfig::default()
                }
            }
        } else {
            MessagesConfig::default()
        };

        let rewards_dir = dir.join("rewards");
        let mut rewards = BTreeMap::new();
        for rt in RewardType::ALL {
            let rpath = rewards_dir.join(rt.file_name());
            if rpath.is_file() {
                match read_yaml_file(&rpath) {
                    Ok(v) => {
                        rewards.insert(rt, RewardCategoryFile::from_yaml(rt, &v));
                    }
                    Err(e) => {
                        warnings.push(format!("{e}; skipping {} rewards", rt.as_str()));
                        rewards.insert(rt, RewardCategoryFile::default());
                    }
                }
            } else {
                rewards.insert(rt, RewardCategoryFile::default());
            }
        }

        Ok(Self {
            config_dir: dir.to_path_buf(),
            config,
            messages,
            rewards,
            warnings,
        })
    }

    /// Returns all dynamic permission nodes referenced by reward definitions.
    #[must_use]
    pub fn all_reward_permissions(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for cat in self.rewards.values() {
            for r in &cat.rewards {
                for perm in &r.permissions_required {
                    if !perm.is_empty() && !out.iter().any(|p| p.eq_ignore_ascii_case(perm)) {
                        out.push(perm.clone());
                    }
                }
            }
        }
        out
    }

    /// Looks up a specific reward definition by type and id.
    #[must_use]
    pub fn find_reward(&self, rt: RewardType, id: &str) -> Option<&RewardDef> {
        self.rewards
            .get(&rt)?
            .rewards
            .iter()
            .find(|r| r.id.eq_ignore_ascii_case(id))
    }

    /// Returns `true` if rewards are globally enabled and the specific type is enabled.
    #[must_use]
    pub fn is_reward_type_enabled(&self, rt: RewardType) -> bool {
        if !self.config.settings.rewards.enabled {
            return false;
        }
        let t = &self.config.settings.rewards.types;
        match rt {
            RewardType::Constant => t.constant,
            RewardType::Unique => t.unique,
            RewardType::Session => t.session,
            RewardType::Daily => t.daily,
            RewardType::Streaks => t.streaks,
        }
    }
}

/// Top-level `config.yml` representation.
#[derive(Clone, Debug)]
pub struct PlayTimeConfig {
    /// `settings:` section.
    pub settings: PlayTimeSettings,
    /// `placeholders:` section.
    pub placeholders_no_data: String,
    /// `storage.local-file.enabled`.
    pub local_storage_enabled: bool,
    /// `guis:` section.
    pub guis: GuisConfig,
}

impl Default for PlayTimeConfig {
    fn default() -> Self {
        Self {
            settings: PlayTimeSettings::default(),
            placeholders_no_data: String::from("---"),
            local_storage_enabled: true,
            guis: GuisConfig::default(),
        }
    }
}

impl PlayTimeConfig {
    /// Parses `config.yml` gracefully, falling back to sensible defaults for omitted fields.
    #[must_use]
    pub fn from_yaml(root: &Value) -> Self {
        let mut cfg = Self {
            settings: PlayTimeSettings::default(),
            placeholders_no_data: String::from("---"),
            local_storage_enabled: true,
            guis: GuisConfig::default(),
        };

        if let Some(s) = root.get("settings") {
            if let Some(v) = get_str(s, "Join-Date-Format") {
                cfg.settings.join_date_format = v;
            }
            if let Some(list) = get_str_list(s, "Time-Format-Units")
                && !list.is_empty()
            {
                cfg.settings.time_format_units = list;
            }
            if let Some(tf) = s.get("Time-Formats") {
                if let Some(v) = get_str(tf, "Day") {
                    cfg.settings.time_formats.day = v;
                }
                if let Some(v) = get_str(tf, "Hour") {
                    cfg.settings.time_formats.hour = v;
                }
                if let Some(v) = get_str(tf, "Minute") {
                    cfg.settings.time_formats.minute = v;
                }
                if let Some(v) = get_str(tf, "Second") {
                    cfg.settings.time_formats.second = v;
                }
            }
            if let Some(v) = get_str(s, "Time-Format-Separator") {
                cfg.settings.time_format_separator = v;
            }
            if let Some(v) = get_bool(s, "Time-Format-Hide-Zeros") {
                cfg.settings.time_format_hide_zeros = v;
            }
            if let Some(v) = get_bool(s, "Append-Formats-With-An-S") {
                cfg.settings.append_formats_with_an_s = v;
            }
            if let Some(afk) = s.get("AFK") {
                if let Some(v) = get_bool(afk, "Enabled") {
                    cfg.settings.afk.enabled = v;
                }
                if let Some(v) = get_u64(afk, "Threshold-Seconds") {
                    cfg.settings.afk.threshold_seconds = v;
                }
                if let Some(list) = get_str_list(afk, "AFK-Worlds") {
                    cfg.settings.afk.afk_worlds = list;
                }
            }
            if let Some(rc) = s.get("Rewards-Cleared")
                && let Some(v) = get_bool(rc, "Tell-Target-All-Their-PlayTime-Rewards-Were-Cleared")
            {
                cfg.settings.tell_target_rewards_cleared = v;
            }
            if let Some(rw) = s.get("Rewards") {
                if let Some(v) = get_bool(rw, "Enabled") {
                    cfg.settings.rewards.enabled = v;
                }
                if let Some(ac) = rw.get("Auto-Claim")
                    && let Some(v) = get_bool(ac, "Enabled")
                {
                    cfg.settings.rewards.auto_claim_enabled = v;
                }
                if let Some(types) = rw.get("Types") {
                    if let Some(v) = get_bool(types, "Constant") {
                        cfg.settings.rewards.types.constant = v;
                    }
                    if let Some(v) = get_bool(types, "Unique") {
                        cfg.settings.rewards.types.unique = v;
                    }
                    if let Some(v) = get_bool(types, "Daily") {
                        cfg.settings.rewards.types.daily = v;
                    }
                    if let Some(v) = get_bool(types, "Session") {
                        cfg.settings.rewards.types.session = v;
                    }
                    if let Some(v) = get_bool(types, "Streaks") {
                        cfg.settings.rewards.types.streaks = v;
                    }
                }
            }
            if let Some(v) = get_bool(s, "Use-existing-playtime") {
                cfg.settings.use_existing_playtime = v;
            }
        }

        if let Some(p) = root.get("placeholders")
            && let Some(v) = get_str(p, "no-data")
        {
            cfg.placeholders_no_data = v;
        }

        if let Some(st) = root.get("storage")
            && let Some(lf) = st.get("local-file")
            && let Some(v) = get_bool(lf, "enabled")
        {
            cfg.local_storage_enabled = v;
        }

        if let Some(g) = root.get("guis") {
            cfg.guis = GuisConfig::from_yaml(g);
        }

        cfg
    }
}

/// `settings:` block in `config.yml`.
#[derive(Clone, Debug)]
pub struct PlayTimeSettings {
    /// Java-style join date format (`dd-MM-yyyy`).
    pub join_date_format: String,
    /// Ordered unit names (`day`, `hour`, `minute`, `second`).
    pub time_format_units: Vec<String>,
    /// Unit suffixes (`d`, `h`, `m`, `s`).
    pub time_formats: TimeFormats,
    /// Separator between formatted units.
    pub time_format_separator: String,
    /// Hide units whose value is 0.
    pub time_format_hide_zeros: bool,
    /// Append trailing `s` when value != 1.
    pub append_formats_with_an_s: bool,
    /// AFK tracking configuration.
    pub afk: AfkSettings,
    /// Whether to notify target player when an admin clears their rewards.
    pub tell_target_rewards_cleared: bool,
    /// Reward master/auto-claim/type toggles.
    pub rewards: RewardsSettings,
    /// Use existing playtime base where possible.
    pub use_existing_playtime: bool,
}

impl Default for PlayTimeSettings {
    fn default() -> Self {
        Self {
            join_date_format: String::from("dd-MM-yyyy"),
            time_format_units: vec![
                String::from("day"),
                String::from("hour"),
                String::from("minute"),
                String::from("second"),
            ],
            time_formats: TimeFormats::default(),
            time_format_separator: String::from(" "),
            time_format_hide_zeros: true,
            append_formats_with_an_s: false,
            afk: AfkSettings::default(),
            tell_target_rewards_cleared: true,
            rewards: RewardsSettings::default(),
            use_existing_playtime: true,
        }
    }
}

/// Unit suffixes for duration formatting.
#[derive(Clone, Debug)]
pub struct TimeFormats {
    /// Day suffix.
    pub day: String,
    /// Hour suffix.
    pub hour: String,
    /// Minute suffix.
    pub minute: String,
    /// Second suffix.
    pub second: String,
}

impl Default for TimeFormats {
    fn default() -> Self {
        Self {
            day: String::from("d"),
            hour: String::from("h"),
            minute: String::from("m"),
            second: String::from("s"),
        }
    }
}

/// AFK detection settings.
#[derive(Clone, Debug)]
pub struct AfkSettings {
    /// Master toggle for AFK tracking.
    pub enabled: bool,
    /// Seconds of inactivity before a player is marked AFK.
    pub threshold_seconds: u64,
    /// Worlds where all time counts as AFK.
    pub afk_worlds: Vec<String>,
}

impl Default for AfkSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold_seconds: 300,
            afk_worlds: vec![String::from("afk"), String::from("afk_world")],
        }
    }
}

/// Reward master toggles.
#[derive(Clone, Debug)]
pub struct RewardsSettings {
    /// Master toggle.
    pub enabled: bool,
    /// Auto-claim toggle.
    pub auto_claim_enabled: bool,
    /// Per-type toggles.
    pub types: RewardTypesToggle,
}

impl Default for RewardsSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            auto_claim_enabled: true,
            types: RewardTypesToggle::default(),
        }
    }
}

/// Per-type reward toggles.
#[derive(Clone, Debug)]
pub struct RewardTypesToggle {
    /// `Constant`.
    pub constant: bool,
    /// `Unique`.
    pub unique: bool,
    /// `Daily`.
    pub daily: bool,
    /// `Session`.
    pub session: bool,
    /// `Streaks`.
    pub streaks: bool,
}

impl Default for RewardTypesToggle {
    fn default() -> Self {
        Self {
            constant: true,
            unique: true,
            daily: true,
            session: true,
            streaks: true,
        }
    }
}

/// Parsed `guis:` block from `config.yml`.
#[derive(Clone, Debug, Default)]
pub struct GuisConfig {
    /// `guis.Top`.
    pub top: TopGuiConfig,
    /// `guis.Rewards.Main`.
    pub rewards_main: RewardsMainGuiConfig,
    /// `guis.Rewards.TypeMenu`.
    pub rewards_type: RewardsTypeMenuConfig,
}

impl GuisConfig {
    fn from_yaml(v: &Value) -> Self {
        let mut out = Self::default();
        if let Some(top) = v.get("Top") {
            out.top = TopGuiConfig::from_yaml(top);
        }
        if let Some(rw) = v.get("Rewards") {
            if let Some(main) = rw.get("Main") {
                out.rewards_main = RewardsMainGuiConfig::from_yaml(main);
            }
            if let Some(tm) = rw.get("TypeMenu") {
                out.rewards_type = RewardsTypeMenuConfig::from_yaml(tm);
            }
        }
        out
    }
}

/// Decorative border configuration shared across GUIs.
#[derive(Clone, Debug)]
pub struct GuiBorderConfig {
    /// Enabled flag.
    pub enabled: bool,
    /// Item definition.
    pub item: GuiItemDef,
}

impl Default for GuiBorderConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            item: GuiItemDef {
                slot: 0,
                action: String::from("none"),
                reward_type: None,
                command: None,
                url: None,
                url_label: None,
                material: String::from("BLACK_STAINED_GLASS_PANE"),
                name: String::from("&r"),
                lore: Vec::new(),
                glow: false,
                custom_model_data: None,
                skull_owner: None,
            },
        }
    }
}

impl GuiBorderConfig {
    fn from_yaml(v: &Value) -> Self {
        let mut out = Self::default();
        if let Some(en) = get_bool(v, "Enabled") {
            out.enabled = en;
        }
        if let Some(item) = v.get("Item") {
            out.item = GuiItemDef::from_yaml(item, 0);
        }
        out
    }
}

/// Generic button/item entry inside `config.yml` GUIs.
#[derive(Clone, Debug)]
pub struct GuiItemDef {
    /// Slot index.
    pub slot: u32,
    /// Action (`open-type`, `run-command`, `player-command`, `open-url`, `close`, `none`).
    pub action: String,
    /// Target reward type for `open-type`.
    pub reward_type: Option<RewardType>,
    /// Command string for `run-command` / `player-command`.
    pub command: Option<String>,
    /// URL string for `open-url`.
    pub url: Option<String>,
    /// Display label for `open-url`.
    pub url_label: Option<String>,
    /// Bukkit material name.
    pub material: String,
    /// Display name.
    pub name: String,
    /// Lore lines.
    pub lore: Vec<String>,
    /// Enchantment glint toggle.
    pub glow: bool,
    /// Optional custom model data.
    pub custom_model_data: Option<i32>,
    /// Optional skull owner.
    pub skull_owner: Option<String>,
}

impl GuiItemDef {
    fn from_yaml(v: &Value, default_slot: u32) -> Self {
        Self {
            slot: get_u64(v, "slot")
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(default_slot),
            action: get_str(v, "action").unwrap_or_else(|| String::from("none")),
            reward_type: get_str(v, "type").and_then(|t| RewardType::parse(&t)),
            command: get_str(v, "command"),
            url: get_str(v, "url"),
            url_label: get_str(v, "url-label"),
            material: get_str(v, "material").unwrap_or_else(|| String::from("PAPER")),
            name: get_str(v, "name").unwrap_or_default(),
            lore: get_str_list(v, "lore").unwrap_or_default(),
            glow: get_bool(v, "glow").unwrap_or(false),
            custom_model_data: get_i64(v, "custom-model-data").and_then(|n| i32::try_from(n).ok()),
            skull_owner: v.get("skull").and_then(|s| get_str(s, "owner")),
        }
    }
}

/// `guis.Top` configuration.
#[derive(Clone, Debug)]
pub struct TopGuiConfig {
    /// GUI title.
    pub title: String,
    /// GUI title for range views (`topday` / `topmonth`).
    pub title_range: String,
    /// Maximum players displayed.
    pub display_count: usize,
    /// Player name format (`&b#%position% &7» &b%player%`).
    pub player_name_format: String,
    /// Player playtime lore format (`&7%playtime%`).
    pub player_time_format: String,
    /// Optional border.
    pub border: GuiBorderConfig,
    /// Named items (`close`, etc.).
    pub items: BTreeMap<String, GuiItemDef>,
    /// Extra buttons.
    pub extras: Vec<GuiItemDef>,
}

impl Default for TopGuiConfig {
    fn default() -> Self {
        Self {
            title: String::from("&fᴛᴏᴘ &bᴘʟᴀʏᴛɪᴍᴇꜱ"),
            title_range: String::from("&fᴛᴏᴘ &bᴘʟᴀʏᴛɪᴍᴇꜱ &7(%from% - %to%)"),
            display_count: 10,
            player_name_format: String::from("&b#%position% &7» &b%player%"),
            player_time_format: String::from("&7%playtime%"),
            border: GuiBorderConfig::default(),
            items: BTreeMap::new(),
            extras: Vec::new(),
        }
    }
}

impl TopGuiConfig {
    fn from_yaml(v: &Value) -> Self {
        let mut out = Self::default();
        if let Some(s) = get_str(v, "Title") {
            out.title = s;
        }
        if let Some(s) = get_str(v, "Title-Range") {
            out.title_range = s;
        }
        if let Some(n) = get_u64(v, "How-Many-Players-To-Display-In-The-GUI")
            && n > 0
        {
            out.display_count = usize::try_from(n).unwrap_or(10).min(45);
        }
        if let Some(s) = get_str(v, "Players-Name") {
            out.player_name_format = s;
        }
        if let Some(s) = get_str(v, "Players-Playtime") {
            out.player_time_format = s;
        }
        if let Some(b) = v.get("Border") {
            out.border = GuiBorderConfig::from_yaml(b);
        }
        if let Some(items) = v.get("Items").and_then(Value::as_mapping) {
            for (k, iv) in items {
                if let Some(key) = k.as_str() {
                    out.items.insert(key.to_owned(), GuiItemDef::from_yaml(iv, 26));
                }
            }
        }
        if let Some(extras) = v.get("Extras").and_then(Value::as_sequence) {
            for ev in extras {
                out.extras.push(GuiItemDef::from_yaml(ev, 0));
            }
        }
        out
    }
}

/// `guis.Rewards.Main` configuration.
#[derive(Clone, Debug)]
pub struct RewardsMainGuiConfig {
    /// GUI title.
    pub title: String,
    /// Slot count (multiple of 9, clamped 9..=54).
    pub size: u32,
    /// Border settings.
    pub border: GuiBorderConfig,
    /// Core category buttons.
    pub items: BTreeMap<String, GuiItemDef>,
    /// Extra buttons.
    pub extras: Vec<GuiItemDef>,
}

impl Default for RewardsMainGuiConfig {
    fn default() -> Self {
        Self {
            title: String::from("&bᴘʟᴀʏᴛɪᴍᴇ &fʀᴇᴡᴀʀᴅꜱ"),
            size: 27,
            border: GuiBorderConfig::default(),
            items: BTreeMap::new(),
            extras: Vec::new(),
        }
    }
}

impl RewardsMainGuiConfig {
    fn from_yaml(v: &Value) -> Self {
        let mut out = Self::default();
        if let Some(s) = get_str(v, "Title") {
            out.title = s;
        }
        if let Some(n) = get_u64(v, "Size") {
            let clamped = (n.clamp(9, 54) / 9) * 9;
            out.size = u32::try_from(clamped.max(9)).unwrap_or(27);
        }
        if let Some(b) = v.get("Border") {
            out.border = GuiBorderConfig::from_yaml(b);
        }
        if let Some(items) = v.get("Items").and_then(Value::as_mapping) {
            for (k, iv) in items {
                if let Some(key) = k.as_str() {
                    out.items.insert(key.to_owned(), GuiItemDef::from_yaml(iv, 10));
                }
            }
        }
        if let Some(extras) = v.get("Extras").and_then(Value::as_sequence) {
            for ev in extras {
                out.extras.push(GuiItemDef::from_yaml(ev, 0));
            }
        }
        out
    }
}

/// `guis.Rewards.TypeMenu` configuration.
#[derive(Clone, Debug)]
pub struct RewardsTypeMenuConfig {
    /// Slot count (multiple of 9).
    pub size: u32,
    /// Title format containing `%type%`.
    pub title_format: String,
    /// Human-readable category names.
    pub type_names: HashMap<RewardType, String>,
    /// Prev button.
    pub prev: GuiItemDef,
    /// Next button.
    pub next: GuiItemDef,
    /// Back button.
    pub back: GuiItemDef,
    /// Refresh button.
    pub refresh: GuiItemDef,
    /// Status labels.
    pub status_claimed: String,
    /// Status label when eligible & auto-claim is enabled.
    pub status_eligible_auto: String,
    /// Status label when eligible & manual claim is required.
    pub status_eligible_click: String,
    /// Status label when not yet eligible.
    pub status_not_eligible: String,
}

impl Default for RewardsTypeMenuConfig {
    fn default() -> Self {
        let mut type_names = HashMap::new();
        type_names.insert(RewardType::Constant, String::from("Constant"));
        type_names.insert(RewardType::Unique, String::from("Unique"));
        type_names.insert(RewardType::Session, String::from("Session"));
        type_names.insert(RewardType::Daily, String::from("Daily"));
        type_names.insert(RewardType::Streaks, String::from("Streaks"));
        Self {
            size: 54,
            title_format: String::from("&b%type% &fʀᴇᴡᴀʀᴅꜱ"),
            type_names,
            prev: GuiItemDef {
                slot: 45,
                action: String::from("prev"),
                reward_type: None,
                command: None,
                url: None,
                url_label: None,
                material: String::from("ARROW"),
                name: String::from("&c« &fPrevious"),
                lore: Vec::new(),
                glow: false,
                custom_model_data: None,
                skull_owner: None,
            },
            next: GuiItemDef {
                slot: 53,
                action: String::from("next"),
                reward_type: None,
                command: None,
                url: None,
                url_label: None,
                material: String::from("ARROW"),
                name: String::from("&fNext &a»"),
                lore: Vec::new(),
                glow: false,
                custom_model_data: None,
                skull_owner: None,
            },
            back: GuiItemDef {
                slot: 49,
                action: String::from("back"),
                reward_type: None,
                command: None,
                url: None,
                url_label: None,
                material: String::from("BARRIER"),
                name: String::from("&cBack"),
                lore: Vec::new(),
                glow: false,
                custom_model_data: None,
                skull_owner: None,
            },
            refresh: GuiItemDef {
                slot: 46,
                action: String::from("refresh"),
                reward_type: None,
                command: None,
                url: None,
                url_label: None,
                material: String::from("SUNFLOWER"),
                name: String::from("&bRefresh"),
                lore: vec![String::from("&7Click to refresh this page")],
                glow: false,
                custom_model_data: None,
                skull_owner: None,
            },
            status_claimed: String::from("&a✔ &7Claimed"),
            status_eligible_auto: String::from("&b⏵ &7Auto-claim enabled"),
            status_eligible_click: String::from("&e⏵ Click to claim"),
            status_not_eligible: String::from("&7Not yet eligible"),
        }
    }
}

impl RewardsTypeMenuConfig {
    fn from_yaml(v: &Value) -> Self {
        let mut out = Self::default();
        if let Some(n) = get_u64(v, "Size") {
            let clamped = (n.clamp(9, 54) / 9) * 9;
            out.size = u32::try_from(clamped.max(9)).unwrap_or(54);
        }
        if let Some(s) = get_str(v, "Title-Format") {
            out.title_format = s;
        }
        if let Some(tn) = v.get("Type-Names").and_then(Value::as_mapping) {
            for (k, val) in tn {
                if let (Some(ks), Some(vs)) = (k.as_str(), val.as_str())
                    && let Some(rt) = RewardType::parse(ks)
                {
                    out.type_names.insert(rt, vs.to_owned());
                }
            }
        }
        if let Some(ctrl) = v.get("Controls") {
            if let Some(p) = ctrl.get("Prev") {
                out.prev = GuiItemDef::from_yaml(p, 45);
            }
            if let Some(n) = ctrl.get("Next") {
                out.next = GuiItemDef::from_yaml(n, 53);
            }
            if let Some(b) = ctrl.get("Back") {
                out.back = GuiItemDef::from_yaml(b, 49);
            }
            if let Some(r) = ctrl.get("Refresh") {
                out.refresh = GuiItemDef::from_yaml(r, 46);
            }
        }
        if let Some(st) = v.get("Status") {
            if let Some(s) = get_str(st, "Claimed") {
                out.status_claimed = s;
            }
            if let Some(s) = get_str(st, "Eligible-Auto") {
                out.status_eligible_auto = s;
            }
            if let Some(s) = get_str(st, "Eligible-Click") {
                out.status_eligible_click = s;
            }
            if let Some(s) = get_str(st, "Not-Eligible") {
                out.status_not_eligible = s;
            }
        }
        out
    }

    /// Returns the display name for `rt`.
    #[must_use]
    pub fn type_name(&self, rt: RewardType) -> String {
        self.type_names
            .get(&rt)
            .cloned()
            .unwrap_or_else(|| rt.as_str().to_owned())
    }
}

/// Complete `messages.yml` structure with 100% parity with `PlayTime v3.4.1`.
#[derive(Clone, Debug)]
pub struct MessagesConfig {
    /// Global `%prefix%`.
    pub prefix: String,
    /// `messages.playtime.self`.
    pub playtime_self: Vec<String>,
    /// `messages.playtime.other`.
    pub playtime_other: Vec<String>,
    /// `messages.playtime.not-found`.
    pub playtime_not_found: Vec<String>,
    /// `messages.resetplaytime-usage`.
    pub resetplaytime_usage: String,
    /// `messages.resetplaytime-success`.
    pub resetplaytime_success: String,
    /// `messages.resetplaytime-target`.
    pub resetplaytime_target: String,
    /// `messages.reloaded`.
    pub reloaded: String,
    /// `messages.top-header`.
    pub top_header: String,
    /// `messages.no-permission`.
    pub no_permission: String,
    /// `messages.player-only`.
    pub player_only: String,
    /// `messages.invalid-player`.
    pub invalid_player: String,
    /// `messages.invalid-usage`.
    pub invalid_usage: String,
    /// `messages.rewards-were-cleared`.
    pub rewards_were_cleared: String,
    /// `messages.cleared-players-rewards`.
    pub cleared_players_rewards: String,
    /// `messages.player-not-on-the-confirm-list`.
    pub player_not_on_confirm_list: String,
    /// `messages.constant-rewards-cant-be-cleared`.
    pub constant_rewards_cant_be_cleared: String,
    /// `messages.daily-rewards-were-cleared`.
    pub daily_rewards_were_cleared: String,
    /// `messages.streaks-were-cleared`.
    pub streaks_were_cleared: String,
    /// `messages.session-rewards-were-cleared`.
    pub session_rewards_were_cleared: String,
    /// `messages.unique-rewards-were-cleared`.
    pub unique_rewards_were_cleared: String,
    /// `messages.invalid-reward-type`.
    pub invalid_reward_type: String,
    /// `messages.players-data-already-in-confirm-list`.
    pub player_already_in_confirm_list: String,
    /// `messages.rewards-disabled`.
    pub rewards_disabled: String,
    /// `messages.player-offline`.
    pub player_offline: String,
    /// `messages.hover-message.message-in-chat`.
    pub confirm_chat_message: String,
    /// `messages.clear-rewards-breakdown`.
    pub clear_rewards_breakdown: Vec<String>,
    /// `messages.help`.
    pub help: Vec<String>,
}

impl Default for MessagesConfig {
    fn default() -> Self {
        Self {
            prefix: String::from("&bᴘʟᴀʏᴛɪᴍᴇ &e♦ &f"),
            playtime_self: vec![
                String::from("%prefix%&fYou've played for &b%playtime%&f."),
                String::from("%prefix%&fActive Time: &a%active-playtime% &7(Non-AFK)"),
                String::from("%prefix%&fAFK Time: &c%afk-time%"),
                String::from("%prefix%&fTimes Joined: &b%joins%"),
                String::from("%prefix%&fFirst Joined: &b%date-joined%"),
            ],
            playtime_other: vec![
                String::from("%prefix%&b%player% &fhas played for &b%playtime%&f."),
                String::from("%prefix%&b%player% &fjoined &b%joins% &ftimes."),
                String::from("%prefix%&b%player% &ffirst joined on &b%date-joined%&f."),
            ],
            playtime_not_found: vec![String::from(
                "%prefix%&cNo &fplaytime data found for &b%target%&f.",
            )],
            resetplaytime_usage: String::from("&fUsage&7: &e/playtime resetplaytime (player)"),
            resetplaytime_success: String::from("&cReset &fplaytime for &b%player%&f."),
            resetplaytime_target: String::from(
                "&fYour playtime has been &creset &fby an &4Admin&f.",
            ),
            reloaded: String::from("%prefix%&aConfiguration reloaded."),
            top_header: String::from("%prefix%Opening top playtimes..."),
            no_permission: String::from("%prefix%&cYou do not have permission to do that."),
            player_only: String::from("%prefix%&cOnly players can run this command."),
            invalid_player: String::from("%prefix%&cPlayer not found."),
            invalid_usage: String::from("%prefix%&cInvalid usage."),
            rewards_were_cleared: String::from(
                "%prefix%Your playtime reward data has been &creset&f.",
            ),
            cleared_players_rewards: String::from(
                "%prefix%All reward data for &b%player% &fhas been &ccleared&f.",
            ),
            player_not_on_confirm_list: String::from(
                "%prefix%That players' PlayTime rewards aren't pending clear. &7(&e/pt clearrewards %player%&7)",
            ),
            constant_rewards_cant_be_cleared: String::from(
                "%prefix%&bConstant &frewards can't be reset. The rewards are intended to always be able to be redone.",
            ),
            daily_rewards_were_cleared: String::from(
                "%prefix%&eDaily &frewards were &ccleared &ffor &b%player%&f.",
            ),
            streaks_were_cleared: String::from(
                "%prefix%&cStreak &frewards were &ccleared &ffor &b%player%&f.",
            ),
            session_rewards_were_cleared: String::from(
                "%prefix%&6Session &frewards were &ccleared &ffor &b%player%&f.",
            ),
            unique_rewards_were_cleared: String::from(
                "%prefix%&aUnique &frewards were &ccleared &ffor &b%player%&f.",
            ),
            invalid_reward_type: String::from(
                "%prefix%&cInvalid &freward type. Use: &aunique&f, &edaily&f, &6session&f, &bconstant&f, &cstreaks",
            ),
            player_already_in_confirm_list: String::from(
                "%prefix%The reward data for &b%player% &fis already pending confirmation. &7(&e/pt clearrewards %player% confirm&7)",
            ),
            rewards_disabled: String::from("%prefix%Rewards are &cdisabled&f."),
            player_offline: String::from("%prefix%&b%player% &fis currently &coffline&f."),
            confirm_chat_message: String::from(
                "%prefix%You need to confirm clearing &lALL &fof &b%player%s' &freward data. &7(&a&lClick to confirm&7)",
            ),
            clear_rewards_breakdown: vec![
                String::from("%prefix%Usage: &e/pt clearrewards (player) [reward-type]"),
                String::from("                     &7(required) [optional]"),
                String::from("&f"),
                String::from(
                    "&fValid reward types: &aunique&f, &edaily&f, &6session&f, &bconstant&f, & &cstreaks",
                ),
            ],
            help: vec![
                String::from("%prefix%&e/playtime &7- &fView your playtime."),
                String::from("%prefix%&e/playtime (player) &7- &fView another player's playtime."),
                String::from(
                    "%prefix%&e/playtime rewards &7- &fView rewards for playtime milestones.",
                ),
                String::from("%prefix%&e/playtime streaks &7- &fView your daily streak progress."),
                String::from(
                    "%prefix%&e/playtime clearrewards (player) [reward-type] &7- &fClear all or a specified type of reward data for a player.",
                ),
                String::from(
                    "%prefix%&e/playtime resetplaytime (player) &7- &fReset a player's total playtime.",
                ),
                String::from("%prefix%&e/playtime top &7- &fView top playtimes (overall)."),
                String::from(
                    "%prefix%&e/playtime topday (yyyy-MM-dd) [amount] &7- &fView top playtimes for a specific day.",
                ),
                String::from(
                    "%prefix%&e/playtime topmonth (yyyy-MM) [amount] &7- &fView top playtimes for a specific month.",
                ),
                String::from("%prefix%&e/playtime reload &7- &fReload plugin configuration."),
            ],
        }
    }
}

impl MessagesConfig {
    /// Parses `messages.yml`.
    #[must_use]
    pub fn from_yaml(root: &Value) -> Self {
        let mut out = Self::default();
        if let Some(p) = get_str(root, "prefix") {
            out.prefix = p;
        }
        let Some(m) = root.get("messages") else {
            return out;
        };
        if let Some(pt) = m.get("playtime") {
            if let Some(l) = get_str_list(pt, "self") {
                out.playtime_self = l;
            }
            if let Some(l) = get_str_list(pt, "other") {
                out.playtime_other = l;
            }
            if let Some(l) = get_str_list(pt, "not-found") {
                out.playtime_not_found = l;
            }
        }
        if let Some(v) = get_str(m, "resetplaytime-usage") {
            out.resetplaytime_usage = v;
        }
        if let Some(v) = get_str(m, "resetplaytime-success") {
            out.resetplaytime_success = v;
        }
        if let Some(v) = get_str(m, "resetplaytime-target") {
            out.resetplaytime_target = v;
        }
        if let Some(v) = get_str(m, "reloaded") {
            out.reloaded = v;
        }
        if let Some(v) = get_str(m, "top-header") {
            out.top_header = v;
        }
        if let Some(v) = get_str(m, "no-permission") {
            out.no_permission = v;
        }
        if let Some(v) = get_str(m, "player-only") {
            out.player_only = v;
        }
        if let Some(v) = get_str(m, "invalid-player") {
            out.invalid_player = v;
        }
        if let Some(v) = get_str(m, "invalid-usage") {
            out.invalid_usage = v;
        }
        if let Some(v) = get_str(m, "rewards-were-cleared") {
            out.rewards_were_cleared = v;
        }
        if let Some(v) = get_str(m, "cleared-players-rewards") {
            out.cleared_players_rewards = v;
        }
        if let Some(v) = get_str(m, "player-not-on-the-confirm-list") {
            out.player_not_on_confirm_list = v;
        }
        if let Some(v) = get_str(m, "constant-rewards-cant-be-cleared") {
            out.constant_rewards_cant_be_cleared = v;
        }
        if let Some(v) = get_str(m, "daily-rewards-were-cleared") {
            out.daily_rewards_were_cleared = v;
        }
        if let Some(v) = get_str(m, "streaks-were-cleared") {
            out.streaks_were_cleared = v;
        }
        if let Some(v) = get_str(m, "session-rewards-were-cleared") {
            out.session_rewards_were_cleared = v;
        }
        if let Some(v) = get_str(m, "unique-rewards-were-cleared") {
            out.unique_rewards_were_cleared = v;
        }
        if let Some(v) = get_str(m, "invalid-reward-type") {
            out.invalid_reward_type = v;
        }
        if let Some(v) = get_str(m, "players-data-already-in-confirm-list") {
            out.player_already_in_confirm_list = v;
        }
        if let Some(v) = get_str(m, "rewards-disabled") {
            out.rewards_disabled = v;
        }
        if let Some(v) = get_str(m, "player-offline") {
            out.player_offline = v;
        }
        if let Some(hm) = m.get("hover-message")
            && let Some(v) = get_str(hm, "message-in-chat")
        {
            out.confirm_chat_message = v;
        }
        if let Some(l) = get_str_list(m, "clear-rewards-breakdown") {
            out.clear_rewards_breakdown = l;
        }
        if let Some(l) = get_str_list(m, "help") {
            out.help = l;
        }
        out
    }

    /// Replaces `%prefix%` and additional template variables in a message line.
    #[must_use]
    pub fn render(&self, template: &str, vars: &[(&str, &str)]) -> String {
        let mut out = template.replace("%prefix%", &self.prefix);
        for &(k, v) in vars {
            out = out.replace(k, v);
        }
        out
    }
}

/// Parsed `rewards/<type>.yml` file.
#[derive(Clone, Debug, Default)]
pub struct RewardCategoryFile {
    /// Reward entries in declaration order.
    pub rewards: Vec<RewardDef>,
    /// Decorative/custom `menu-items:`.
    pub menu_items: Vec<GuiItemDef>,
}

impl RewardCategoryFile {
    /// Parses a reward category YAML file.
    #[must_use]
    pub fn from_yaml(rt: RewardType, root: &Value) -> Self {
        let mut rewards = Vec::new();
        let section_key = rt.as_str();
        if let Some(map) = root.get(section_key).and_then(Value::as_mapping) {
            for (k, v) in map {
                if let Some(id) = k.as_str() {
                    rewards.push(RewardDef::from_yaml(rt, id, v));
                }
            }
        }

        let mut menu_items = Vec::new();
        if let Some(map) = root.get("menu-items").and_then(Value::as_mapping) {
            for (_k, v) in map {
                menu_items.push(GuiItemDef::from_yaml(v, 53));
            }
        }

        Self {
            rewards,
            menu_items,
        }
    }
}

/// Achieved-state icon override for a reward item.
#[derive(Clone, Debug)]
pub struct RewardIconOverride {
    /// Material name.
    pub material: String,
    /// Display name template.
    pub name: String,
    /// Lore line templates.
    pub lore: Vec<String>,
}

/// Single reward definition parsed from `rewards/{constant,daily,session,streaks,unique}.yml`.
#[derive(Clone, Debug)]
pub struct RewardDef {
    /// Reward category.
    pub reward_type: RewardType,
    /// Unique id within the category (e.g. `two_hours`, `stay_30m`, `example1`).
    pub id: String,
    /// GUI page (0-indexed).
    pub page: usize,
    /// GUI slot index (0-44).
    pub slot: u32,
    /// Material name.
    pub material: String,
    /// Display name template.
    pub name: String,
    /// Lore line templates.
    pub lore: Vec<String>,
    /// Achieved icon override (optional).
    pub achieved: Option<RewardIconOverride>,
    /// Required playtime seconds (used by `Constant` / `Daily` via `interval`, `Unique` / `Session` via `at`).
    pub required_seconds: u64,
    /// Required minutes per day (used by `Streaks` via `Duration`).
    pub streak_duration_minutes: u64,
    /// Required consecutive days (used by `Streaks` via `Days`).
    pub streak_days: u64,
    /// Whether streak resets upon claim (`Reset-On-Claim`).
    pub reset_on_claim: bool,
    /// Console commands executed when granted/claimed.
    pub commands: Vec<String>,
    /// Chat message sent to player when granted/claimed.
    pub message: Option<String>,
    /// Short human-readable interval description (`gui-interval`).
    pub gui_interval: String,
    /// Short reward description (`reward-desc`).
    pub reward_desc: String,
    /// Required permission nodes (empty = everyone eligible).
    pub permissions_required: Vec<String>,
}

impl RewardDef {
    fn from_yaml(rt: RewardType, id: &str, v: &Value) -> Self {
        let required_seconds = match rt {
            RewardType::Constant | RewardType::Daily => {
                get_u64(v, "interval").or_else(|| get_u64(v, "at")).unwrap_or(0)
            }
            RewardType::Unique | RewardType::Session => {
                get_u64(v, "at").or_else(|| get_u64(v, "interval")).unwrap_or(0)
            }
            RewardType::Streaks => 0,
        };

        let achieved = v.get("achieved").map(|a| RewardIconOverride {
            material: get_str(a, "material").unwrap_or_else(|| String::from("LIME_WOOL")),
            name: get_str(a, "name").unwrap_or_default(),
            lore: get_str_list(a, "lore").unwrap_or_default(),
        });

        Self {
            reward_type: rt,
            id: id.to_owned(),
            page: get_u64(v, "page")
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(0),
            slot: get_u64(v, "slot")
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0),
            material: get_str(v, "material").unwrap_or_else(|| String::from("DIAMOND")),
            name: get_str(v, "name").unwrap_or_else(|| id.to_owned()),
            lore: get_str_list(v, "lore").unwrap_or_default(),
            achieved,
            required_seconds,
            streak_duration_minutes: get_u64(v, "Duration").unwrap_or(0),
            streak_days: get_u64(v, "Days").unwrap_or(0),
            reset_on_claim: get_bool(v, "Reset-On-Claim").unwrap_or(true),
            commands: get_str_list(v, "commands").unwrap_or_default(),
            message: get_str(v, "message"),
            gui_interval: get_str(v, "gui-interval").unwrap_or_default(),
            reward_desc: get_str(v, "reward-desc").unwrap_or_default(),
            permissions_required: get_str_list(v, "permissions-required").unwrap_or_default(),
        }
    }
}

fn read_yaml_file(path: &Path) -> Result<Value, PlayTimeError> {
    let raw = fs::read_to_string(path).map_err(|source| PlayTimeError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if raw.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_yaml::from_str(&raw).map_err(|source| PlayTimeError::Yaml {
        path: path.to_path_buf(),
        source,
    })
}

fn get_str(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(|x| match x {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    })
}

fn get_u64(v: &Value, key: &str) -> Option<u64> {
    v.get(key).and_then(|x| match x {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    })
}

fn get_i64(v: &Value, key: &str) -> Option<i64> {
    v.get(key).and_then(|x| match x {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    })
}

fn get_bool(v: &Value, key: &str) -> Option<bool> {
    v.get(key).and_then(|x| match x {
        Value::Bool(b) => Some(*b),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "1" => Some(true),
            "false" | "no" | "0" => Some(false),
            _ => None,
        },
        _ => None,
    })
}

fn get_str_list(v: &Value, key: &str) -> Option<Vec<String>> {
    v.get(key).and_then(Value::as_sequence).map(|seq| {
        seq.iter()
            .filter_map(|item| match item {
                Value::String(s) => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                Value::Bool(b) => Some(b.to_string()),
                _ => None,
            })
            .collect()
    })
}
