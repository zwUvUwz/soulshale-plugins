//! Direct YAML compatibility layer for `EconomyShopGUI-Premium`.
//!
//! Reads sibling `../EconomyShopGUI-Premium/` (falling back to `data_dir()`):
//! - `config.yml`
//! - `LanguageFiles/lang-*.yml`
//! - All `sections/*.yml`
//! - All `shops/*.yml`

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use serde_yaml::Value;

use crate::error::{ShopError, ShopResult};
use crate::text::pretty_material_name;

/// Currency backend for a shop section or item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CurrencyKind {
    /// Default Vault economy (`soulshale_plugin::services::Economy`).
    Vault,
    /// `PlayerPoints` via `pointledger.v1`.
    PlayerPoints,
    /// Vanilla experience points.
    Exp,
    /// Vanilla experience levels.
    Levels,
    /// Custom/external currency identifier preserved from config.
    Other(String),
}

impl CurrencyKind {
    /// Parses an ESGUI `economy-provider` / `economy` string.
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        let up = raw.trim().to_ascii_uppercase();
        match up.as_str() {
            "" | "VAULT" => Self::Vault,
            "PLAYER_POINTS" | "PLAYERPOINTS" | "POINTS" => Self::PlayerPoints,
            "EXP" | "XP" => Self::Exp,
            "LEVELS" | "LEVEL" => Self::Levels,
            _ => Self::Other(up),
        }
    }

    /// Formats a price using this currency.
    #[must_use]
    pub fn format(&self, amount: f64) -> String {
        match self {
            Self::Vault => format!("${}", crate::text::format_price(amount)),
            Self::PlayerPoints => format!("{} Points", crate::text::format_price(amount)),
            Self::Exp => format!("{} XP", crate::text::format_price(amount)),
            Self::Levels => format!("{} Levels", crate::text::format_price(amount)),
            Self::Other(name) => format!("{} {name}", crate::text::format_price(amount)),
        }
    }
}

/// Dynamic pricing settings from `config.yml`.
#[derive(Clone, Debug)]
pub struct DynamicPricingConfig {
    /// Whether dynamic pricing is enabled globally.
    pub enabled: bool,
    /// Max percentage deviation for sell prices (e.g. `25.0` = ±25%).
    pub sell_price_scaling: f64,
    /// Max percentage deviation for buy prices (e.g. `35.0` = ±35%).
    pub buy_price_scaling: f64,
    /// Default virtual stock capacity per item.
    pub max_stock: i64,
    /// Minimum virtual stock threshold.
    pub min_stock: i64,
}

impl Default for DynamicPricingConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            sell_price_scaling: 25.0,
            buy_price_scaling: 35.0,
            max_stock: 250,
            min_stock: 10,
        }
    }
}

/// Parsed subset of `EconomyShopGUI-Premium/config.yml`.
#[derive(Clone, Debug)]
pub struct ShopConfig {
    /// Language file name (e.g. `"lang-en.yml"`).
    pub language_file: String,
    /// Default currency provider.
    pub default_currency: CurrencyKind,
    /// Whether to append transactions to `transaction-log.txt`.
    pub transaction_log: bool,
    /// Whether to log transactions to console.
    pub log_player_transactions: bool,
    /// Main menu GUI rows (2..=6).
    pub main_menu_rows: u32,
    /// Fill empty slots in the main menu.
    pub main_menu_fill_enabled: bool,
    /// Material used for filler items.
    pub main_menu_fill_material: String,
    /// Sell GUI rows (1..=6).
    pub sell_gui_rows: u32,
    /// Dynamic pricing configuration.
    pub dynamic_pricing: DynamicPricingConfig,
    /// Loaded translation keys from `LanguageFiles/<language_file>`.
    pub messages: HashMap<String, String>,
}

impl Default for ShopConfig {
    fn default() -> Self {
        Self {
            language_file: "lang-en.yml".to_owned(),
            default_currency: CurrencyKind::Vault,
            transaction_log: false,
            log_player_transactions: true,
            main_menu_rows: 6,
            main_menu_fill_enabled: true,
            main_menu_fill_material: "GRAY_STAINED_GLASS_PANE".to_owned(),
            sell_gui_rows: 6,
            dynamic_pricing: DynamicPricingConfig::default(),
            messages: HashMap::new(),
        }
    }
}

impl ShopConfig {
    /// Looks up a language key with a fallback string.
    #[must_use]
    pub fn msg<'a>(&'a self, key: &str, fallback: &'a str) -> &'a str {
        self.messages.get(key).map_or(fallback, String::as_str)
    }

    /// Expands `%translations-<key>%` placeholders in a template string.
    #[must_use]
    pub fn expand_translations(&self, input: &str) -> String {
        let mut out = input.to_owned();
        while let Some(start) = out.find("%translations-") {
            let rest = &out[start + "%translations-".len()..];
            let Some(end_rel) = rest.find('%') else {
                break;
            };
            let key = &rest[..end_rel];
            let replacement = self
                .messages
                .get(key)
                .map_or("", String::as_str)
                .to_owned();
            let end = start + "%translations-".len() + end_rel + 1;
            out.replace_range(start..end, &replacement);
        }
        out
    }
}

/// Shop section type (`REGULAR` or `ROTATING`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SectionType {
    /// Standard paginated shop section.
    #[default]
    Regular,
    /// Rotating shop section.
    Rotating,
}

/// Definition of a single shop section loaded from `sections/<Section>.yml`.
#[derive(Clone, Debug)]
pub struct ShopSection {
    /// Section identifier (file stem, e.g. `"Blocks"`).
    pub id: String,
    /// Whether this section is enabled.
    pub enable: bool,
    /// 1-indexed slot in the main shop menu (as stored in ESGUI YAML).
    pub slot: Option<u32>,
    /// Custom inventory title (empty = use display name).
    pub title: String,
    /// Hide from main menu while still allowing `/shop <section>`.
    pub hidden: bool,
    /// Whether this section is a sub-section.
    pub sub_section: bool,
    /// Icon material name.
    pub icon_material: String,
    /// Icon display name.
    pub display_name: String,
    /// Icon lore lines.
    pub lore: Vec<String>,
    /// Optional section-level economy override.
    pub currency: Option<CurrencyKind>,
    /// Section type (`REGULAR` or `ROTATING`).
    pub shop_type: SectionType,
    /// Optional section-level permission requirement.
    pub permission: Option<String>,
    /// Ordered pages (`page1`, `page2`, ...) containing shop items.
    pub items: Vec<ShopItem>,
}

/// Definition of a single purchasable/sellable item in `shops/<Section>.yml`.
#[derive(Clone, Debug)]
pub struct ShopItem {
    /// Unique composite key used in SQLite tables (e.g. `"Blocks:page1:1"`).
    pub db_key: String,
    /// Parent section id (e.g. `"Blocks"`).
    pub section: String,
    /// Page key (e.g. `"page1"`).
    pub page_name: String,
    /// 1-based page index derived from `page_name`.
    pub page_index: usize,
    /// Item key inside the page (e.g. `"1"`).
    pub item_key: String,
    /// Explicit 1-based slot override if specified in YAML.
    pub slot: Option<u32>,
    /// Bukkit / Minecraft material name.
    pub material: String,
    /// Default stack amount when clicking to buy.
    pub amount: u32,
    /// Base buy price (`< 0.0` means not buyable).
    pub buy_price: f64,
    /// Base sell price (`< 0.0` means not sellable).
    pub sell_price: f64,
    /// Optional custom display name.
    pub display_name: Option<String>,
    /// Optional lore lines.
    pub lore: Vec<String>,
    /// Optional enchantments (e.g. `["EFFICIENCY:15"]`).
    pub enchantments: Vec<String>,
    /// Optional potion type identifiers.
    pub potion_types: Vec<String>,
    /// Optional spawner entity type (e.g. `"BLAZE"`).
    pub spawner_type: Option<String>,
    /// Optional raw `NBTData` string.
    pub nbt_data: Option<String>,
    /// Optional raw 1.21 `components` SNBT/JSON string.
    pub components: Option<String>,
    /// Console commands executed on buy.
    pub buy_commands: Vec<String>,
    /// Console commands executed on sell.
    pub sell_commands: Vec<String>,
    /// Whether to hide default pricing lore.
    pub hide_pricing_lore: bool,
    /// Global stock limit (`stock` in YAML, if present).
    pub stock_limit: Option<i64>,
    /// Per-player stock limit (`player-stock` in YAML, if present).
    pub player_stock_limit: Option<i64>,
    /// Global sell limit (`sell-limit` in YAML, if present).
    pub sell_limit: Option<i64>,
    /// Per-player sell limit (`player-sell-limit` in YAML, if present).
    pub player_sell_limit: Option<i64>,
    /// Per-item dynamic pricing toggle override.
    pub dynamic_pricing: Option<bool>,
    /// Per-item permission node.
    pub permission: Option<String>,
    /// Per-item currency override.
    pub currency: Option<CurrencyKind>,
}

impl ShopItem {
    /// Returns `true` if this item can be purchased (`buy_price.is_finite() && buy_price >= 0.0`).
    #[must_use]
    pub const fn can_buy(&self) -> bool {
        self.buy_price.is_finite() && self.buy_price >= 0.0
    }

    /// Returns `true` if this item can be sold (`sell_price.is_finite() && sell_price >= 0.0`).
    #[must_use]
    pub const fn can_sell(&self) -> bool {
        self.sell_price.is_finite() && self.sell_price >= 0.0
    }

    /// Effective display name falling back to prettified material name.
    #[must_use]
    pub fn effective_name(&self) -> String {
        self.display_name
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| pretty_material_name(&self.material))
    }

    /// Returns whether dynamic pricing applies to this item under `global_enabled`.
    #[must_use]
    pub const fn uses_dynamic_pricing(&self, global_enabled: bool) -> bool {
        match self.dynamic_pricing {
            Some(v) => v,
            None => global_enabled,
        }
    }
}

/// Complete loaded bundle of EconomyShopGUI-Premium config, language, sections, and items.
#[derive(Clone, Debug)]
pub struct ShopBundle {
    /// Resolved configuration directory (`../EconomyShopGUI-Premium` or `data_dir`).
    pub config_dir: PathBuf,
    /// Resolved SQLite database path (`database.db`).
    pub db_path: PathBuf,
    /// Transaction log path (`transaction-log.txt`).
    pub transaction_log_path: PathBuf,
    /// Parsed `config.yml` and language file.
    pub config: ShopConfig,
    /// Loaded sections keyed by section id (preserving deterministic sorted order).
    pub sections: BTreeMap<String, ShopSection>,
    /// Fast lookup: lowercase section id -> canonical section id.
    pub section_lookup: HashMap<String, String>,
    /// Fast lookup: normalized item id (`minecraft:diamond`) -> `(section_id, item_index)` sorted by sell price desc.
    pub sell_index: HashMap<String, Vec<(String, usize)>>,
    /// Total count of items across all sections.
    pub total_items: usize,
    /// Non-fatal warnings emitted during loading.
    pub warnings: Vec<String>,
}

impl ShopBundle {
    /// Resolves sibling `../EconomyShopGUI-Premium/` if it exists, otherwise falls back to `data_dir`.
    #[must_use]
    pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
        if let Some(parent) = data_dir.parent() {
            let sibling = parent.join("EconomyShopGUI-Premium");
            if sibling.is_dir() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Loads `config.yml`, language file, all `sections/*.yml`, and all `shops/*.yml` from `dir`.
    pub fn load_from_dir(dir: &Path) -> ShopResult<Self> {
        let mut warnings = Vec::new();
        let config_path = dir.join("config.yml");
        let mut config = if config_path.is_file() {
            parse_config_file(&config_path)?
        } else {
            warnings.push(format!("missing {}; using defaults", config_path.display()));
            ShopConfig::default()
        };

        let lang_path = dir.join("LanguageFiles").join(&config.language_file);
        if lang_path.is_file() {
            match parse_language_file(&lang_path) {
                Ok(msgs) => config.messages = msgs,
                Err(e) => warnings.push(format!("failed to parse {}: {e}", lang_path.display())),
            }
        }

        let mut sections = BTreeMap::new();
        let sections_dir = dir.join("sections");
        if sections_dir.is_dir() {
            for entry in read_yaml_dir(&sections_dir)? {
                let id = file_stem_string(&entry);
                match parse_section_file(&id, &entry) {
                    Ok(sec) => {
                        sections.insert(id, sec);
                    }
                    Err(e) => warnings.push(format!("failed to parse section {id}: {e}")),
                }
            }
        }

        let shops_dir = dir.join("shops");
        if shops_dir.is_dir() {
            for entry in read_yaml_dir(&shops_dir)? {
                let id = file_stem_string(&entry);
                match parse_shop_items_file(&id, &entry) {
                    Ok(items) => {
                        let sec = sections.entry(id.clone()).or_insert_with(|| ShopSection {
                            id: id.clone(),
                            enable: true,
                            slot: None,
                            title: String::new(),
                            hidden: false,
                            sub_section: false,
                            icon_material: "CHEST".to_owned(),
                            display_name: id.clone(),
                            lore: Vec::new(),
                            currency: None,
                            shop_type: SectionType::Regular,
                            permission: None,
                            items: Vec::new(),
                        });
                        sec.items = items;
                    }
                    Err(e) => warnings.push(format!("failed to parse shop {id}: {e}")),
                }
            }
        }

        let mut section_lookup = HashMap::new();
        let mut sell_index: HashMap<String, Vec<(String, usize)>> = HashMap::new();
        let mut total_items = 0usize;

        for (sec_id, sec) in &sections {
            section_lookup.insert(sec_id.to_ascii_lowercase(), sec_id.clone());
            for (idx, item) in sec.items.iter().enumerate() {
                total_items += 1;
                // Never allow custom-NBT/component/potion/spawner/enchanted items to pollute vanilla
                // material sell lookup — prevents buy-cheap/sell-expensive arbitrage across shared materials!
                if item.can_sell()
                    && item.nbt_data.is_none()
                    && item.components.is_none()
                    && item.spawner_type.is_none()
                    && item.potion_types.is_empty()
                    && item.enchantments.is_empty()
                {
                    let norm = crate::text::normalize_item_id(&item.material);
                    sell_index.entry(norm).or_default().push((sec_id.clone(), idx));
                }
            }
        }

        // Prioritize highest sell price when multiple entries share the same material.
        for candidates in sell_index.values_mut() {
            candidates.sort_by(|(sa, ia), (sb, ib)| {
                let pa = sections
                    .get(sa)
                    .and_then(|s| s.items.get(*ia))
                    .map_or(0.0, |i| i.sell_price);
                let pb = sections
                    .get(sb)
                    .and_then(|s| s.items.get(*ib))
                    .map_or(0.0, |i| i.sell_price);
                pb.total_cmp(&pa)
            });
        }

        Ok(Self {
            config_dir: dir.to_path_buf(),
            db_path: dir.join("database.db"),
            transaction_log_path: dir.join("transaction-log.txt"),
            config,
            sections,
            section_lookup,
            sell_index,
            total_items,
            warnings,
        })
    }

    /// Resolves a section by case-insensitive id.
    #[must_use]
    pub fn find_section(&self, name: &str) -> Option<&ShopSection> {
        let canonical = self.section_lookup.get(&name.trim().to_ascii_lowercase())?;
        self.sections.get(canonical)
    }

    /// Returns all enabled, visible sections ordered by slot then id.
    #[must_use]
    pub fn visible_sections(&self) -> Vec<&ShopSection> {
        let mut list: Vec<&ShopSection> = self
            .sections
            .values()
            .filter(|s| s.enable && !s.hidden && !s.sub_section)
            .collect();
        list.sort_by(|a, b| {
            a.slot
                .unwrap_or(u32::MAX)
                .cmp(&b.slot.unwrap_or(u32::MAX))
                .then_with(|| a.id.cmp(&b.id))
        });
        list
    }

    /// Resolves the effective currency for an item inside `section`.
    #[must_use]
    pub fn effective_currency<'a>(&'a self, section: &'a ShopSection, item: &'a ShopItem) -> &'a CurrencyKind {
        item.currency
            .as_ref()
            .or(section.currency.as_ref())
            .unwrap_or(&self.config.default_currency)
    }

    /// Returns the best (highest) base sell price for a material across all enabled sections.
    #[must_use]
    pub fn best_sell_item(&self, material: &str) -> Option<(&ShopSection, &ShopItem)> {
        let norm = crate::text::normalize_item_id(material);
        let candidates = self.sell_index.get(&norm)?;
        for (sec_id, idx) in candidates {
            let Some(sec) = self.sections.get(sec_id) else {
                continue;
            };
            if !sec.enable {
                continue;
            }
            if let Some(item) = sec.items.get(*idx)
                && item.can_sell()
            {
                return Some((sec, item));
            }
        }
        None
    }

    /// Finds an item by its composite `db_key` (e.g. `"Blocks:page1:1"`).
    #[must_use]
    pub fn find_item_by_key(&self, db_key: &str) -> Option<(&ShopSection, &ShopItem)> {
        let (sec_id, _) = db_key.split_once(':')?;
        let sec = self.sections.get(sec_id)?;
        let item = sec.items.iter().find(|i| i.db_key == db_key)?;
        Some((sec, item))
    }
}

fn read_yaml_dir(dir: &Path) -> ShopResult<Vec<PathBuf>> {
    let mut files = Vec::new();
    let rd = fs::read_dir(dir).map_err(|source| ShopError::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_file()
            && p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("yml") || e.eq_ignore_ascii_case("yaml"))
        {
            files.push(p);
        }
    }
    files.sort();
    Ok(files)
}

fn file_stem_string(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown")
        .to_owned()
}

fn load_yaml(path: &Path) -> ShopResult<Value> {
    let raw = fs::read_to_string(path).map_err(|source| ShopError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    serde_yaml::from_str(&raw).map_err(|source| ShopError::Yaml {
        path: path.to_path_buf(),
        source,
    })
}

fn parse_config_file(path: &Path) -> ShopResult<ShopConfig> {
    let doc = load_yaml(path)?;
    let mut cfg = ShopConfig::default();

    if let Some(s) = get_str(&doc, &["language-file"]) {
        cfg.language_file = s;
    }
    if let Some(s) = get_str(&doc, &["economy-provider"]) {
        cfg.default_currency = CurrencyKind::parse(&s);
    }
    if let Some(b) = get_bool(&doc, &["transaction-log"]) {
        cfg.transaction_log = b;
    }
    if let Some(b) = get_bool(&doc, &["log-player-transactions"]) {
        cfg.log_player_transactions = b;
    }
    if let Some(n) = get_u64(&doc, &["main-menu", "gui-rows"]) {
        cfg.main_menu_rows = (n as u32).clamp(2, 6);
    }
    if let Some(b) = get_bool(&doc, &["main-menu", "fill-item", "enable"]) {
        cfg.main_menu_fill_enabled = b;
    }
    if let Some(s) = get_str(&doc, &["main-menu", "fill-item", "material"]) {
        cfg.main_menu_fill_material = s;
    }
    if let Some(n) = get_u64(&doc, &["sellgui-screen", "gui-rows"]) {
        cfg.sell_gui_rows = (n as u32).clamp(1, 6);
    }
    if let Some(b) = get_bool(&doc, &["dynamic-pricing", "enabled"]) {
        cfg.dynamic_pricing.enabled = b;
    }
    if let Some(f) = get_f64(&doc, &["dynamic-pricing", "sellPriceScaling"]) {
        cfg.dynamic_pricing.sell_price_scaling = f;
    }
    if let Some(f) = get_f64(&doc, &["dynamic-pricing", "buyPriceScaling"]) {
        cfg.dynamic_pricing.buy_price_scaling = f;
    }
    if let Some(n) = get_i64(&doc, &["dynamic-pricing", "max-stock"]) {
        cfg.dynamic_pricing.max_stock = n.max(1);
    }
    if let Some(n) = get_i64(&doc, &["dynamic-pricing", "min-stock"]) {
        cfg.dynamic_pricing.min_stock = n.max(0);
    }
    Ok(cfg)
}

fn parse_language_file(path: &Path) -> ShopResult<HashMap<String, String>> {
    let doc = load_yaml(path)?;
    let mut map = HashMap::new();
    if let Value::Mapping(m) = doc {
        for (k, v) in m {
            if let Some(key) = k.as_str()
                && let Some(val) = v.as_str()
            {
                map.insert(key.to_owned(), val.to_owned());
            }
        }
    }
    Ok(map)
}

fn parse_section_file(id: &str, path: &Path) -> ShopResult<ShopSection> {
    let doc = load_yaml(path)?;
    let enable = get_bool(&doc, &["enable"]).unwrap_or(true);
    let slot = get_u64(&doc, &["slot"]).map(|n| n as u32);
    let title = get_str(&doc, &["title"]).unwrap_or_default();
    let hidden = get_bool(&doc, &["hidden"]).unwrap_or(false);
    let sub_section = get_bool(&doc, &["sub-section"]).unwrap_or(false);
    let icon_material = get_str(&doc, &["item", "material"])
        .unwrap_or_else(|| "CHEST".to_owned());
    let display_name = get_str(&doc, &["item", "displayname"])
        .or_else(|| get_str(&doc, &["item", "name"]))
        .unwrap_or_else(|| id.to_owned());
    let lore = get_str_list(&doc, &["item", "lore"]);
    let currency = get_str(&doc, &["economy"]).map(|s| CurrencyKind::parse(&s));
    let shop_type = match get_str(&doc, &["shop-type"])
        .unwrap_or_default()
        .to_ascii_uppercase()
        .as_str()
    {
        "ROTATING" => SectionType::Rotating,
        _ => SectionType::Regular,
    };
    let permission = get_str(&doc, &["permission"]).filter(|s| !s.is_empty());

    Ok(ShopSection {
        id: id.to_owned(),
        enable,
        slot,
        title,
        hidden,
        sub_section,
        icon_material,
        display_name,
        lore,
        currency,
        shop_type,
        permission,
        items: Vec::new(),
    })
}

fn parse_shop_items_file(section_id: &str, path: &Path) -> ShopResult<Vec<ShopItem>> {
    let doc = load_yaml(path)?;
    let Some(Value::Mapping(pages)) = doc.get("pages") else {
        return Ok(Vec::new());
    };

    let mut page_entries: Vec<(usize, String, &Value)> = Vec::new();
    for (pk, pv) in pages {
        let Some(page_name) = pk.as_str() else {
            continue;
        };
        let page_idx = page_name
            .trim_start_matches("page")
            .parse::<usize>()
            .unwrap_or(1);
        page_entries.push((page_idx, page_name.to_owned(), pv));
    }
    page_entries.sort_by_key(|(idx, name, _)| (*idx, name.clone()));

    let mut items = Vec::new();
    for (page_index, page_name, page_val) in page_entries {
        let Some(Value::Mapping(raw_items)) = page_val.get("items") else {
            continue;
        };
        for (ik, iv) in raw_items {
            let item_key = match ik {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => continue,
            };
            let Some(material) = get_str(iv, &["material"]) else {
                continue;
            };
            let buy_price = get_f64(iv, &["buy"])
                .filter(|v| v.is_finite())
                .unwrap_or(-1.0);
            let sell_price = get_f64(iv, &["sell"])
                .filter(|v| v.is_finite())
                .unwrap_or(-1.0);
            let amount = get_u64(iv, &["amount"]).map_or(1, |n| (n as u32).clamp(1, 64));
            let slot = get_u64(iv, &["slot"]).map(|n| n as u32);
            let display_name = get_str(iv, &["displayname"])
                .or_else(|| get_str(iv, &["name"]));
            let lore = get_str_list(iv, &["lore"]);
            let enchantments = get_str_list(iv, &["enchantments"]);
            let potion_types = get_str_list(iv, &["potiontypes"]);
            let spawner_type = get_str(iv, &["spawnertype"]);
            let nbt_data = get_str(iv, &["NBTData"]);
            let components = get_str(iv, &["components"]);
            let buy_commands = get_str_list(iv, &["buy-commands"]);
            let sell_commands = get_str_list(iv, &["sell-commands"]);
            let hide_pricing_lore = get_bool(iv, &["hidePricingLore"]).unwrap_or(false);
            let stock_limit = get_i64(iv, &["stock"]);
            let player_stock_limit = get_i64(iv, &["player-stock"]);
            let sell_limit = get_i64(iv, &["sell-limit"]);
            let player_sell_limit = get_i64(iv, &["player-sell-limit"]);
            let dynamic_pricing = get_bool(iv, &["dynamic-pricing"]);
            let permission = get_str(iv, &["permission"]).filter(|s| !s.is_empty());
            let currency = get_str(iv, &["economy"]).map(|s| CurrencyKind::parse(&s));

            items.push(ShopItem {
                db_key: format!("{section_id}:{page_name}:{item_key}"),
                section: section_id.to_owned(),
                page_name: page_name.clone(),
                page_index,
                item_key,
                slot,
                material,
                amount,
                buy_price,
                sell_price,
                display_name,
                lore,
                enchantments,
                potion_types,
                spawner_type,
                nbt_data,
                components,
                buy_commands,
                sell_commands,
                hide_pricing_lore,
                stock_limit,
                player_stock_limit,
                sell_limit,
                player_sell_limit,
                dynamic_pricing,
                permission,
                currency,
            });
        }
    }

    Ok(items)
}

fn descend<'a>(mut cur: &'a Value, path: &[&str]) -> Option<&'a Value> {
    for key in path {
        cur = cur.get(*key)?;
    }
    Some(cur)
}

fn get_str(root: &Value, path: &[&str]) -> Option<String> {
    match descend(root, path)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn get_bool(root: &Value, path: &[&str]) -> Option<bool> {
    descend(root, path)?.as_bool()
}

fn get_u64(root: &Value, path: &[&str]) -> Option<u64> {
    descend(root, path)?.as_u64()
}

fn get_i64(root: &Value, path: &[&str]) -> Option<i64> {
    let v = descend(root, path)?;
    v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))
}

fn get_f64(root: &Value, path: &[&str]) -> Option<f64> {
    let v = descend(root, path)?;
    v.as_f64().or_else(|| v.as_i64().map(|n| n as f64))
}

fn get_str_list(root: &Value, path: &[&str]) -> Vec<String> {
    let Some(Value::Sequence(seq)) = descend(root, path) else {
        return Vec::new();
    };
    seq.iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect()
}
