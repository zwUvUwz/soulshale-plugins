//! Configuration, localization, currency, hooks, input prompts, and 9 GUI YAML templates.
//!
//! Directly reads sibling `../AxPlayerWarps/` YAML files without edits, falling back to
//! `data_dir()` and sensible AxPlayerWarps defaults when files are missing.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local, TimeZone};
use serde::Deserialize;
use serde_yaml::Value as YamlValue;
use soulshale_plugin::Text;

use super::error::PwResult;
use super::model::{
    AccessMode, NameValidationError, SortDirection, SortKey, SortMode, WarpStats, WarpView,
    matches_wildcard_pattern,
};

/// Resolved configuration bundle loaded from `AxPlayerWarps` or `playerwarps` directory.
#[derive(Clone, Debug)]
pub struct PluginConfigBundle {
    /// Directory from which YAML files were loaded.
    pub config_dir: PathBuf,
    /// Main `config.yml`.
    pub config: MainConfig,
    /// `currencies.yml`.
    pub currencies: CurrenciesConfig,
    /// `hooks.yml`.
    pub hooks: HooksConfig,
    /// `input.yml`.
    pub input: InputConfig,
    /// `lang.yml`.
    pub lang: LangConfig,
    /// All 9 GUI templates from `guis/*.yml`.
    pub guis: GuiTemplates,
    /// Non-fatal load warnings.
    pub warnings: Vec<String>,
}

impl PluginConfigBundle {
    /// Resolves the active configuration directory: prefers sibling `../AxPlayerWarps/` if
    /// `config.yml` exists there, otherwise falls back to `data_dir`.
    #[must_use]
    pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
        if let Some(parent) = data_dir.parent() {
            let sibling = parent.join("AxPlayerWarps");
            if sibling.join("config.yml").is_file() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Loads all YAML configuration files from `dir` (missing files fall back to defaults).
    pub fn load_from_dir(dir: &Path) -> PwResult<Self> {
        let mut warnings = Vec::new();

        let config = load_optional_yaml_or_default(
            &dir.join("config.yml"),
            parse_main_config,
            MainConfig::default,
            &mut warnings,
        )?;
        let currencies = load_optional_yaml_or_default(
            &dir.join("currencies.yml"),
            parse_currencies_config,
            CurrenciesConfig::default,
            &mut warnings,
        )?;
        let hooks = load_optional_yaml_or_default(
            &dir.join("hooks.yml"),
            parse_hooks_config,
            HooksConfig::default,
            &mut warnings,
        )?;
        let input = load_optional_yaml_or_default(
            &dir.join("input.yml"),
            parse_input_config,
            InputConfig::default,
            &mut warnings,
        )?;
        let lang = load_optional_yaml_or_default(
            &dir.join("lang.yml"),
            parse_lang_config,
            LangConfig::default,
            &mut warnings,
        )?;
        let guis = GuiTemplates::load_from_dir(&dir.join("guis"), &mut warnings)?;

        Ok(Self {
            config_dir: dir.to_path_buf(),
            config,
            currencies,
            hooks,
            input,
            lang,
            guis,
            warnings,
        })
    }

    /// Formats a lang message with the configured prefix prepended.
    #[must_use]
    pub fn prefixed(&self, msg: &str) -> Text {
        format_text(&format!("{}{}", self.config.prefix, msg))
    }

    /// Returns the display name of a category id (or `placeholders.no-category` if unset).
    #[must_use]
    pub fn category_display_name(&self, category_id: &str) -> String {
        if category_id.is_empty() {
            return self.lang.placeholders.no_category.clone();
        }
        self.config
            .categories
            .iter()
            .find(|c| c.id.eq_ignore_ascii_case(category_id))
            .map_or_else(|| category_id.to_owned(), |c| c.name.clone())
    }

    /// Returns the localized display string for an [`AccessMode`].
    #[must_use]
    pub fn access_display(&self, mode: AccessMode) -> &str {
        match mode {
            AccessMode::Public => &self.lang.access.public,
            AccessMode::Whitelisted => &self.lang.access.whitelisted,
            AccessMode::Private => &self.lang.access.private,
        }
    }

    /// Formats a price using `currencies.yml` or `lang.placeholders.free`.
    #[must_use]
    pub fn format_price(&self, price: f64, currency: &str) -> String {
        if price <= 0.0 {
            return self.lang.placeholders.free.clone();
        }
        let price_str = format_number_clean(price);
        let template = self.currencies.format_template(currency);
        template.replace("%price%", &price_str)
    }

    /// Formats a timestamp (Unix seconds) using `config.date_format`.
    #[must_use]
    pub fn format_timestamp(&self, epoch_secs: i64) -> String {
        let strftime = java_date_format_to_strftime(&self.config.date_format);
        match Local.timestamp_opt(epoch_secs, 0).single() {
            Some(dt) => dt.format(&strftime).to_string(),
            None => DateTime::from_timestamp(epoch_secs, 0)
                .map(|dt| dt.format(&strftime).to_string())
                .unwrap_or_else(|| epoch_secs.to_string()),
        }
    }

    /// Builds a 5-star visual rating bar using `lang.placeholders.star`.
    #[must_use]
    pub fn format_rating_stars(&self, avg: f64, count: u32) -> String {
        if count == 0 {
            return self.lang.placeholders.no_rating.clone();
        }
        let filled = avg.round().clamp(0.0, 5.0) as usize;
        let mut out = String::new();
        for i in 0..5 {
            if i < filled {
                out.push_str(&self.lang.placeholders.star.bright);
            } else {
                out.push_str(&self.lang.placeholders.star.dark);
            }
        }
        out
    }

    /// Replaces standard warp placeholders inside `template` for a given [`WarpView`].
    #[must_use]
    pub fn apply_warp_placeholders(
        &self,
        template: &str,
        view: &WarpView,
        given_rating: Option<u8>,
    ) -> String {
        let w = &view.warp;
        let st = &view.stats;
        let desc = if w.description.trim().is_empty() {
            self.config.warp_description.default.clone()
        } else {
            w.description.replace('\n', " ")
        };
        let cat = self.category_display_name(&w.category);
        let price = self.format_price(w.teleport_price, &w.currency);
        let currency_label = if w.currency.is_empty() {
            self.currencies.default_currency_name()
        } else {
            w.currency.clone()
        };
        let price_full = if w.teleport_price <= 0.0 {
            format!("{} ({currency_label})", self.lang.placeholders.free)
        } else {
            format!("{price} ({currency_label})")
        };
        let earned_money = if w.earned <= 0.0 {
            self.currencies
                .format_template(&w.currency)
                .replace("%price%", "0")
        } else {
            self.format_price(w.earned, &w.currency)
        };
        let stars = self.format_rating_stars(st.rating_avg, st.rating_count);
        let rating_dec = if st.rating_count == 0 {
            String::new()
        } else {
            format!("({:.1})", st.rating_avg)
        };
        let (given_stars, given_dec) = match given_rating {
            Some(r) => (
                self.format_rating_stars(f64::from(r), 1),
                format!("({r}.0)"),
            ),
            None => (self.lang.placeholders.no_rating.clone(), String::new()),
        };
        let icon_name = if w.icon.is_empty() {
            self.config.default_material.clone()
        } else {
            w.icon.clone()
        };

        template
            .replace("%name%", &w.name)
            .replace("%warp%", &w.name)
            .replace("%owner%", &w.owner_name)
            .replace("%description%", &desc)
            .replace("%created%", &self.format_timestamp(w.created_at))
            .replace("%world%", &w.world)
            .replace("%x%", &format!("{:.0}", w.x))
            .replace("%y%", &format!("{:.0}", w.y))
            .replace("%z%", &format!("{:.0}", w.z))
            .replace("%category%", &cat)
            .replace("%visitors_unique%", &w.visits.to_string())
            .replace("%visits%", &w.visits.to_string())
            .replace("%rating_stars%", &stars)
            .replace("%rating_decimal%", &rating_dec)
            .replace("%rating_count%", &st.rating_count.to_string())
            .replace("%given_rating_stars%", &given_stars)
            .replace("%given_rating_decimal%", &given_dec)
            .replace("%favorites%", &st.favorite_count.to_string())
            .replace("%price-full%", &price_full)
            .replace("%price%", &price)
            .replace("%access%", self.access_display(w.access_mode))
            .replace("%icon%", &icon_name)
            .replace("%whitelisted%", &st.whitelist_count.to_string())
            .replace("%blacklisted%", &st.blacklist_count.to_string())
            .replace("%earned_money%", &earned_money)
    }

    /// Expands multiline warp lore so `%description%` turns into multiple lore lines cleanly.
    #[must_use]
    pub fn expand_warp_lore(
        &self,
        lore_template: &[String],
        view: &WarpView,
        given_rating: Option<u8>,
    ) -> Vec<String> {
        let mut out = Vec::with_capacity(lore_template.len() + 3);
        let desc_lines: Vec<String> = if view.warp.description.trim().is_empty() {
            vec![self.config.warp_description.default.clone()]
        } else {
            view.warp
                .description
                .lines()
                .map(str::to_owned)
                .collect()
        };
        for line in lore_template {
            if line.contains("%description%") {
                for dline in &desc_lines {
                    let expanded = line.replace("%description%", dline);
                    out.push(self.apply_warp_placeholders(&expanded, view, given_rating));
                }
            } else {
                out.push(self.apply_warp_placeholders(line, view, given_rating));
            }
        }
        out
    }
}

fn load_optional_yaml_or_default<T>(
    path: &Path,
    parse: fn(&str) -> PwResult<T>,
    default_fn: fn() -> T,
    warnings: &mut Vec<String>,
) -> PwResult<T> {
    if !path.is_file() {
        return Ok(default_fn());
    }
    let raw = std::fs::read_to_string(path)?;
    match parse(&raw) {
        Ok(parsed) => Ok(parsed),
        Err(e) => {
            warnings.push(format!("failed to parse {}: {e}", path.display()));
            Err(e)
        }
    }
}

// ============================================================================
// Main `config.yml`
// ============================================================================

/// Parsed `config.yml`.
#[derive(Clone, Debug)]
pub struct MainConfig {
    /// Chat prefix.
    pub prefix: String,
    /// Main command aliases.
    pub main_command_aliases: Vec<String>,
    /// Admin command aliases.
    pub admin_command_aliases: Vec<String>,
    /// Cooldown between GUI refreshes in milliseconds.
    pub gui_refresh_cooldown_ms: u64,
    /// Warp creation cost config.
    pub warp_creation_cost: CreationCostConfig,
    /// Naming validation rules.
    pub warp_naming: NamingConfig,
    /// Blacklisted worlds (wildcard patterns).
    pub disallowed_worlds: Vec<String>,
    /// Default warp icon material.
    pub default_material: String,
    /// Whether to inspect destination blocks for safety.
    pub check_unsafe_warps: bool,
    /// Confirmation timeout window in milliseconds.
    pub confirmation_ms: u64,
    /// Warmup teleport delay in seconds.
    pub teleport_delay_seconds: u64,
    /// Description limits & default text.
    pub warp_description: DescriptionConfig,
    /// Default GUI opened by bare `/pw` (`categories` or `warps`).
    pub default_gui: String,
    /// Console commands executed after teleport.
    pub teleport_commands: Vec<String>,
    /// Ordered categories defined in `config.yml`.
    pub categories: Vec<CategoryConfig>,
    /// Enabled sort modes in presentation order.
    pub sort_modes: Vec<SortMode>,
    /// Default sort mode index into `sort_modes`.
    pub default_sort_index: usize,
    /// Default warp limit when player has no `axplayerwarps.warps.<n>` permission.
    pub default_warp_limit: u32,
    /// Java SimpleDateFormat string.
    pub date_format: String,
    /// Timer format selector (1, 2, or 3).
    pub timer_format: u8,
    /// Debug logging flag.
    pub debug: bool,
}

impl Default for MainConfig {
    fn default() -> Self {
        Self {
            prefix: "<gradient:#33EEBB:#3388BB><b>AxPlayerWarps</b></gradient> &7» ".to_owned(),
            main_command_aliases: vec![
                "axplayerwarps".to_owned(),
                "axpw".to_owned(),
                "pw".to_owned(),
                "playerwarps".to_owned(),
                "playerwarp".to_owned(),
                "pwarp".to_owned(),
                "pwarps".to_owned(),
            ],
            admin_command_aliases: vec![
                "axplayerwarpsadmin".to_owned(),
                "axpwadmin".to_owned(),
                "pwadmin".to_owned(),
                "playerwarpsadmin".to_owned(),
                "playerwarpadmin".to_owned(),
                "pwarpadmin".to_owned(),
                "pwarpsadmin".to_owned(),
            ],
            gui_refresh_cooldown_ms: 100,
            warp_creation_cost: CreationCostConfig::default(),
            warp_naming: NamingConfig::default(),
            disallowed_worlds: vec!["blacklisted_world_name".to_owned()],
            default_material: "PLAYER_HEAD".to_owned(),
            check_unsafe_warps: true,
            confirmation_ms: 10_000,
            teleport_delay_seconds: 3,
            warp_description: DescriptionConfig::default(),
            default_gui: "categories".to_owned(),
            teleport_commands: Vec::new(),
            categories: default_categories(),
            sort_modes: default_sort_modes(),
            default_sort_index: 0,
            default_warp_limit: 3,
            date_format: "yyyy/MM/dd HH:mm:ss".to_owned(),
            timer_format: 1,
            debug: false,
        }
    }
}

impl MainConfig {
    /// Returns the default [`SortMode`].
    #[must_use]
    pub fn default_sort_mode(&self) -> SortMode {
        self.sort_modes
            .get(self.default_sort_index)
            .cloned()
            .or_else(|| self.sort_modes.first().cloned())
            .unwrap_or_default()
    }

    /// Validates a candidate warp name against `warp-naming`.
    pub fn validate_warp_name(&self, name: &str) -> Result<(), NameValidationError> {
        let rules = &self.warp_naming;
        if !rules.allow_spaces && name.contains(' ') {
            return Err(NameValidationError::ContainsSpaces);
        }
        let char_len = name.chars().count();
        if char_len < rules.min_length || char_len > rules.max_length {
            return Err(NameValidationError::InvalidLength);
        }
        for pat in &rules.disallowed {
            if matches_wildcard_pattern(name, pat) {
                return Err(NameValidationError::Disallowed);
            }
        }
        if rules.allowed_characters_enabled {
            for ch in name.chars() {
                if rules.allow_spaces && ch == ' ' {
                    continue;
                }
                if !rules.allowed_characters_list.contains(ch) {
                    return Err(NameValidationError::InvalidCharacters);
                }
            }
        }
        Ok(())
    }

    /// Returns `true` if creating warps in `world` is disallowed.
    #[must_use]
    pub fn is_world_disallowed(&self, world: &str) -> bool {
        self.disallowed_worlds
            .iter()
            .any(|pat| matches_wildcard_pattern(world, pat))
    }

    /// Checks whether a category id exists (case-insensitive) and returns its canonical id.
    #[must_use]
    pub fn find_category_id(&self, raw: &str) -> Option<String> {
        self.categories
            .iter()
            .find(|c| c.id.eq_ignore_ascii_case(raw) || c.name.eq_ignore_ascii_case(raw))
            .map(|c| c.id.clone())
    }
}

/// Warp creation cost configuration (`warp-creation-cost`).
#[derive(Clone, Debug)]
pub struct CreationCostConfig {
    /// Whether creating warps costs currency.
    pub enabled: bool,
    /// Require confirmation before charging.
    pub confirm: bool,
    /// Price to create a warp.
    pub price: f64,
    /// Currency name (e.g. `Vault`).
    pub currency: String,
}

impl Default for CreationCostConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            confirm: true,
            price: 1000.0,
            currency: "Vault".to_owned(),
        }
    }
}

/// Warp naming validation rules (`warp-naming`).
#[derive(Clone, Debug)]
pub struct NamingConfig {
    /// Case-sensitive warp names.
    pub case_sensitive: bool,
    /// Allow spaces in warp names.
    pub allow_spaces: bool,
    /// Enforce allowed character whitelist.
    pub allowed_characters_enabled: bool,
    /// Allowed character list.
    pub allowed_characters_list: String,
    /// Minimum length in characters.
    pub min_length: usize,
    /// Maximum length in characters.
    pub max_length: usize,
    /// Disallowed name wildcard patterns.
    pub disallowed: Vec<String>,
}

impl Default for NamingConfig {
    fn default() -> Self {
        Self {
            case_sensitive: false,
            allow_spaces: false,
            allowed_characters_enabled: true,
            allowed_characters_list:
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ_-".to_owned(),
            min_length: 1,
            max_length: 16,
            disallowed: vec!["*banned_warp_name*".to_owned()],
        }
    }
}

/// Warp description constraints (`warp-description`).
#[derive(Clone, Debug)]
pub struct DescriptionConfig {
    /// Maximum lines per description.
    pub max_lines: usize,
    /// Maximum characters per line.
    pub max_line_length: usize,
    /// Fallback description when empty.
    pub default: String,
}

impl Default for DescriptionConfig {
    fn default() -> Self {
        Self {
            max_lines: 3,
            max_line_length: 50,
            default: "No description provided.".to_owned(),
        }
    }
}

/// Single warp category entry (`categories.<id>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CategoryConfig {
    /// Lowercase category identifier (e.g. `shop`).
    pub id: String,
    /// Display name (e.g. `Shop`).
    pub name: String,
}

fn default_categories() -> Vec<CategoryConfig> {
    [
        ("building", "Building"),
        ("shop", "Shop"),
        ("farm", "Farm"),
        ("pvp", "PvP"),
        ("event", "Event"),
        ("fun", "Fun"),
        ("special", "Special"),
        ("other", "Other"),
    ]
    .into_iter()
    .map(|(id, name)| CategoryConfig {
        id: id.to_owned(),
        name: name.to_owned(),
    })
    .collect()
}

fn default_sort_modes() -> Vec<SortMode> {
    vec![
        SortMode {
            key: SortKey::Alphabetical,
            direction: SortDirection::Forwards,
            display_name: "A to Z".to_owned(),
        },
        SortMode {
            key: SortKey::Alphabetical,
            direction: SortDirection::Backwards,
            display_name: "Z to A".to_owned(),
        },
        SortMode {
            key: SortKey::Visits,
            direction: SortDirection::Forwards,
            display_name: "Most visits".to_owned(),
        },
        SortMode {
            key: SortKey::Visits,
            direction: SortDirection::Backwards,
            display_name: "Least visits".to_owned(),
        },
        SortMode {
            key: SortKey::Rating,
            direction: SortDirection::Forwards,
            display_name: "Highest rating".to_owned(),
        },
        SortMode {
            key: SortKey::Rating,
            direction: SortDirection::Backwards,
            display_name: "Lowest rating".to_owned(),
        },
        SortMode {
            key: SortKey::RatingCount,
            direction: SortDirection::Forwards,
            display_name: "Most rated".to_owned(),
        },
        SortMode {
            key: SortKey::RatingCount,
            direction: SortDirection::Backwards,
            display_name: "Least rated".to_owned(),
        },
        SortMode {
            key: SortKey::Favorites,
            direction: SortDirection::Forwards,
            display_name: "Most favorited".to_owned(),
        },
        SortMode {
            key: SortKey::Favorites,
            direction: SortDirection::Backwards,
            display_name: "Least favorited".to_owned(),
        },
        SortMode {
            key: SortKey::Distance,
            direction: SortDirection::Forwards,
            display_name: "Closest".to_owned(),
        },
        SortMode {
            key: SortKey::Distance,
            direction: SortDirection::Backwards,
            display_name: "Furthest".to_owned(),
        },
        SortMode {
            key: SortKey::CreationDate,
            direction: SortDirection::Forwards,
            display_name: "Newest".to_owned(),
        },
        SortMode {
            key: SortKey::CreationDate,
            direction: SortDirection::Backwards,
            display_name: "Oldest".to_owned(),
        },
    ]
}

/// Parses `config.yml`.
pub fn parse_main_config(raw: &str) -> PwResult<MainConfig> {
    let val: YamlValue = serde_yaml::from_str(raw)?;
    let mut cfg = MainConfig::default();

    if let Some(s) = yaml_str(&val, &["prefix"]) {
        cfg.prefix = s;
    }
    if let Some(list) = yaml_str_list(&val, &["main-command-aliases"])
        && !list.is_empty()
    {
        cfg.main_command_aliases = list;
    }
    if let Some(list) = yaml_str_list(&val, &["admin-command-aliases"])
        && !list.is_empty()
    {
        cfg.admin_command_aliases = list;
    }
    if let Some(ms) = yaml_u64(&val, &["gui-refresh-cooldown-milliseconds"]) {
        cfg.gui_refresh_cooldown_ms = ms;
    }
    if let Some(b) = yaml_bool(&val, &["warp-creation-cost", "enabled"]) {
        cfg.warp_creation_cost.enabled = b;
    }
    if let Some(b) = yaml_bool(&val, &["warp-creation-cost", "confirm"]) {
        cfg.warp_creation_cost.confirm = b;
    }
    if let Some(p) = yaml_f64(&val, &["warp-creation-cost", "price"]) {
        cfg.warp_creation_cost.price = p;
    }
    if let Some(c) = yaml_str(&val, &["warp-creation-cost", "currency"]) {
        cfg.warp_creation_cost.currency = c;
    }

    if let Some(b) = yaml_bool(&val, &["warp-naming", "case-sensitive"]) {
        cfg.warp_naming.case_sensitive = b;
    }
    if let Some(b) = yaml_bool(&val, &["warp-naming", "allow-spaces"]) {
        cfg.warp_naming.allow_spaces = b;
    }
    if let Some(b) = yaml_bool(&val, &["warp-naming", "allowed-characters", "enabled"]) {
        cfg.warp_naming.allowed_characters_enabled = b;
    }
    if let Some(s) = yaml_str(&val, &["warp-naming", "allowed-characters", "list"]) {
        cfg.warp_naming.allowed_characters_list = s;
    }
    if let Some(n) = yaml_u64(&val, &["warp-naming", "length", "min"]) {
        cfg.warp_naming.min_length = n as usize;
    }
    if let Some(n) = yaml_u64(&val, &["warp-naming", "length", "max"]) {
        cfg.warp_naming.max_length = (n as usize).max(1);
    }
    if let Some(list) = yaml_str_list(&val, &["warp-naming", "disallowed"]) {
        cfg.warp_naming.disallowed = list;
    }
    if let Some(list) = yaml_str_list(&val, &["disallowed-worlds"]) {
        cfg.disallowed_worlds = list;
    }
    if let Some(s) = yaml_str(&val, &["default-material"]) {
        cfg.default_material = s;
    }
    if let Some(b) = yaml_bool(&val, &["check-unsafe-warps"]) {
        cfg.check_unsafe_warps = b;
    }
    if let Some(ms) = yaml_u64(&val, &["confirmation-milliseconds"]) {
        cfg.confirmation_ms = ms;
    }
    if let Some(secs) = yaml_u64(&val, &["teleport-delay-seconds"]) {
        cfg.teleport_delay_seconds = secs;
    }
    if let Some(n) = yaml_u64(&val, &["warp-description", "max-lines"]) {
        cfg.warp_description.max_lines = (n as usize).max(1);
    }
    if let Some(n) = yaml_u64(&val, &["warp-description", "max-line-length"]) {
        cfg.warp_description.max_line_length = (n as usize).max(1);
    }
    if let Some(s) = yaml_str(&val, &["warp-description", "default"]) {
        cfg.warp_description.default = s;
    }
    if let Some(s) = yaml_str(&val, &["default-gui"]) {
        cfg.default_gui = s.to_ascii_lowercase();
    }
    if let Some(list) = yaml_str_list(&val, &["teleport-commands"]) {
        cfg.teleport_commands = list;
    }
    if let Some(n) = yaml_u64(&val, &["default-warp-limit"]) {
        cfg.default_warp_limit = n as u32;
    }
    if let Some(s) = yaml_str(&val, &["date-format"]) {
        cfg.date_format = s;
    }
    if let Some(n) = yaml_u64(&val, &["timer-format"]) {
        cfg.timer_format = n.clamp(1, 3) as u8;
    }
    if let Some(b) = yaml_bool(&val, &["debug"]) {
        cfg.debug = b;
    }

    // Categories (can be a mapping or empty sequence `[]`)
    if let Some(cats_val) = yaml_path(&val, &["categories"]) {
        if let Some(map) = cats_val.as_mapping() {
            let mut cats = Vec::new();
            for (k, v) in map {
                if let Some(id) = k.as_str() {
                    let display = yaml_str(v, &["name"]).unwrap_or_else(|| id.to_owned());
                    cats.push(CategoryConfig {
                        id: id.to_owned(),
                        name: display,
                    });
                }
            }
            cfg.categories = cats;
        } else if cats_val.is_sequence() {
            cfg.categories = Vec::new();
        }
    }

    // Sorting modes
    if let Some(sort_val) = yaml_path(&val, &["sorting"])
        && let Some(map) = sort_val.as_mapping()
    {
        let mut modes = Vec::new();
        let mut default_idx = 0usize;
        for (k, v) in map {
            let Some(key_str) = k.as_str() else {
                continue;
            };
            let Some(sort_key) = SortKey::parse(key_str) else {
                continue;
            };
            for (dir_name, dir) in [
                ("forwards", SortDirection::Forwards),
                ("backwards", SortDirection::Backwards),
            ] {
                if let Some(entry) = yaml_path(v, &[dir_name]) {
                    let enabled = yaml_bool(entry, &["enabled"]).unwrap_or(true);
                    if !enabled {
                        continue;
                    }
                    let is_default = yaml_bool(entry, &["default"]).unwrap_or(false);
                    let display =
                        yaml_str(entry, &["name"]).unwrap_or_else(|| format!("{key_str} ({dir_name})"));
                    if is_default {
                        default_idx = modes.len();
                    }
                    modes.push(SortMode {
                        key: sort_key,
                        direction: dir,
                        display_name: display,
                    });
                }
            }
        }
        if !modes.is_empty() {
            cfg.sort_modes = modes;
            cfg.default_sort_index = default_idx;
        }
    }

    Ok(cfg)
}

// ============================================================================
// `currencies.yml`
// ============================================================================

/// Configured currency entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurrencyEntry {
    /// Canonical provider name (e.g. `Vault`, `PlayerPoints`, `Level`, `Experience`, or placeholder name).
    pub id: String,
    /// Display format template containing `%price%` (e.g. `%price% money`).
    pub format: String,
    /// Whether this currency supports fractional values.
    pub uses_double: bool,
    /// Optional sub-currency name for multi-currency plugins.
    pub sub_currency: Option<String>,
    /// Optional placeholder-currency command settings.
    pub placeholder: Option<PlaceholderCurrencySettings>,
}

/// Settings for a PlaceholderAPI-based custom currency.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaceholderCurrencySettings {
    /// Raw numeric balance placeholder.
    pub raw_placeholder: String,
    /// Console command to give currency (`%player%`, `%price%`).
    pub give_command: String,
    /// Console command to take currency (`%player%`, `%price%`).
    pub take_command: String,
    /// Whether placeholder works for offline players.
    pub works_offline: bool,
}

/// Parsed `currencies.yml`.
#[derive(Clone, Debug)]
pub struct CurrenciesConfig {
    /// All registered currencies in config order.
    pub entries: Vec<CurrencyEntry>,
}

impl Default for CurrenciesConfig {
    fn default() -> Self {
        Self {
            entries: vec![
                CurrencyEntry {
                    id: "Vault".to_owned(),
                    format: "%price% money".to_owned(),
                    uses_double: true,
                    sub_currency: None,
                    placeholder: None,
                },
                CurrencyEntry {
                    id: "PlayerPoints".to_owned(),
                    format: "%price% points".to_owned(),
                    uses_double: false,
                    sub_currency: None,
                    placeholder: None,
                },
                CurrencyEntry {
                    id: "Level".to_owned(),
                    format: "%price% levels".to_owned(),
                    uses_double: false,
                    sub_currency: None,
                    placeholder: None,
                },
                CurrencyEntry {
                    id: "Experience".to_owned(),
                    format: "%price% xp".to_owned(),
                    uses_double: false,
                    sub_currency: None,
                    placeholder: None,
                },
            ],
        }
    }
}

impl CurrenciesConfig {
    /// Finds a configured currency entry (case-insensitive).
    #[must_use]
    pub fn find(&self, name: &str) -> Option<&CurrencyEntry> {
        let needle = name.trim();
        if needle.is_empty() {
            return self.find("Vault").or_else(|| self.entries.first());
        }
        self.entries.iter().find(|e| e.id.eq_ignore_ascii_case(needle))
    }

    /// Returns the display format template for `currency` (defaults to `%price% money`).
    #[must_use]
    pub fn format_template(&self, currency: &str) -> String {
        self.find(currency)
            .map_or_else(|| "%price% money".to_owned(), |e| e.format.clone())
    }

    /// Default currency name (`Vault` if registered, otherwise first configured).
    #[must_use]
    pub fn default_currency_name(&self) -> String {
        self.find("Vault")
            .or_else(|| self.entries.first())
            .map_or_else(|| "Vault".to_owned(), |e| e.id.clone())
    }

    /// Returns currencies natively actionable in Soulshale (`Vault`, `PlayerPoints`, `Level`,
    /// `Experience`, plus any enabled placeholder currencies).
    #[must_use]
    pub fn active_currencies(&self) -> Vec<&CurrencyEntry> {
        let mut out: Vec<&CurrencyEntry> = self
            .entries
            .iter()
            .filter(|e| {
                e.id.eq_ignore_ascii_case("Vault")
                    || e.id.eq_ignore_ascii_case("PlayerPoints")
                    || e.id.eq_ignore_ascii_case("Level")
                    || e.id.eq_ignore_ascii_case("Experience")
                    || e.placeholder.is_some()
            })
            .collect();
        if out.is_empty() && let Some(first) = self.entries.first() {
            out.push(first);
        }
        out
    }
}

/// Parses `currencies.yml`.
pub fn parse_currencies_config(raw: &str) -> PwResult<CurrenciesConfig> {
    let val: YamlValue = serde_yaml::from_str(raw)?;
    let mut entries = Vec::new();

    if let Some(ph_map) = yaml_path(&val, &["placeholder-currencies"]).and_then(YamlValue::as_mapping) {
        for (k, v) in ph_map {
            let Some(name) = k.as_str() else { continue };
            if !yaml_bool(v, &["register"]).unwrap_or(false) {
                continue;
            }
            let fmt = yaml_str(v, &["name"]).unwrap_or_else(|| "%price%".to_owned());
            let uses_double = yaml_bool(v, &["uses-double"]).unwrap_or(true);
            let works_offline = yaml_bool(v, &["works-offline"]).unwrap_or(false);
            let raw_placeholder = yaml_str(v, &["settings", "raw-placeholder"]).unwrap_or_default();
            let give_command = yaml_str(v, &["settings", "give-command"]).unwrap_or_default();
            let take_command = yaml_str(v, &["settings", "take-command"]).unwrap_or_default();
            entries.push(CurrencyEntry {
                id: name.to_owned(),
                format: fmt,
                uses_double,
                sub_currency: None,
                placeholder: Some(PlaceholderCurrencySettings {
                    raw_placeholder,
                    give_command,
                    take_command,
                    works_offline,
                }),
            });
        }
    }

    if let Some(cur_map) = yaml_path(&val, &["currencies"]).and_then(YamlValue::as_mapping) {
        for (k, v) in cur_map {
            let Some(provider) = k.as_str() else { continue };
            if !yaml_bool(v, &["register"]).unwrap_or(false) {
                continue;
            }
            if let Some(seq) = yaml_path(v, &["enabled"]).and_then(YamlValue::as_sequence) {
                for sub in seq {
                    let sub_name = yaml_str(sub, &["currency-name"]).unwrap_or_default();
                    let fmt = yaml_str(sub, &["name"]).unwrap_or_else(|| "%price%".to_owned());
                    let id = if sub_name.is_empty() {
                        provider.to_owned()
                    } else {
                        format!("{provider}-{sub_name}")
                    };
                    entries.push(CurrencyEntry {
                        id,
                        format: fmt,
                        uses_double: true,
                        sub_currency: (!sub_name.is_empty()).then_some(sub_name),
                        placeholder: None,
                    });
                }
            } else {
                let fmt = yaml_str(v, &["name"]).unwrap_or_else(|| "%price% money".to_owned());
                let uses_double = !matches!(
                    provider.to_ascii_lowercase().as_str(),
                    "playerpoints" | "experience" | "level" | "tokenmanager"
                );
                entries.push(CurrencyEntry {
                    id: provider.to_owned(),
                    format: fmt,
                    uses_double,
                    sub_currency: None,
                    placeholder: None,
                });
            }
        }
    }

    if entries.is_empty() {
        Ok(CurrenciesConfig::default())
    } else {
        Ok(CurrenciesConfig { entries })
    }
}

// ============================================================================
// `hooks.yml`
// ============================================================================

/// Parsed `hooks.yml`.
#[derive(Clone, Debug, Default)]
pub struct HooksConfig {
    /// Protection hooks enabled by name (e.g. `WorldGuard`, `Lands`, `GriefPrevention`).
    pub protection: HashMap<String, bool>,
}

impl HooksConfig {
    /// Returns `true` if any protection hook is enabled.
    #[must_use]
    pub fn any_protection_enabled(&self) -> bool {
        self.protection.values().any(|&v| v)
    }
}

/// Parses `hooks.yml`.
pub fn parse_hooks_config(raw: &str) -> PwResult<HooksConfig> {
    let val: YamlValue = serde_yaml::from_str(raw)?;
    let mut protection = HashMap::new();
    if let Some(map) =
        yaml_path(&val, &["hooks", "protection"]).and_then(YamlValue::as_mapping)
    {
        for (k, v) in map {
            if let (Some(name), Some(enabled)) = (k.as_str(), v.as_bool()) {
                protection.insert(name.to_owned(), enabled);
            }
        }
    }
    Ok(HooksConfig { protection })
}

// ============================================================================
// `input.yml`
// ============================================================================

/// Single input prompt definition from `input.yml`.
#[derive(Clone, Debug)]
pub struct InputPromptConfig {
    /// Preferred input mechanism (`anvil`, `sign`, or `chat`).
    pub input_type: String,
    /// Chat prompt lines.
    pub chat: Vec<String>,
    /// Anvil title if configured.
    pub anvil_title: Option<String>,
}

impl InputPromptConfig {
    fn fallback(chat_line: &str) -> Self {
        Self {
            input_type: "chat".to_owned(),
            chat: vec![chat_line.to_owned()],
            anvil_title: None,
        }
    }
}

/// Parsed `input.yml`.
#[derive(Clone, Debug)]
pub struct InputConfig {
    /// Words that cancel an active chat prompt.
    pub chat_cancel_words: Vec<String>,
    /// Rate prompt config.
    pub rate: InputPromptConfig,
    /// Search prompt config.
    pub search: InputPromptConfig,
    /// Rename prompt config.
    pub rename: InputPromptConfig,
    /// Price prompt config.
    pub price: InputPromptConfig,
    /// Add description line prompt config.
    pub add_line: InputPromptConfig,
    /// Add player (whitelist/blacklist) prompt config.
    pub add_player: InputPromptConfig,
    /// Transfer ownership prompt config.
    pub transfer: InputPromptConfig,
}

impl Default for InputConfig {
    fn default() -> Self {
        Self {
            chat_cancel_words: vec!["cancel".to_owned()],
            rate: InputPromptConfig::fallback(
                "&#33EEBBWrite your rating in the chat (1-5): &#DDDDDD(write &#33EEBBcancel &#DDDDDDto stop)",
            ),
            search: InputPromptConfig::fallback(
                "&#33EEBBWhat do you want to search for? &#DDDDDD(write &#33EEBBcancel &#DDDDDDto stop)",
            ),
            rename: InputPromptConfig::fallback(
                "&#33EEBBWrite the new warp name in the chat: &#DDDDDD(write &#33EEBBcancel &#DDDDDDto stop)",
            ),
            price: InputPromptConfig::fallback(
                "&#33EEBBWrite the new price in the chat: &#DDDDDD(write &#33EEBBcancel &#DDDDDDto stop)",
            ),
            add_line: InputPromptConfig::fallback(
                "&#33EEBBWrite the new line in the chat: &#DDDDDD(write &#33EEBBcancel &#DDDDDDto stop)",
            ),
            add_player: InputPromptConfig::fallback(
                "&#33EEBBWrite the name of the player in the chat: &#DDDDDD(write &#33EEBBcancel &#DDDDDDto stop)",
            ),
            transfer: InputPromptConfig::fallback(
                "&#33EEBBWrite the name of the player in the chat: &#DDDDDD(write &#33EEBBcancel &#DDDDDDto stop)",
            ),
        }
    }
}

impl InputConfig {
    /// Returns `true` if `word` matches a configured cancel word (case-insensitive).
    #[must_use]
    pub fn is_cancel_word(&self, word: &str) -> bool {
        let trimmed = word.trim();
        self.chat_cancel_words
            .iter()
            .any(|w| w.eq_ignore_ascii_case(trimmed))
    }
}

/// Parses `input.yml`.
pub fn parse_input_config(raw: &str) -> PwResult<InputConfig> {
    let val: YamlValue = serde_yaml::from_str(raw)?;
    let mut cfg = InputConfig::default();

    if let Some(list) = yaml_str_list(&val, &["chat-cancel-words"])
        && !list.is_empty()
    {
        cfg.chat_cancel_words = list;
    }

    let parse_one = |key: &str, fallback: &InputPromptConfig| -> InputPromptConfig {
        let Some(node) = yaml_path(&val, &[key]) else {
            return fallback.clone();
        };
        InputPromptConfig {
            input_type: yaml_str(node, &["type"]).unwrap_or_else(|| fallback.input_type.clone()),
            chat: yaml_str_list(node, &["chat"]).unwrap_or_else(|| fallback.chat.clone()),
            anvil_title: yaml_str(node, &["anvil", "title"]),
        }
    };

    cfg.rate = parse_one("rate", &cfg.rate);
    cfg.search = parse_one("search", &cfg.search);
    cfg.rename = parse_one("rename", &cfg.rename);
    cfg.price = parse_one("price", &cfg.price);
    cfg.add_line = parse_one("add-line", &cfg.add_line);
    cfg.add_player = parse_one("add-player", &cfg.add_player);
    cfg.transfer = parse_one("transfer", &cfg.transfer);

    Ok(cfg)
}

// ============================================================================
// `lang.yml`
// ============================================================================

/// Access mode labels in `lang.yml`.
#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct AccessLang {
    /// Private label.
    pub private: String,
    /// Whitelisted label.
    pub whitelisted: String,
    /// Public label.
    pub public: String,
}

impl Default for AccessLang {
    fn default() -> Self {
        Self {
            private: "&#EE0000Private".to_owned(),
            whitelisted: "&#EEEE00Whitelisted".to_owned(),
            public: "&#00EE00Public".to_owned(),
        }
    }
}

/// Star icon strings in `lang.yml`.
#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct StarLang {
    /// Bright/filled star.
    pub bright: String,
    /// Dark/unfilled star.
    pub dark: String,
}

impl Default for StarLang {
    fn default() -> Self {
        Self {
            bright: "&#FFFF00⭐".to_owned(),
            dark: "&#DDDDDD⭐".to_owned(),
        }
    }
}

/// Placeholder defaults in `lang.yml`.
#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct PlaceholderLang {
    /// Unset category label.
    #[serde(rename = "no-category")]
    pub no_category: String,
    /// Free teleport label.
    pub free: String,
    /// Unrated warp label.
    #[serde(rename = "no-rating")]
    pub no_rating: String,
    /// Star characters.
    pub star: StarLang,
    /// Empty search label.
    #[serde(rename = "no-search")]
    pub no_search: String,
    /// Missing warp placeholder text.
    #[serde(rename = "warp-not-found")]
    pub warp_not_found: String,
}

impl Default for PlaceholderLang {
    fn default() -> Self {
        Self {
            no_category: "---".to_owned(),
            free: "Free".to_owned(),
            no_rating: "No Rating".to_owned(),
            star: StarLang::default(),
            no_search: "---".to_owned(),
            warp_not_found: "Warp not found".to_owned(),
        }
    }
}

/// Parsed `lang.yml` preserving dotted key access plus strongly typed common sections.
#[derive(Clone, Debug)]
pub struct LangConfig {
    /// Player help lines.
    pub help: Vec<String>,
    /// Admin help lines.
    pub admin_help: Vec<String>,
    /// `/pw info <warp>` lines.
    pub info: Vec<String>,
    /// Access labels.
    pub access: AccessLang,
    /// Placeholder defaults.
    pub placeholders: PlaceholderLang,
    /// Flattened dotted message map (e.g. `create.created`, `errors.not-found`).
    pub messages: HashMap<String, String>,
}

impl Default for LangConfig {
    fn default() -> Self {
        let mut messages = HashMap::new();
        let defaults = [
            (
                "create.created",
                "&#BBFFDDYou have successfully created the &#33EEBB%warp% &#BBFFDDwarp!",
            ),
            (
                "create.confirm",
                "&#BBFFDDCreating a warp will cost you &#33EEBB%price%&#BBFFDD! If you still want to create the warp, type this command again!",
            ),
            (
                "whitelist.clear",
                "&#BBFFDDYou have removed all players from the whitelist!",
            ),
            (
                "whitelist.remove",
                "&#BBFFDDYou have removed &#33EEBB%player% &#BBFFDDfrom the whitelist!",
            ),
            (
                "whitelist.add",
                "&#BBFFDDYou have added &#33EEBB%player% &#BBFFDDto the whitelist!",
            ),
            (
                "blacklist.clear",
                "&#BBFFDDYou have removed all players from the blacklist!",
            ),
            (
                "blacklist.remove",
                "&#BBFFDDYou have removed &#33EEBB%player% &#BBFFDDfrom the blacklist!",
            ),
            (
                "blacklist.add",
                "&#BBFFDDYou have added &#33EEBB%player% &#BBFFDDto the blacklist!",
            ),
            (
                "search.show",
                "&#BBFFDDShowing search results for &#33EEBB%search%&#BBFFDD!",
            ),
            ("search.reset", "&#BBFFDDDisabled search!"),
            (
                "rate.add",
                "&#BBFFDDYou have added a &#33EEBB%rating% &#BBFFDDstar review to this warp!",
            ),
            (
                "rate.remove",
                "&#BBFFDDYou have removed your rating of this warp!",
            ),
            (
                "favorite.add",
                "&#BBFFDDYou have added the warp to your favorites!",
            ),
            (
                "favorite.remove",
                "&#BBFFDDYou have removed this warp from your favorites!",
            ),
            (
                "editor.update-location",
                "&#BBFFDDYou have changed the warp's location!",
            ),
            (
                "editor.update-name",
                "&#BBFFDDYou have changed the warp's name!",
            ),
            (
                "editor.update-icon",
                "&#BBFFDDYou have changed the warp's icon!",
            ),
            (
                "editor.remove-icon",
                "&#BBFFDDYou have removed the warp's icon!",
            ),
            (
                "editor.transferred",
                "&#BBFFDDYou have transferred the warp's ownership to &#33EEBB%player%&#BBFFDD!",
            ),
            (
                "editor.new-owner",
                "&#33EEBB%player% &#BBFFDDhas transferred the ownership of the &#33EEBB%warp% &#BBFFDDwarp to you!",
            ),
            (
                "delete.deleted",
                "&#BBFFDDYou have deleted the &#33EEBB%warp% &#BBFFDDwarp!",
            ),
            (
                "teleport.success",
                "&#BBFFDDYou have successfully teleported to the &#33EEBB%warp% &#BBFFDDwarp!",
            ),
            (
                "teleport.in",
                "&#BBFFDDYou will be teleported in &#33EEBB%seconds% &#BBFFDDseconds! Do not move!",
            ),
            (
                "confirm.unsafe",
                "&#BBFFDDThe &#33EEBB%warp% &#BBFFDDwarp is &#FF0000&nnot safe&#BBFFDD! Warp again to confirm if you still want to teleport!",
            ),
            (
                "confirm.paid",
                "&#BBFFDDTeleporting to the &#33EEBB%warp% &#BBFFDDwarp is going to cost &#33EEBB%price%&#BBFFDD! Warp again to confirm if you still want to teleport!",
            ),
            (
                "money.take",
                "&#33EEBB%price% &#BBFFDDwas removed from your balance!",
            ),
            (
                "money.got",
                "&#BBFFDDYou have withdrawn &#33EEBB%price% &#BBFFDDfrom the warp's bank!",
            ),
            (
                "admin.deleted",
                "&#FF4444You have deleted the &#FF0000%warp% &#FF4444warp!",
            ),
            (
                "admin.setowner",
                "&#FF4444You have transferred the &#FF0000%warp% &#FF4444warp to &#FF0000%player%&#FF4444!",
            ),
            (
                "errors.disallowed-name-space",
                "&#FF4444The given warp name cannot contain spaces!",
            ),
            (
                "errors.disallowed-name-length",
                "&#FF4444The length of the given warp name is too short or too long!",
            ),
            (
                "errors.disallowed-name-blacklisted",
                "&#FF4444The given warp name is disallowed!",
            ),
            (
                "errors.blacklist-self",
                "&#FF4444You can't blacklist yourself!",
            ),
            (
                "errors.whitelist-self",
                "&#FF4444You can't whitelist yourself!",
            ),
            ("errors.transfer-self", "&#FF4444The warp is already yours!"),
            (
                "errors.player-not-found",
                "&#FF4444The player has never played on the server!",
            ),
            (
                "errors.player-not-online",
                "&#FF4444The player is not online!",
            ),
            (
                "errors.not-a-number",
                "&#FF4444The given value is not a valid number!",
            ),
            (
                "errors.must-be-positive",
                "&#FF4444The given value is not a positive number!",
            ),
            ("errors.invalid-name", "&#FF4444The given name is not valid."),
            (
                "errors.name-exists",
                "&#FF4444A warp with this name already exists.",
            ),
            (
                "errors.max-lines",
                "&#FF4444You can not add more lines to the warp's description!",
            ),
            (
                "errors.max-length",
                "&#FF4444The length of warp description lines can't be more than %length% characters!",
            ),
            (
                "errors.not-enough-balance",
                "&#FF4444You do not have enough money to teleport to this warp!",
            ),
            (
                "errors.create-not-enough-currency",
                "&#FF4444You need to have &#FF0000%price% &#FF4444to create a warp!",
            ),
            (
                "errors.cannot-create-here",
                "&#FF4444You can't create a warp here, because it is in a protected area.",
            ),
            (
                "errors.disallowed-world",
                "&#FF4444You can't create warps in this world.",
            ),
            (
                "errors.blacklisted",
                "&#FF4444You can not teleport to the &#FF0000%warp% &#FF4444warp, because you are blacklisted!",
            ),
            (
                "errors.whitelisted",
                "&#FF4444You can not teleport to the &#FF0000%warp% &#FF4444warp, because it is whitelisted and you are not on the whitelist!",
            ),
            (
                "errors.private",
                "&#FF4444The &#FF0000%warp% &#FF4444is currently set to private, only the owner can teleport to it!",
            ),
            (
                "errors.invalid-world",
                "&#FF4444Teleport failed! This warp is in a world that does not exist anymore!",
            ),
            (
                "errors.warp-changed",
                "&#FF4444Teleport failed! The warp's owner has modified the settings while you were teleporting! Please try again.",
            ),
            (
                "errors.moved",
                "&#FF4444You have moved, so the teleport was cancelled!",
            ),
            (
                "errors.not-found",
                "&#FF4444Warp with name &#FF0000%warp% &#FF4444not found!",
            ),
            (
                "errors.limit-reached",
                "&#FF4444You have reached the warp limit, you can not create any more warps! &#FF4444(&#FF0000%current%&#FF4444/&#EE0000%limit%&#FF4444)",
            ),
            (
                "errors.nothing-withdrawable",
                "&#FF4444There is no money to be withdrawn!",
            ),
            ("errors.not-your-warp", "&#FF4444This is not your warp!"),
            (
                "errors.transfer-failed",
                "&#FF4444The &#FF0000%warp% &#FF4444warp couldn't be transferred as &#FF0000%player% &#FF4444has reached their warp limit!",
            ),
            ("reload.success", "&#33FF33Plugin successfully reloaded!"),
            (
                "reload.failed",
                "&#FF3333Failed to reload the plugin! Check %file%.",
            ),
            (
                "commands.no-permission",
                "&#FF0000You don't have permission to access this command!",
            ),
            (
                "commands.player-only",
                "&#FF0000You must be a player to use this command!",
            ),
            (
                "commands.invalid-player",
                "&#FF0000The player &#BB0000%player% &#FF0000can not be found!",
            ),
            (
                "commands.out-of-range",
                "&#FF0000The &#BB0000%number% &#FF0000must be between &#BB0000%min% &#FF0000and &#BB0000%max%&#FF0000!",
            ),
        ];
        for (k, v) in defaults {
            messages.insert(k.to_owned(), v.to_owned());
        }
        Self {
            help: vec![
                " ".to_owned(),
                "<gradient:#33EEBB:#3388BB><b>AxPlayerWarps</b></gradient> <#33CCBB>Help".to_owned(),
                " <#33CCBB>➤ <white>/pw [open] [category] <#DDDDDD>| <#BBFFDD>Open warp menu".to_owned(),
                " <#33CCBB>➤ <white>/pw create <name> <#DDDDDD>| <#BBFFDD>Create warp".to_owned(),
                " <#33CCBB>➤ <white>/pw delete <warp> <#DDDDDD>| <#BBFFDD>Delete warp".to_owned(),
                " <#33CCBB>➤ <white>/pw edit <warp> <#DDDDDD>| <#BBFFDD>Open warp editor".to_owned(),
                " <#33CCBB>➤ <white>/pw warp <warp> <#DDDDDD>| <#BBFFDD>Teleport to warp".to_owned(),
                " <#33CCBB>➤ <white>/pw info <warp> <#DDDDDD>| <#BBFFDD>Warp information".to_owned(),
                " <#33CCBB>➤ <white>/pw set <warp> <#DDDDDD>| <#BBFFDD>Create or update warp location".to_owned(),
                " <#33CCBB>➤ <white>/pw mywarps <#DDDDDD>| <#BBFFDD>Open your warps".to_owned(),
                " ".to_owned(),
            ],
            admin_help: vec![
                " ".to_owned(),
                "<gradient:#33EEBB:#3388BB><b>AxPlayerWarps</b></gradient> <#33CCBB>Admin Help".to_owned(),
                " <#33CCBB>➤ <white>/pw admin reload <#DDDDDD>| <#BBFFDD>Reload plugin".to_owned(),
                " <#33CCBB>➤ <white>/pw admin delete <warp> <#DDDDDD>| <#BBFFDD>Delete warp".to_owned(),
                " <#33CCBB>➤ <white>/pw admin setowner <warp> <player> <#DDDDDD>| <#BBFFDD>Set owner".to_owned(),
                " <#33CCBB>➤ <white>/pw admin stats <#DDDDDD>| <#BBFFDD>Show statistics".to_owned(),
                " <#33CCBB>➤ <white>/pw admin export [file] <#DDDDDD>| <#BBFFDD>Export warps JSON/YAML".to_owned(),
                " <#33CCBB>➤ <white>/pw admin import <file> <#DDDDDD>| <#BBFFDD>Import warps JSON/YAML".to_owned(),
                " ".to_owned(),
            ],
            info: vec![
                "&#BBFFDD===== &#33EEBB&l%name% &#BBFFDD=====".to_owned(),
                " ".to_owned(),
                " &#33EEBBDescription:".to_owned(),
                " &#444444❙ &f%description%".to_owned(),
                " ".to_owned(),
                " &#33EEBBInformation".to_owned(),
                "   &#444444❙ &#BBFFDDOwner: &f%owner%".to_owned(),
                "   &#444444❙ &#BBFFDDCreated: &f%created%".to_owned(),
                "   &#444444❙ &#BBFFDDLocation: &f%world%, %x%, %y%, %z%".to_owned(),
                "   &#444444❙ &#BBFFDDCategory: &f%category%".to_owned(),
                " ".to_owned(),
                " &#33EEBBStatistics".to_owned(),
                "   &#444444❙ &#BBFFDDVisits: &f%visitors_unique%".to_owned(),
                "   &#444444❙ &#BBFFDDRating: &#FFDD00%rating_stars%".to_owned(),
                "   &#444444❙ &#BBFFDDFavorite of: &f%favorites% players".to_owned(),
                " ".to_owned(),
                " &#33EEBBCost of teleporting: &#BBFFDD%price%".to_owned(),
                " &#33EEBBAccess: &#BBFFDD%access%".to_owned(),
                " ".to_owned(),
                "&#BBFFDD===== &#33EEBB&l%name% &#BBFFDD=====".to_owned(),
            ],
            access: AccessLang::default(),
            placeholders: PlaceholderLang::default(),
            messages,
        }
    }
}

impl LangConfig {
    /// Looks up a dotted message key and substitutes `(key, value)` placeholders (`%key%`).
    #[must_use]
    pub fn get(&self, key: &str, vars: &[(&str, &str)]) -> String {
        let mut msg = self
            .messages
            .get(key)
            .cloned()
            .unwrap_or_else(|| format!("&cMissing message: {key}"));
        for &(k, v) in vars {
            msg = msg.replace(&format!("%{k}%"), v);
        }
        msg
    }
}

/// Parses `lang.yml`.
pub fn parse_lang_config(raw: &str) -> PwResult<LangConfig> {
    let val: YamlValue = serde_yaml::from_str(raw)?;
    let mut cfg = LangConfig::default();

    if let Some(list) = yaml_str_list(&val, &["help"]) {
        cfg.help = list;
    }
    if let Some(list) = yaml_str_list(&val, &["admin-help"]) {
        cfg.admin_help = list;
    }
    if let Some(list) = yaml_str_list(&val, &["info"]) {
        cfg.info = list;
    }
    if let Some(access_val) = yaml_path(&val, &["access"])
        && let Ok(parsed) = serde_yaml::from_value::<AccessLang>(access_val.clone())
    {
        cfg.access = parsed;
    }
    if let Some(ph_val) = yaml_path(&val, &["placeholders"])
        && let Ok(parsed) = serde_yaml::from_value::<PlaceholderLang>(ph_val.clone())
    {
        cfg.placeholders = parsed;
    }

    flatten_yaml_strings(&val, "", &mut cfg.messages);
    Ok(cfg)
}

fn flatten_yaml_strings(val: &YamlValue, prefix: &str, out: &mut HashMap<String, String>) {
    match val {
        YamlValue::Mapping(map) => {
            for (k, v) in map {
                if let Some(ks) = k.as_str() {
                    let next = if prefix.is_empty() {
                        ks.to_owned()
                    } else {
                        format!("{prefix}.{ks}")
                    };
                    flatten_yaml_strings(v, &next, out);
                }
            }
        }
        YamlValue::String(s) if !prefix.is_empty() => {
            out.insert(prefix.to_owned(), s.clone());
        }
        _ => {}
    }
}

// ============================================================================
// 9 GUI Templates (`guis/*.yml`)
// ============================================================================

/// Visual specification for a single GUI item or template.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GuiItemTemplate {
    /// YAML key id (e.g. `filler`, `my-warps`, `category-shop`, `warp`).
    pub key: String,
    /// Material or item type (`material:` or `type:`).
    pub material: String,
    /// Display name.
    pub name: String,
    /// Lore lines.
    pub lore: Vec<String>,
    /// Expanded target slots (`0..54`).
    pub slots: Vec<u32>,
    /// Enchantment glint override.
    pub glow: bool,
    /// Action strings (`[MENU] ...`, `[CATEGORY] ...`, `[SOUND] ...`, etc.).
    pub actions: Vec<String>,
    /// Optional nested `favorite` state override (used in `rate-warp.yml`).
    pub state_favorite: Option<Box<GuiItemTemplate>>,
    /// Optional nested `not-favorite` state override (used in `rate-warp.yml`).
    pub state_not_favorite: Option<Box<GuiItemTemplate>>,
}

/// Parsed single GUI YAML file.
#[derive(Clone, Debug)]
pub struct GuiTemplate {
    /// GUI screen id (e.g. `warps`, `categories`, `edit-warp`).
    pub id: String,
    /// Inventory title (may contain `%page%`, `%pages%`, `%warp%`).
    pub title: String,
    /// Chest rows (`1..=6`).
    pub rows: u32,
    /// Optional explicit items per page.
    pub page_size: Option<usize>,
    /// Auto-update interval in ticks (`-1` disabled).
    pub auto_update_ticks: i64,
    /// Optional dynamic item template (`warp`, `whitelisted`, or `blacklisted`).
    pub entry_template: Option<GuiItemTemplate>,
    /// Static/interactive items in YAML order (filler, buttons, categories, decorations).
    pub items: Vec<GuiItemTemplate>,
}

impl GuiTemplate {
    /// Finds a static item definition by YAML key.
    #[must_use]
    pub fn item(&self, key: &str) -> Option<&GuiItemTemplate> {
        self.items.iter().find(|i| i.key == key)
    }

    /// Computes free content slots for paginated entries (all slots not claimed by static items).
    #[must_use]
    pub fn content_slots(&self) -> Vec<u32> {
        let total = self.rows.clamp(1, 6) * 9;
        let mut occupied = vec![false; total as usize];
        for item in &self.items {
            for &s in &item.slots {
                if (s as usize) < occupied.len() {
                    occupied[s as usize] = true;
                }
            }
        }
        let mut free: Vec<u32> = (0..total)
            .filter(|&s| !occupied[s as usize])
            .collect();
        if let Some(limit) = self.page_size {
            free.truncate(limit);
        }
        free
    }
}

/// All 9 AxPlayerWarps GUI templates.
#[derive(Clone, Debug)]
pub struct GuiTemplates {
    /// `guis/warps.yml`.
    pub warps: GuiTemplate,
    /// `guis/categories.yml`.
    pub categories: GuiTemplate,
    /// `guis/my-warps.yml`.
    pub my_warps: GuiTemplate,
    /// `guis/edit-warp.yml`.
    pub edit_warp: GuiTemplate,
    /// `guis/favorites.yml`.
    pub favorites: GuiTemplate,
    /// `guis/recents.yml`.
    pub recents: GuiTemplate,
    /// `guis/rate-warp.yml`.
    pub rate_warp: GuiTemplate,
    /// `guis/whitelist.yml`.
    pub whitelist: GuiTemplate,
    /// `guis/blacklist.yml`.
    pub blacklist: GuiTemplate,
}

impl Default for GuiTemplates {
    fn default() -> Self {
        Self {
            warps: default_warps_gui("warps", "&0&lAxPWarps > &8Warps (%page%/%pages%)"),
            categories: default_categories_gui(),
            my_warps: default_warps_gui("my-warps", "&0&lAxPWarps > &8My Warps (%page%/%pages%)"),
            edit_warp: default_edit_warp_gui(),
            favorites: default_paged_sub_gui(
                "favorites",
                "&0&lAxPWarps > &8My Favorites (%page%/%pages%)",
                "LIME_STAINED_GLASS_PANE",
                "warp",
                "PLAYER_HEAD",
            ),
            recents: default_paged_sub_gui(
                "recents",
                "&0&lAxPWarps > &8Recent Warps (%page%/%pages%)",
                "LIME_STAINED_GLASS_PANE",
                "warp",
                "PLAYER_HEAD",
            ),
            rate_warp: default_rate_warp_gui(),
            whitelist: default_access_gui(
                "whitelist",
                "&0&lAxPWarps > &8Editing %warp%",
                "WHITE_STAINED_GLASS_PANE",
                "WHITE_CANDLE",
                "whitelisted",
            ),
            blacklist: default_access_gui(
                "blacklist",
                "&0&lAxPWarps > &8Editing %warp%",
                "BLACK_STAINED_GLASS_PANE",
                "BLACK_CANDLE",
                "blacklisted",
            ),
        }
    }
}

impl GuiTemplates {
    /// Loads all 9 GUI files from `guis_dir` (missing files use defaults).
    pub fn load_from_dir(guis_dir: &Path, warnings: &mut Vec<String>) -> PwResult<Self> {
        let mut out = Self::default();
        let specs: [(&str, &mut GuiTemplate); 9] = [
            ("warps", &mut out.warps),
            ("categories", &mut out.categories),
            ("my-warps", &mut out.my_warps),
            ("edit-warp", &mut out.edit_warp),
            ("favorites", &mut out.favorites),
            ("recents", &mut out.recents),
            ("rate-warp", &mut out.rate_warp),
            ("whitelist", &mut out.whitelist),
            ("blacklist", &mut out.blacklist),
        ];
        for (id, slot) in specs {
            let path = guis_dir.join(format!("{id}.yml"));
            if path.is_file() {
                let raw = std::fs::read_to_string(&path)?;
                match parse_gui_template(id, &raw) {
                    Ok(parsed) => *slot = parsed,
                    Err(e) => {
                        warnings.push(format!("failed to parse {}: {e}", path.display()));
                        return Err(e);
                    }
                }
            }
        }
        Ok(out)
    }
}

/// Parses a single AxPlayerWarps `guis/<id>.yml` file.
pub fn parse_gui_template(id: &str, raw: &str) -> PwResult<GuiTemplate> {
    let val: YamlValue = serde_yaml::from_str(raw)?;
    let title = yaml_str(&val, &["title"]).unwrap_or_else(|| format!("&0&lAxPWarps > &8{id}"));
    let rows = yaml_u64(&val, &["rows"]).unwrap_or(6).clamp(1, 6) as u32;
    let page_size = yaml_u64(&val, &["page-size"]).map(|v| v as usize);
    let auto_update_ticks = yaml_i64(&val, &["auto-update-ticks"]).unwrap_or(-1);

    let mut entry_template = None;
    let mut items = Vec::new();

    if let Some(map) = val.as_mapping() {
        for (k, v) in map {
            let Some(key) = k.as_str() else { continue };
            if matches!(key, "title" | "rows" | "page-size" | "auto-update-ticks" | "version") {
                continue;
            }
            if !v.is_mapping() {
                continue;
            }
            let item = parse_gui_item(key, v);
            if matches!(key, "warp" | "whitelisted" | "blacklisted") {
                entry_template = Some(item);
            } else {
                items.push(item);
            }
        }
    }

    Ok(GuiTemplate {
        id: id.to_owned(),
        title,
        rows,
        page_size,
        auto_update_ticks,
        entry_template,
        items,
    })
}

fn parse_gui_item(key: &str, v: &YamlValue) -> GuiItemTemplate {
    let material = yaml_str(v, &["material"])
        .or_else(|| yaml_str(v, &["type"]))
        .unwrap_or_default();
    let name = yaml_str(v, &["name"]).unwrap_or_default();
    let lore = yaml_str_list(v, &["lore"]).unwrap_or_default();
    let glow = yaml_bool(v, &["glow"]).unwrap_or(false);
    let actions = yaml_str_list(v, &["actions"]).unwrap_or_default();
    let slots = parse_slots_value(yaml_path(v, &["slot"]).or_else(|| yaml_path(v, &["slots"])));

    let state_favorite = yaml_path(v, &["favorite"])
        .filter(|x| x.is_mapping())
        .map(|sub| Box::new(parse_gui_item("favorite", sub)));
    let state_not_favorite = yaml_path(v, &["not-favorite"])
        .filter(|x| x.is_mapping())
        .map(|sub| Box::new(parse_gui_item("not-favorite", sub)));

    GuiItemTemplate {
        key: key.to_owned(),
        material,
        name,
        lore,
        slots,
        glow,
        actions,
        state_favorite,
        state_not_favorite,
    }
}

/// Parses single integer, string range (`"0-9"`), or list of integers/ranges into slot indices.
#[must_use]
pub fn parse_slots_value(val: Option<&YamlValue>) -> Vec<u32> {
    let mut out = Vec::new();
    let Some(v) = val else {
        return out;
    };
    match v {
        YamlValue::Number(n) => {
            if let Some(u) = n.as_u64() {
                out.push(u as u32);
            }
        }
        YamlValue::String(s) => expand_slot_spec(s, &mut out),
        YamlValue::Sequence(seq) => {
            for elem in seq {
                match elem {
                    YamlValue::Number(n) => {
                        if let Some(u) = n.as_u64() {
                            out.push(u as u32);
                        }
                    }
                    YamlValue::String(s) => expand_slot_spec(s, &mut out),
                    _ => {}
                }
            }
        }
        _ => {}
    }
    out
}

fn expand_slot_spec(spec: &str, out: &mut Vec<u32>) {
    for part in spec.split(',') {
        let trimmed = part.trim();
        if let Some((a, b)) = trimmed.split_once('-') {
            if let (Ok(start), Ok(end)) = (a.trim().parse::<u32>(), b.trim().parse::<u32>()) {
                let (lo, hi) = if start <= end {
                    (start, end)
                } else {
                    (end, start)
                };
                for s in lo..=hi.min(53) {
                    out.push(s);
                }
            }
        } else if let Ok(single) = trimmed.parse::<u32>() {
            out.push(single);
        }
    }
}

fn default_item(key: &str, slot: u32, mat: &str, name: &str, actions: &[&str]) -> GuiItemTemplate {
    GuiItemTemplate {
        key: key.to_owned(),
        material: mat.to_owned(),
        name: name.to_owned(),
        lore: Vec::new(),
        slots: vec![slot],
        glow: false,
        actions: actions.iter().map(|s| (*s).to_owned()).collect(),
        state_favorite: None,
        state_not_favorite: None,
    }
}

fn default_warps_gui(id: &str, title: &str) -> GuiTemplate {
    GuiTemplate {
        id: id.to_owned(),
        title: title.to_owned(),
        rows: 6,
        page_size: Some(45),
        auto_update_ticks: -1,
        entry_template: Some(GuiItemTemplate {
            key: "warp".to_owned(),
            material: String::new(),
            name: "&#33EEBB&l%name%".to_owned(),
            lore: vec![
                " ".to_owned(),
                "&#33EEBBDescription: &f%description%".to_owned(),
                "&#BBFFDDOwner: &f%owner%".to_owned(),
                "&#BBFFDDVisits: &f%visitors_unique%".to_owned(),
                "&#BBFFDDRating: &#FFDD00%rating_stars%".to_owned(),
                "&#33EEBBCost: &#BBFFDD%price%".to_owned(),
            ],
            slots: Vec::new(),
            glow: false,
            actions: Vec::new(),
            state_favorite: None,
            state_not_favorite: None,
        }),
        items: vec![
            default_item(
                "my-warps",
                45,
                if id == "warps" { "ENDER_PEARL" } else { "ENDER_EYE" },
                if id == "warps" {
                    "&#33EEBB&lMy Warps"
                } else {
                    "&#33EEBB&lWarps"
                },
                if id == "warps" {
                    &["[MENU] my-warps"]
                } else {
                    &["[MENU] warps"]
                },
            ),
            default_item("sorting", 46, "GLOWSTONE_DUST", "&#33EEBB&lSorting", &[]),
            default_item(
                "previous-page",
                48,
                "ARROW",
                "&#33EEBB&lPrevious Page",
                &["[PAGE] previous"],
            ),
            default_item("refresh", 49, "SUNFLOWER", "&#33EEBB&lRefresh", &["[REFRESH]"]),
            default_item(
                "next-page",
                50,
                "ARROW",
                "&#33EEBB&lNext Page",
                &["[PAGE] next"],
            ),
            default_item("category", 52, "HOPPER", "&#33EEBB&lCategory", &[]),
            default_item("search", 53, "SPYGLASS", "&#33EEBB&lSearch", &[]),
        ],
    }
}

fn default_categories_gui() -> GuiTemplate {
    let mut filler_slots = Vec::new();
    for spec in ["0-10", "16-18", "26-27", "35-36", "44-53"] {
        expand_slot_spec(spec, &mut filler_slots);
    }
    GuiTemplate {
        id: "categories".to_owned(),
        title: "&0&lAxPWarps > &8Categories".to_owned(),
        rows: 6,
        page_size: None,
        auto_update_ticks: -1,
        entry_template: None,
        items: vec![
            GuiItemTemplate {
                key: "filler".to_owned(),
                material: "LIME_STAINED_GLASS_PANE".to_owned(),
                name: " ".to_owned(),
                slots: filler_slots,
                ..GuiItemTemplate::default()
            },
            default_item("favorites", 0, "GOLDEN_APPLE", "&#33EEBB&lFavorites", &["[MENU] favorites"]),
            default_item("category-all", 4, "ENDER_PEARL", "&#33EEBB&lAll Warps", &["[CATEGORY] all"]),
            default_item("recents", 8, "CLOCK", "&#33EEBB&lRecents", &["[MENU] recents"]),
            default_item("category-building", 21, "OAK_PLANKS", "&#33EEBB&lBuilding", &["[CATEGORY] building"]),
            default_item("category-shop", 22, "EMERALD", "&#33EEBB&lShop", &["[CATEGORY] shop"]),
            default_item("category-farm", 23, "WHEAT", "&#33EEBB&lFarm", &["[CATEGORY] farm"]),
            default_item("category-pvp", 29, "TARGET", "&#33EEBB&lPvP", &["[CATEGORY] pvp"]),
            default_item("category-event", 30, "DIAMOND", "&#33EEBB&lEvent", &["[CATEGORY] event"]),
            default_item("category-fun", 31, "FIREWORK_ROCKET", "&#33EEBB&lFun", &["[CATEGORY] fun"]),
            default_item("category-special", 32, "NETHER_STAR", "&#33EEBB&lSpecial", &["[CATEGORY] special"]),
            default_item("category-other", 33, "MAP", "&#33EEBB&lOther", &["[CATEGORY] other"]),
        ],
    }
}

fn default_border_5rows() -> Vec<u32> {
    let mut slots = Vec::new();
    for spec in ["0-9", "17-18", "26-27", "35-44"] {
        expand_slot_spec(spec, &mut slots);
    }
    slots
}

fn default_edit_warp_gui() -> GuiTemplate {
    GuiTemplate {
        id: "edit-warp".to_owned(),
        title: "&0&lAxPWarps > &8Editing %warp%".to_owned(),
        rows: 5,
        page_size: None,
        auto_update_ticks: -1,
        entry_template: None,
        items: vec![
            GuiItemTemplate {
                key: "filler".to_owned(),
                material: "LIME_STAINED_GLASS_PANE".to_owned(),
                name: " ".to_owned(),
                slots: default_border_5rows(),
                ..GuiItemTemplate::default()
            },
            default_item("delete", 0, "TNT", "&#EE0000&lDelete Warp", &[]),
            default_item("name-icon", 4, "ANVIL", "&#33EEBB&lName & Icon", &[]),
            default_item("back", 8, "BARRIER", "&#33EEBB&lBack", &["[BACK]"]),
            default_item("description", 20, "PAPER", "&#33EEBB&lDescription", &[]),
            default_item("category", 21, "HOPPER", "&#33EEBB&lCategory", &[]),
            default_item("location", 22, "ENDER_PEARL", "&#33EEBB&lLocation", &[]),
            default_item("access", 23, "TRIPWIRE_HOOK", "&#33EEBB&lAccess", &[]),
            default_item("price", 24, "GOLD_NUGGET", "&#33EEBB&lTeleport Price", &[]),
            default_item("transfer", 36, "DIAMOND", "&#33EEBB&lTransfer Ownership", &[]),
            default_item("whitelist", 39, "WHITE_CANDLE", "&#33EEBB&lWhitelist", &[]),
            default_item("blacklist", 41, "BLACK_CANDLE", "&#33EEBB&lBlacklist", &[]),
            default_item("bank", 44, "RAW_GOLD", "&#33EEBB&lBank", &[]),
        ],
    }
}

fn default_paged_sub_gui(
    id: &str,
    title: &str,
    filler_mat: &str,
    entry_key: &str,
    entry_mat: &str,
) -> GuiTemplate {
    GuiTemplate {
        id: id.to_owned(),
        title: title.to_owned(),
        rows: 5,
        page_size: Some(21),
        auto_update_ticks: -1,
        entry_template: Some(GuiItemTemplate {
            key: entry_key.to_owned(),
            material: entry_mat.to_owned(),
            name: "&#33EEBB&l%name%".to_owned(),
            lore: vec!["&#BBFFDDOwner: &f%owner%".to_owned()],
            ..GuiItemTemplate::default()
        }),
        items: vec![
            GuiItemTemplate {
                key: "filler".to_owned(),
                material: filler_mat.to_owned(),
                name: " ".to_owned(),
                slots: default_border_5rows(),
                ..GuiItemTemplate::default()
            },
            default_item("back", 4, "BARRIER", "&#33EEBB&lBack", &["[BACK]"]),
            default_item("previous-page", 39, "ARROW", "&#33EEBB&lPrevious Page", &["[PAGE] previous"]),
            default_item("refresh", 40, "SUNFLOWER", "&#33EEBB&lRefresh", &["[REFRESH]"]),
            default_item("next-page", 41, "ARROW", "&#33EEBB&lNext Page", &["[PAGE] next"]),
        ],
    }
}

fn default_rate_warp_gui() -> GuiTemplate {
    GuiTemplate {
        id: "rate-warp".to_owned(),
        title: "&0&lAxPWarps > &8Viewing %warp%".to_owned(),
        rows: 5,
        page_size: None,
        auto_update_ticks: -1,
        entry_template: None,
        items: vec![
            GuiItemTemplate {
                key: "filler".to_owned(),
                material: "LIME_STAINED_GLASS_PANE".to_owned(),
                name: " ".to_owned(),
                slots: default_border_5rows(),
                ..GuiItemTemplate::default()
            },
            default_item("rate", 20, "GOLDEN_APPLE", "&#33EEBB&lRate Warp", &[]),
            default_item("teleport", 22, "ENDER_PEARL", "&#33EEBB&lTeleport", &[]),
            GuiItemTemplate {
                key: "favorite".to_owned(),
                material: "BELL".to_owned(),
                name: "&#33EEBB&lFavorite".to_owned(),
                slots: vec![24],
                state_not_favorite: Some(Box::new(default_item(
                    "not-favorite",
                    24,
                    "BELL",
                    "&#33EEBB&lAdd to Favorites",
                    &[],
                ))),
                state_favorite: Some(Box::new(GuiItemTemplate {
                    glow: true,
                    ..default_item("favorite", 24, "BELL", "&#33EEBB&lRemove from Favorites", &[])
                })),
                ..GuiItemTemplate::default()
            },
            default_item("back", 40, "BARRIER", "&#33EEBB&lBack", &["[BACK]"]),
        ],
    }
}

fn default_access_gui(
    id: &str,
    title: &str,
    filler_mat: &str,
    entry_mat: &str,
    entry_key: &str,
) -> GuiTemplate {
    GuiTemplate {
        id: id.to_owned(),
        title: title.to_owned(),
        rows: 5,
        page_size: Some(21),
        auto_update_ticks: -1,
        entry_template: Some(GuiItemTemplate {
            key: entry_key.to_owned(),
            material: entry_mat.to_owned(),
            name: "&#33EEBB&l%player%".to_owned(),
            lore: vec!["&#33EEBBSince: &#BBFFDD%added-date%".to_owned()],
            ..GuiItemTemplate::default()
        }),
        items: vec![
            GuiItemTemplate {
                key: "filler".to_owned(),
                material: filler_mat.to_owned(),
                name: " ".to_owned(),
                slots: default_border_5rows(),
                ..GuiItemTemplate::default()
            },
            default_item("add", 0, "NAME_TAG", "&#33EEBB&lAdd Player", &[]),
            default_item("back", 8, "BARRIER", "&#33EEBB&lBack", &["[BACK]"]),
            default_item("previous-page", 39, "ARROW", "&#33EEBB&lPrevious Page", &["[PAGE] previous"]),
            default_item("refresh", 40, "SUNFLOWER", "&#33EEBB&lRefresh", &["[REFRESH]"]),
            default_item("next-page", 41, "ARROW", "&#33EEBB&lNext Page", &["[PAGE] next"]),
        ],
    }
}

// ============================================================================
// Formatting & YAML Helpers
// ============================================================================

/// Formats mixed MiniMessage (`<gradient:...>`, `<#33CCBB>`, `<white>`, `<b>`) and legacy
/// (`&#33EEBB`, `&7`, `&l`, `&n`, `&r`) AxPlayerWarps strings into a Soulshale [`Text`].
#[must_use]
pub fn format_text(raw: &str) -> Text {
    let has_mini = raw.contains('<') && raw.contains('>');
    if !has_mini {
        return Text::legacy(raw);
    }
    let converted = legacy_codes_to_minimessage(raw);
    Text::mini(&converted)
}

/// Converts legacy `&` / `&#RRGGBB` formatting tokens to MiniMessage tags while preserving
/// existing MiniMessage tags untouched.
#[must_use]
pub fn legacy_codes_to_minimessage(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 32);
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if (ch == '&' || ch == '§') && i + 1 < chars.len() {
            let next = chars[i + 1];
            if next == '#' && i + 7 < chars.len() {
                let hex: String = chars[i + 2..i + 8].iter().collect();
                if hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    out.push_str("<#");
                    out.push_str(&hex);
                    out.push('>');
                    i += 8;
                    continue;
                }
            }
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
            if let Some(mm) = tag {
                out.push_str(mm);
                i += 2;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

/// Formats a floating-point currency value cleanly (`100.0 -> "100"`, `12.5 -> "12.5"`).
#[must_use]
pub fn format_number_clean(val: f64) -> String {
    if (val - val.round()).abs() < 1e-6 {
        format!("{:.0}", val.round())
    } else {
        let s = format!("{val:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

/// Converts common Java `SimpleDateFormat` patterns to `chrono` strftime tokens.
#[must_use]
pub fn java_date_format_to_strftime(pattern: &str) -> String {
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

/// Builds a concise display summary for a [`WarpStats`] snapshot (used in `/pw list`).
#[must_use]
pub fn compact_rating_label(stats: &WarpStats) -> String {
    if stats.rating_count == 0 {
        "unrated".to_owned()
    } else {
        format!("{:.1}★ ({})", stats.rating_avg, stats.rating_count)
    }
}

fn yaml_path<'a>(root: &'a YamlValue, path: &[&str]) -> Option<&'a YamlValue> {
    let mut cur = root;
    for &seg in path {
        cur = cur.get(seg)?;
    }
    Some(cur)
}

fn yaml_str(root: &YamlValue, path: &[&str]) -> Option<String> {
    match yaml_path(root, path)? {
        YamlValue::String(s) => Some(s.clone()),
        YamlValue::Number(n) => Some(n.to_string()),
        YamlValue::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn yaml_bool(root: &YamlValue, path: &[&str]) -> Option<bool> {
    yaml_path(root, path)?.as_bool()
}

fn yaml_u64(root: &YamlValue, path: &[&str]) -> Option<u64> {
    yaml_path(root, path)?.as_u64()
}

fn yaml_i64(root: &YamlValue, path: &[&str]) -> Option<i64> {
    yaml_path(root, path)?.as_i64()
}

fn yaml_f64(root: &YamlValue, path: &[&str]) -> Option<f64> {
    yaml_path(root, path)?.as_f64()
}

fn yaml_str_list(root: &YamlValue, path: &[&str]) -> Option<Vec<String>> {
    let seq = yaml_path(root, path)?.as_sequence()?;
    Some(
        seq.iter()
            .filter_map(|v| match v {
                YamlValue::String(s) => Some(s.clone()),
                YamlValue::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .collect(),
    )
}
