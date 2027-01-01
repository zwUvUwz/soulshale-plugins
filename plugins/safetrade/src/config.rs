//! Direct YAML configuration compatibility with sibling `../AxTrade/` (`config.yml`,
//! `currencies.yml`, `guis.yml`, `lang.yml`, `toggled.yml`).

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_yaml::Value;

use crate::error::TradeResult;

/// Complete bundle of AxTrade-compatible YAML configs and persistent toggle state.
#[derive(Clone, Debug)]
pub struct ConfigBundle {
    /// Directory from which configs were loaded.
    pub source_dir: PathBuf,
    /// Parsed `config.yml`.
    pub config: MainConfig,
    /// Parsed `currencies.yml`.
    pub currencies: CurrenciesConfig,
    /// Parsed `guis.yml`.
    pub gui: GuiConfig,
    /// Parsed `lang.yml`.
    pub lang: LangConfig,
    /// Non-fatal parse warnings collected during load.
    pub warnings: Vec<String>,
}

impl ConfigBundle {
    /// Resolves the config directory, preferring sibling `../AxTrade/` when present.
    #[must_use]
    pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
        if data_dir.join("config.yml").is_file() {
            return data_dir.to_path_buf();
        }
        if let Some(parent) = data_dir.parent() {
            let sibling = parent.join("AxTrade");
            if sibling.is_dir() && sibling.join("config.yml").is_file() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Loads all YAML files from `dir` with safe defaults for any missing optional fields.
    pub fn load_from_dir(dir: &Path) -> TradeResult<Self> {
        let mut warnings = Vec::new();
        let config = load_yaml_or_default(dir.join("config.yml"), &mut warnings, MainConfig::from_yaml);
        let currencies = load_yaml_or_default(
            dir.join("currencies.yml"),
            &mut warnings,
            CurrenciesConfig::from_yaml,
        );
        let gui = load_yaml_or_default(dir.join("guis.yml"), &mut warnings, GuiConfig::from_yaml);
        let lang = load_yaml_or_default(dir.join("lang.yml"), &mut warnings, LangConfig::from_yaml);
        Ok(Self {
            source_dir: dir.to_path_buf(),
            config,
            currencies,
            gui,
            lang,
            warnings,
        })
    }

    /// Returns `prefix` + `message` with basic legacy color normalization.
    #[must_use]
    pub fn prefixed(&self, msg: &str) -> String {
        format!("{}{}", self.config.prefix, msg)
    }
}

fn load_yaml_or_default<T: Default>(
    path: PathBuf,
    warnings: &mut Vec<String>,
    parser: fn(&str) -> TradeResult<T>,
) -> T {
    if !path.is_file() {
        warnings.push(format!("missing config file {}, using defaults", path.display()));
        return T::default();
    }
    match std::fs::read_to_string(&path) {
        Ok(raw) => match parser(&raw) {
            Ok(val) => val,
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

/// Wildcard-enabled blacklist rule from `config.yml -> blacklist-items`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BlacklistItemRule {
    /// Optional material id (case-insensitive, e.g. `BARRIER`).
    pub material: Option<String>,
    /// Optional custom model data integer.
    pub custom_model_data: Option<i32>,
    /// Optional wildcard name pattern (`exact`, `prefix*`, `*suffix`, `*contains*`).
    pub name: Option<String>,
}

impl BlacklistItemRule {
    /// Returns `true` when the given item attributes match this blacklist rule.
    #[must_use]
    pub fn matches(&self, material: &str, custom_model_data: Option<i32>, display_name: &str) -> bool {
        let mut any_constraint = false;
        if let Some(ref m) = self.material {
            any_constraint = true;
            let norm_rule = m.trim().strip_prefix("minecraft:").unwrap_or(m.trim());
            let norm_item = material
                .trim()
                .strip_prefix("minecraft:")
                .unwrap_or(material.trim());
            if !norm_rule.eq_ignore_ascii_case(norm_item) {
                return false;
            }
        }
        if let Some(cmd) = self.custom_model_data {
            any_constraint = true;
            if custom_model_data != Some(cmd) {
                return false;
            }
        }
        if let Some(ref pat) = self.name {
            any_constraint = true;
            if !wildcard_match_ci(pat, display_name) {
                return false;
            }
        }
        any_constraint
    }
}

/// Case-insensitive wildcard matcher supporting `exact`, `prefix*`, `*suffix`, and `*contains*`.
#[must_use]
pub fn wildcard_match_ci(pattern: &str, text: &str) -> bool {
    let p = pattern.trim().to_ascii_lowercase();
    let t = text.to_ascii_lowercase();
    let starts = p.starts_with('*');
    let ends = p.ends_with('*');
    let core = p.trim_matches('*');
    if core.is_empty() {
        return starts || ends || t.is_empty();
    }
    match (starts, ends) {
        (true, true) => t.contains(core),
        (true, false) => t.ends_with(core),
        (false, true) => t.starts_with(core),
        (false, false) => t == core,
    }
}

/// Abort triggers from `config.yml -> abort`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AbortConfig {
    /// Abort trade when a player moves while trading.
    pub move_abort: bool,
    /// Abort trade when a player interacts while trading.
    pub interact_abort: bool,
    /// Abort trade when a player runs a command while trading.
    pub command_abort: bool,
}

impl Default for AbortConfig {
    fn default() -> Self {
        Self {
            move_abort: true,
            interact_abort: true,
            command_abort: true,
        }
    }
}

/// Number formatting options from `config.yml -> number-formatting`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NumberFormatConfig {
    /// `0` formatted, `1` short (`1K`), `2` raw.
    pub mode: u8,
}

/// Parsed representation of `AxTrade/config.yml`.
#[derive(Clone, Debug)]
pub struct MainConfig {
    /// Chat message prefix.
    pub prefix: String,
    /// Language code (e.g. `en_US`).
    pub language: String,
    /// Command aliases (e.g. `axtrade`, `trade`).
    pub command_aliases: Vec<String>,
    /// Anti-scam countdown seconds after both players confirm.
    pub trade_confirm_seconds: u64,
    /// Request expiry seconds.
    pub trade_request_expire_seconds: u64,
    /// Max allowed distance in blocks (`-1` to disable).
    pub trade_max_distance: f64,
    /// Whether shift + right click on another player sends a trade request.
    pub shift_click_send_request: bool,
    /// Whether trade summaries are sent to both players on completion.
    pub enable_trade_summaries: bool,
    /// Whether to block adding more items if partner's inventory would overflow.
    pub prevent_adding_items_when_inventory_full: bool,
    /// Whether same-IP trading is disallowed.
    pub disallow_same_ip_trade: bool,
    /// If true, accept button keeps stack size 1 during countdown.
    pub static_accept_item_amount: bool,
    /// Number formatting config.
    pub number_formatting: NumberFormatConfig,
    /// Lowercase disallowed gamemode names.
    pub disallowed_gamemodes: HashSet<String>,
    /// Lowercase blacklisted world names.
    pub blacklisted_worlds: HashSet<String>,
    /// Blacklisted item rules.
    pub blacklist_items: Vec<BlacklistItemRule>,
    /// Abort triggers while trading.
    pub abort: AbortConfig,
    /// Safety kill-switch flag.
    pub enable_safety: bool,
}

impl Default for MainConfig {
    fn default() -> Self {
        let mut disallowed_gamemodes = HashSet::new();
        disallowed_gamemodes.insert("spectator".to_owned());
        Self {
            prefix: "<gradient:#00FFDD:#55FFFF><b>SafeTrade</b></gradient> &7» ".to_owned(),
            language: "en_US".to_owned(),
            command_aliases: vec![
                "trade".to_owned(),
                "tradeadmin".to_owned(),
                "st".to_owned(),
                "safetrade".to_owned(),
            ],
            trade_confirm_seconds: 5,
            trade_request_expire_seconds: 60,
            trade_max_distance: 10.0,
            shift_click_send_request: true,
            enable_trade_summaries: true,
            prevent_adding_items_when_inventory_full: true,
            disallow_same_ip_trade: false,
            static_accept_item_amount: false,
            number_formatting: NumberFormatConfig::default(),
            disallowed_gamemodes,
            blacklisted_worlds: HashSet::new(),
            blacklist_items: Vec::new(),
            abort: AbortConfig::default(),
            enable_safety: true,
        }
    }
}

impl MainConfig {
    /// Parses `config.yml` from YAML text.
    pub fn from_yaml(raw: &str) -> TradeResult<Self> {
        let root: Value = serde_yaml::from_str(raw)?;
        let mut cfg = Self::default();
        if let Some(s) = get_str(&root, "prefix") {
            cfg.prefix = s;
        }
        if let Some(s) = get_str(&root, "language") {
            cfg.language = s;
        }
        if let Some(list) = get_str_vec(&root, "command-aliases")
            && !list.is_empty()
        {
            cfg.command_aliases = list;
        }
        if let Some(n) = get_u64(&root, "trade-confirm-seconds") {
            cfg.trade_confirm_seconds = n.max(1);
        }
        if let Some(n) = get_u64(&root, "trade-request-expire-seconds") {
            cfg.trade_request_expire_seconds = n.max(1);
        }
        if let Some(d) = get_f64(&root, "trade-max-distance") {
            cfg.trade_max_distance = d;
        }
        if let Some(b) = get_bool(&root, "shift-click-send-request") {
            cfg.shift_click_send_request = b;
        }
        if let Some(b) = get_bool(&root, "enable-trade-summaries") {
            cfg.enable_trade_summaries = b;
        }
        if let Some(b) = get_bool(&root, "prevent-adding-items-when-inventory-full") {
            cfg.prevent_adding_items_when_inventory_full = b;
        }
        if let Some(b) = get_bool(&root, "disallow-same-ip-trade") {
            cfg.disallow_same_ip_trade = b;
        }
        if let Some(b) = get_bool(&root, "static-accept-item-amount") {
            cfg.static_accept_item_amount = b;
        }
        if let Some(nf) = root.get("number-formatting")
            && let Some(m) = get_u64(nf, "mode")
        {
            cfg.number_formatting.mode = m.min(2) as u8;
        }
        if let Some(list) = get_str_vec(&root, "disallowed-gamemodes") {
            cfg.disallowed_gamemodes = list
                .into_iter()
                .map(|s| s.trim().to_ascii_lowercase())
                .collect();
        }
        if let Some(list) = get_str_vec(&root, "blacklisted-worlds") {
            cfg.blacklisted_worlds = list
                .into_iter()
                .map(|s| s.trim().to_ascii_lowercase())
                .collect();
        }
        if let Some(Value::Sequence(items)) = root.get("blacklist-items") {
            cfg.blacklist_items = items
                .iter()
                .filter_map(|v| {
                    let material = get_str(v, "material").or_else(|| get_str(v, "type"));
                    let custom_model_data = get_i64(v, "custom-model-data").map(|n| n as i32);
                    let name = get_str(v, "name");
                    if material.is_none() && custom_model_data.is_none() && name.is_none() {
                        None
                    } else {
                        Some(BlacklistItemRule {
                            material,
                            custom_model_data,
                            name,
                        })
                    }
                })
                .collect();
        }
        if let Some(ab) = root.get("abort") {
            if let Some(b) = get_bool(ab, "move") {
                cfg.abort.move_abort = b;
            }
            if let Some(b) = get_bool(ab, "interact") {
                cfg.abort.interact_abort = b;
            }
            if let Some(b) = get_bool(ab, "command") {
                cfg.abort.command_abort = b;
            }
        }
        if let Some(b) = get_bool(&root, "enable-safety") {
            cfg.enable_safety = b;
        }
        Ok(cfg)
    }

    /// Returns `true` if `world` is blacklisted for trading.
    #[must_use]
    pub fn is_world_blacklisted(&self, world: &str) -> bool {
        self.blacklisted_worlds
            .contains(&world.trim().to_ascii_lowercase())
    }

    /// Returns `true` if `gamemode` is disallowed for trading.
    #[must_use]
    pub fn is_gamemode_disallowed(&self, gamemode: &str) -> bool {
        self.disallowed_gamemodes
            .contains(&gamemode.trim().to_ascii_lowercase())
    }

    /// Returns `true` if an item matches any configured blacklist rule.
    #[must_use]
    pub fn is_item_blacklisted(
        &self,
        material: &str,
        custom_model_data: Option<i32>,
        display_name: &str,
    ) -> bool {
        self.blacklist_items
            .iter()
            .any(|rule| rule.matches(material, custom_model_data, display_name))
    }
}

/// Single tiered tax bracket (`up_to: null` = open-ended top tier).
#[derive(Clone, Debug, PartialEq)]
pub struct TaxBracket {
    /// Upper threshold of this bracket (inclusive); `None` = no upper cap.
    pub up_to: Option<f64>,
    /// Tax rate percentage (`0.0..=100.0`).
    pub rate: f64,
}

/// Tax strategy across brackets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TaxMode {
    /// Marginal brackets (slice inside each tier taxed at that tier's rate).
    #[default]
    Progressive,
    /// Whole transfer taxed at the matched tier's rate.
    FlatTier,
}

/// Currency entry from `currencies.yml`.
#[derive(Clone, Debug, PartialEq)]
pub struct CurrencyEntry {
    /// Canonical id (e.g. `Vault`, `PlayerPoints`, `Experience`).
    pub id: String,
    /// Display name used in summaries/messages.
    pub name: String,
    /// Whether this currency is enabled.
    pub register: bool,
    /// Legacy flat tax percentage (`0.0..=100.0`) used when `tax_brackets` is empty.
    pub tax_percent: f64,
    /// Bracket strategy (`progressive` | `flat_tier`).
    pub tax_mode: TaxMode,
    /// Optional per-currency tiered tax brackets.
    pub tax_brackets: Vec<TaxBracket>,
    /// Optional minimum required amount before a player can confirm.
    pub required_amount: f64,
}

/// Parsed representation of `AxTrade/currencies.yml`.
#[derive(Clone, Debug, Default)]
pub struct CurrenciesConfig {
    /// Map of lowercase currency id -> entry.
    pub entries: BTreeMap<String, CurrencyEntry>,
}

impl CurrenciesConfig {
    /// Parses `currencies.yml`.
    pub fn from_yaml(raw: &str) -> TradeResult<Self> {
        let root: Value = serde_yaml::from_str(raw)?;
        let mut entries = BTreeMap::new();
        if let Some(Value::Mapping(map)) = root.get("currencies") {
            for (k, v) in map {
                let Some(id) = k.as_str() else {
                    continue;
                };
                let register = get_bool(v, "register").unwrap_or(false);
                let name = get_str(v, "name").unwrap_or_else(|| id.to_ascii_lowercase());
                let tax_percent = get_f64(v, "tax").unwrap_or(0.0).clamp(0.0, 100.0);
                let tax_mode = match get_str(v, "tax_mode")
                    .unwrap_or_default()
                    .trim()
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "flat" | "flat_tier" => TaxMode::FlatTier,
                    _ => TaxMode::Progressive,
                };
                let mut tax_brackets = Vec::new();
                if let Some(Value::Sequence(seq)) = v.get("tax_brackets") {
                    for item in seq {
                        let up_to = item.get("up_to").and_then(|u| match u {
                            Value::Null => None,
                            other => other.as_f64(),
                        });
                        let rate = get_f64(item, "rate").unwrap_or(0.0).clamp(0.0, 100.0);
                        tax_brackets.push(TaxBracket { up_to, rate });
                    }
                }
                let required_amount = get_f64(v, "required").unwrap_or(0.0).max(0.0);
                entries.insert(
                    id.to_ascii_lowercase(),
                    CurrencyEntry {
                        id: id.to_owned(),
                        name,
                        register,
                        tax_percent,
                        tax_mode,
                        tax_brackets,
                        required_amount,
                    },
                );
            }
        }
        Ok(Self { entries })
    }

    /// Looks up a currency entry by id (case-insensitive).
    #[must_use]
    pub fn find(&self, id: &str) -> Option<&CurrencyEntry> {
        self.entries.get(&id.trim().to_ascii_lowercase())
    }

    /// Returns display name for a currency id.
    #[must_use]
    pub fn display_name(&self, id: &str) -> String {
        self.find(id)
            .map(|e| e.name.clone())
            .unwrap_or_else(|| id.to_ascii_lowercase())
    }

    /// Computes `(after_tax, fee)` for a currency transfer, supporting tiered brackets per currency.
    #[must_use]
    pub fn apply_tax(&self, id: &str, gross: f64) -> (f64, f64) {
        if gross <= 0.0 || !gross.is_finite() {
            return (0.0, 0.0);
        }
        let Some(entry) = self.find(id) else {
            return (gross, 0.0);
        };
        let fee = if entry.tax_brackets.is_empty() {
            (gross * entry.tax_percent / 100.0).max(0.0)
        } else {
            match entry.tax_mode {
                TaxMode::FlatTier => {
                    let rate = entry
                        .tax_brackets
                        .iter()
                        .find(|b| b.up_to.is_none_or(|cap| gross <= cap))
                        .map_or(0.0, |b| b.rate);
                    (gross * rate / 100.0).max(0.0)
                }
                TaxMode::Progressive => {
                    let mut prev_cap = 0.0_f64;
                    let mut sum = 0.0_f64;
                    for b in &entry.tax_brackets {
                        let upper = b.up_to.unwrap_or(f64::INFINITY);
                        if gross <= prev_cap {
                            break;
                        }
                        let slice = (gross.min(upper) - prev_cap).max(0.0);
                        sum += slice * b.rate / 100.0;
                        if upper.is_infinite() {
                            break;
                        }
                        prev_cap = upper;
                    }
                    sum.max(0.0)
                }
            }
        };
        let clamped_fee = fee.min(gross);
        ((gross - clamped_fee).max(0.0), clamped_fee)
    }

    /// Returns minimum required amount for a currency id.
    #[must_use]
    pub fn required_amount(&self, id: &str) -> f64 {
        self.find(id).map_or(0.0, |e| e.required_amount)
    }
}

/// Configured GUI button template in `guis.yml`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GuiButton {
    /// GUI slot index (`0..54`).
    pub slot: u32,
    /// Optional linked currency id (`Vault`, `PlayerPoints`, `Experience`).
    pub currency: Option<String>,
    /// Material id (e.g. `GOLD_NUGGET`).
    pub material: String,
    /// Display name template.
    pub name: String,
    /// Lore line templates.
    pub lore: Vec<String>,
}

/// Confirm button template (`accept` / `cancel` states).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfirmButtonPair {
    /// Slot index.
    pub slot: u32,
    /// State when not yet confirmed.
    pub accept: GuiButton,
    /// State when confirmed.
    pub cancel: GuiButton,
}

/// Decorative item entry (e.g. center divider glass panes).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DecorationEntry {
    /// Slots populated with this decoration item.
    pub slots: Vec<u32>,
    /// Material id.
    pub material: String,
    /// Display name.
    pub name: String,
}

/// Parsed representation of `AxTrade/guis.yml`.
#[derive(Clone, Debug)]
pub struct GuiConfig {
    /// Inventory title template (`%player%`, `%own-status%`, `%partner-status%`).
    pub title: String,
    /// Number of rows (`1..=6`, default `6`).
    pub rows: u32,
    /// Left-side editable offer slots (matching partner order).
    pub own_slots: Vec<u32>,
    /// Right-side read-only partner offer slots.
    pub partner_slots: Vec<u32>,
    /// Player's own confirm/cancel toggle button.
    pub own_confirm: ConfirmButtonPair,
    /// Partner's read-only status indicator button.
    pub partner_confirm: ConfirmButtonPair,
    /// Player's clickable currency buttons.
    pub own_currencies: Vec<GuiButton>,
    /// Partner's read-only currency display buttons.
    pub partner_currencies: Vec<GuiButton>,
    /// Divider/decoration items.
    pub decorations: Vec<DecorationEntry>,
}

impl Default for GuiConfig {
    fn default() -> Self {
        let own_slots = expand_slot_ranges(&[
            "9-12".to_owned(),
            "18-21".to_owned(),
            "27-30".to_owned(),
            "36-39".to_owned(),
            "45-48".to_owned(),
        ]);
        let partner_slots = expand_slot_ranges(&[
            "14-17".to_owned(),
            "23-26".to_owned(),
            "32-35".to_owned(),
            "41-44".to_owned(),
            "50-53".to_owned(),
        ]);
        Self {
            title: "&0Trading with: %player%".to_owned(),
            rows: 6,
            own_slots,
            partner_slots,
            own_confirm: ConfirmButtonPair {
                slot: 0,
                accept: GuiButton {
                    slot: 0,
                    currency: None,
                    material: "RED_CONCRETE".to_owned(),
                    name: "&#00ffdd&lACCEPT TRADE".to_owned(),
                    lore: vec!["&7Click to confirm trade".to_owned()],
                },
                cancel: GuiButton {
                    slot: 0,
                    currency: None,
                    material: "LIME_CONCRETE".to_owned(),
                    name: "&#00ffdd&lCANCEL CONFIRMATION".to_owned(),
                    lore: vec!["&7Click to cancel confirmation".to_owned()],
                },
            },
            partner_confirm: ConfirmButtonPair {
                slot: 8,
                accept: GuiButton {
                    slot: 8,
                    currency: None,
                    material: "RED_CONCRETE".to_owned(),
                    name: "&#00ffdd&lWAITING FOR OTHER PLAYER".to_owned(),
                    lore: vec!["&7%partner-name% has not confirmed yet".to_owned()],
                },
                cancel: GuiButton {
                    slot: 8,
                    currency: None,
                    material: "LIME_CONCRETE".to_owned(),
                    name: "&#00ffdd&lWAITING".to_owned(),
                    lore: vec!["&7%partner-name% has confirmed".to_owned()],
                },
            },
            own_currencies: vec![
                GuiButton {
                    slot: 2,
                    currency: Some("Vault".to_owned()),
                    material: "GOLD_NUGGET".to_owned(),
                    name: "&#00ffdd&lMONEY".to_owned(),
                    lore: vec![
                        "&7Your offer".to_owned(),
                        "&fAmount: &#00ffdd%amount%$".to_owned(),
                    ],
                },
                GuiButton {
                    slot: 3,
                    currency: Some("Experience".to_owned()),
                    material: "EXPERIENCE_BOTTLE".to_owned(),
                    name: "&#00ffdd&lEXPERIENCE".to_owned(),
                    lore: vec![
                        "&7Your offer".to_owned(),
                        "&fAmount: &#00ffdd%amount% EXP".to_owned(),
                    ],
                },
            ],
            partner_currencies: vec![
                GuiButton {
                    slot: 6,
                    currency: Some("Vault".to_owned()),
                    material: "GOLD_NUGGET".to_owned(),
                    name: "&#00ffdd&lMONEY".to_owned(),
                    lore: vec![
                        "&7%partner-name%'s offer".to_owned(),
                        "&fAmount: &#00ffdd%amount%$".to_owned(),
                    ],
                },
                GuiButton {
                    slot: 5,
                    currency: Some("Experience".to_owned()),
                    material: "EXPERIENCE_BOTTLE".to_owned(),
                    name: "&#00ffdd&lEXPERIENCE".to_owned(),
                    lore: vec![
                        "&7%partner-name%'s offer".to_owned(),
                        "&fAmount: &#00ffdd%amount% EXP".to_owned(),
                    ],
                },
            ],
            decorations: vec![DecorationEntry {
                slots: vec![4, 13, 22, 31, 40, 49],
                material: "LIGHT_BLUE_STAINED_GLASS_PANE".to_owned(),
                name: " ".to_owned(),
            }],
        }
    }
}

impl GuiConfig {
    /// Parses `guis.yml`.
    pub fn from_yaml(raw: &str) -> TradeResult<Self> {
        let root: Value = serde_yaml::from_str(raw)?;
        let mut gui = Self::default();
        if let Some(s) = get_str(&root, "title") {
            gui.title = s;
        }
        if let Some(r) = get_u64(&root, "rows") {
            gui.rows = (r as u32).clamp(1, 6);
        }
        if let Some(ranges) = get_str_vec(&root, "own-slots") {
            let expanded = expand_slot_ranges(&ranges);
            if !expanded.is_empty() {
                gui.own_slots = expanded;
            }
        }
        if let Some(ranges) = get_str_vec(&root, "partner-slots") {
            let expanded = expand_slot_ranges(&ranges);
            if !expanded.is_empty() {
                gui.partner_slots = expanded;
            }
        }
        if let Some(own) = root.get("own") {
            if let Some(cp) = parse_confirm_pair(own.get("confirm-item")) {
                gui.own_confirm = cp;
            }
            let currencies = parse_currency_buttons(own);
            if !currencies.is_empty() {
                gui.own_currencies = currencies;
            }
        }
        if let Some(partner) = root.get("partner") {
            if let Some(cp) = parse_confirm_pair(partner.get("confirm-item")) {
                gui.partner_confirm = cp;
            }
            let currencies = parse_currency_buttons(partner);
            if !currencies.is_empty() {
                gui.partner_currencies = currencies;
            }
        }
        if let Some(Value::Mapping(map)) = root.as_mapping().map(|_| &root) {
            let mut decorations = Vec::new();
            for (k, v) in map {
                let Some(key) = k.as_str() else {
                    continue;
                };
                if matches!(
                    key,
                    "title" | "rows" | "own-slots" | "partner-slots" | "own" | "partner" | "version"
                ) {
                    continue;
                }
                if let Some(slots) = get_u32_list(v, "slot")
                    && let Some(material) = get_str(v, "material")
                {
                    decorations.push(DecorationEntry {
                        slots,
                        material,
                        name: get_str(v, "name").unwrap_or_else(|| " ".to_owned()),
                    });
                }
            }
            if !decorations.is_empty() {
                gui.decorations = decorations;
            }
        }
        Ok(gui)
    }
}

fn parse_confirm_pair(val: Option<&Value>) -> Option<ConfirmButtonPair> {
    let v = val?;
    let slot = get_u64(v, "slot")? as u32;
    let accept = parse_button(v.get("accept")?, slot, None);
    let cancel = parse_button(v.get("cancel")?, slot, None);
    Some(ConfirmButtonPair {
        slot,
        accept,
        cancel,
    })
}

fn parse_currency_buttons(section: &Value) -> Vec<GuiButton> {
    let mut out = Vec::new();
    let Some(map) = section.as_mapping() else {
        return out;
    };
    for (k, v) in map {
        let Some(key) = k.as_str() else {
            continue;
        };
        if key == "confirm-item" {
            continue;
        }
        if let Some(currency) = get_str(v, "currency")
            && let Some(slot) = get_u64(v, "slot")
        {
            out.push(parse_button(v, slot as u32, Some(currency)));
        }
    }
    out.sort_by_key(|b| b.slot);
    out
}

fn parse_button(v: &Value, slot: u32, currency: Option<String>) -> GuiButton {
    GuiButton {
        slot,
        currency,
        material: get_str(v, "material").unwrap_or_else(|| "STONE".to_owned()),
        name: get_str(v, "name").unwrap_or_default(),
        lore: get_str_vec(v, "lore").unwrap_or_default(),
    }
}

/// Expands AxTrade slot ranges like `"9-12"` or `"13"` into individual slot indices.
#[must_use]
pub fn expand_slot_ranges(entries: &[String]) -> Vec<u32> {
    let mut out = Vec::new();
    for entry in entries {
        let trimmed = entry.trim();
        if let Some((start_s, end_s)) = trimmed.split_once('-') {
            if let (Ok(start), Ok(end)) = (
                start_s.trim().parse::<u32>(),
                end_s.trim().parse::<u32>(),
            ) {
                let (lo, hi) = if start <= end {
                    (start, end)
                } else {
                    (end, start)
                };
                for s in lo..=hi {
                    if s < 54 {
                        out.push(s);
                    }
                }
            }
        } else if let Ok(single) = trimmed.parse::<u32>()
            && single < 54
        {
            out.push(single);
        }
    }
    out
}

/// Parsed representation of `AxTrade/lang.yml`.
#[derive(Clone, Debug, Default)]
pub struct LangConfig {
    /// Flat dotted map of localized strings.
    pub strings: BTreeMap<String, String>,
    /// Help lines for players.
    pub player_help: Vec<String>,
    /// Help lines for admins.
    pub admin_help: Vec<String>,
}

impl LangConfig {
    /// Parses `lang.yml`.
    pub fn from_yaml(raw: &str) -> TradeResult<Self> {
        let root: Value = serde_yaml::from_str(raw)?;
        let mut strings = BTreeMap::new();
        flatten_yaml(&root, "", &mut strings);
        let player_help = get_str_vec(&root, "player-help").unwrap_or_default();
        let admin_help = get_str_vec(&root, "admin-help").unwrap_or_default();
        Ok(Self {
            strings,
            player_help,
            admin_help,
        })
    }

    /// Gets a localized message by dotted key and applies `%placeholder%` replacements.
    #[must_use]
    pub fn get(&self, key: &str, replacements: &[(&str, &str)]) -> String {
        let mut msg = self
            .strings
            .get(key)
            .cloned()
            .unwrap_or_else(|| key.to_owned());
        for (k, v) in replacements {
            msg = msg.replace(k, v);
        }
        msg
    }
}

fn flatten_yaml(val: &Value, prefix: &str, out: &mut BTreeMap<String, String>) {
    match val {
        Value::Mapping(map) => {
            for (k, v) in map {
                let Some(ks) = k.as_str() else {
                    continue;
                };
                let next = if prefix.is_empty() {
                    ks.to_owned()
                } else {
                    format!("{prefix}.{ks}")
                };
                flatten_yaml(v, &next, out);
            }
        }
        Value::String(s) => {
            out.insert(prefix.to_owned(), s.clone());
        }
        _ => {}
    }
}

/// Persistent `toggled.yml` store (players who disabled incoming trade requests).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ToggledFile {
    /// Canonical hyphenated UUID strings of players with trades disabled.
    #[serde(default)]
    pub toggled: Vec<String>,
}

impl ToggledFile {
    /// Loads `toggled.yml` from disk (returns empty if missing).
    #[must_use]
    pub fn load(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        serde_yaml::from_str::<Self>(&raw).unwrap_or_default()
    }

    /// Atomically persists `toggled.yml` to disk via temp file rename.
    pub fn save(&self, path: &Path) -> TradeResult<()> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let body = serde_yaml::to_string(self)?;
        let tmp = path.with_extension("yml.tmp");
        std::fs::write(&tmp, body)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

/// Formats a numeric amount cleanly according to `config.number_formatting.mode`.
#[must_use]
pub fn format_amount(amount: f64, mode: u8) -> String {
    if !amount.is_finite() {
        return "0".to_owned();
    }
    match mode {
        1 => {
            let abs = amount.abs();
            if abs >= 1_000_000_000.0 {
                format!("{:.2}B", amount / 1_000_000_000.0)
            } else if abs >= 1_000_000.0 {
                format!("{:.2}M", amount / 1_000_000.0)
            } else if abs >= 1_000.0 {
                format!("{:.2}K", amount / 1_000.0)
            } else {
                trim_trailing_zeros(format!("{amount:.2}"))
            }
        }
        2 => format!("{amount}"),
        _ => {
            let raw = trim_trailing_zeros(format!("{amount:.2}"));
            let (int_part, frac_part) = match raw.split_once('.') {
                Some((i, f)) => (i, Some(f)),
                None => (raw.as_str(), None),
            };
            let neg = int_part.starts_with('-');
            let digits = int_part.trim_start_matches('-');
            let mut with_commas = String::with_capacity(digits.len() + digits.len() / 3 + 1);
            if neg {
                with_commas.push('-');
            }
            for (idx, ch) in digits.chars().enumerate() {
                if idx > 0 && (digits.len() - idx).is_multiple_of(3) {
                    with_commas.push(',');
                }
                with_commas.push(ch);
            }
            if let Some(f) = frac_part {
                with_commas.push('.');
                with_commas.push_str(f);
            }
            with_commas
        }
    }
}

fn trim_trailing_zeros(mut s: String) -> String {
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    s
}

/// Converts a subset of AxTrade MiniMessage/hex/legacy color tags into legacy `§` codes.
#[must_use]
pub fn format_text(input: &str) -> String {
    let mut out = input.to_owned();
    // Strip common gradient tags while keeping inner text readable.
    while let Some(start) = out.find("<gradient:") {
        if let Some(end) = out[start..].find('>') {
            out.replace_range(start..=start + end, "&b");
        } else {
            break;
        }
    }
    out = out
        .replace("</gradient>", "")
        .replace("<b>", "&l")
        .replace("</b>", "&r")
        .replace("<white>", "&f")
        .replace("<gray>", "&7")
        .replace("<#22FFDD>", "&b")
        .replace("<#77FFFF>", "&b")
        .replace("<#DDDDDD>", "&7");
    // Collapse &#RRGGBB hex codes to closest legacy color code for clean display.
    let mut cleaned = String::with_capacity(out.len());
    let bytes = out.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&'
            && i + 7 < bytes.len()
            && bytes[i + 1] == b'#'
            && bytes[i + 2..i + 8].iter().all(|b| b.is_ascii_hexdigit())
        {
            cleaned.push_str("&b");
            i += 8;
        } else if let Some(ch) = out[i..].chars().next() {
            cleaned.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    cleaned
}

fn get_str(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(ToOwned::to_owned)
}

fn get_bool(v: &Value, key: &str) -> Option<bool> {
    v.get(key).and_then(Value::as_bool)
}

fn get_u64(v: &Value, key: &str) -> Option<u64> {
    v.get(key).and_then(|x| {
        x.as_u64()
            .or_else(|| x.as_i64().and_then(|n| u64::try_from(n).ok()))
    })
}

fn get_i64(v: &Value, key: &str) -> Option<i64> {
    v.get(key).and_then(Value::as_i64)
}

fn get_f64(v: &Value, key: &str) -> Option<f64> {
    v.get(key)
        .and_then(|x| x.as_f64().or_else(|| x.as_i64().map(|n| n as f64)))
}

fn get_str_vec(v: &Value, key: &str) -> Option<Vec<String>> {
    match v.get(key)? {
        Value::Sequence(seq) => Some(
            seq.iter()
                .filter_map(|x| match x {
                    Value::String(s) => Some(s.clone()),
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                })
                .collect(),
        ),
        Value::String(s) => Some(vec![s.clone()]),
        _ => None,
    }
}

fn get_u32_list(v: &Value, key: &str) -> Option<Vec<u32>> {
    match v.get(key)? {
        Value::Sequence(seq) => Some(
            seq.iter()
                .filter_map(|x| x.as_u64().and_then(|n| u32::try_from(n).ok()))
                .collect(),
        ),
        Value::Number(n) => n.as_u64().and_then(|x| u32::try_from(x).ok()).map(|x| vec![x]),
        _ => None,
    }
}
