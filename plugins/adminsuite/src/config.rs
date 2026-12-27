//! Direct configuration & data loader compatible with sibling `../CMI/`.
//!
//! Reads:
//! - `Kits/Kits.yml`
//! - `Saves/Worth.yml`
//! - `Saves/Warps.yml`
//! - `Saves/DisabledEnchants.yml`
//! - `Settings/Homes.yml`
//! - `Settings/Afk.yml`
//! - `Settings/Chat.yml`
//! - `Settings/ChatFilter.yml`
//! - `CustomText/rules.txt`
//! - `CustomAlias/CustomAlias.yml`

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_yaml::Value;

use crate::error::AdminResult;
use crate::model::{CmiLocation, WarpEntry};

/// Single item definition parsed from CMI's `Kits/Kits.yml`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KitItem {
    /// Slot key in `Kits.yml`.
    pub slot: String,
    /// Material name (e.g. `STONE`, `OAK_PLANKS`).
    pub material: String,
    /// Stack size (defaults to 1).
    pub amount: u32,
    /// Optional custom display name.
    pub display_name: Option<String>,
    /// Optional lore lines.
    pub lore: Vec<String>,
    /// Enchantments `(name, level)`.
    pub enchants: BTreeMap<String, i32>,
}

/// Kit definition parsed from CMI's `Kits/Kits.yml`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KitDef {
    /// Canonical kit key (e.g. `Newbie`).
    pub name: String,
    /// Optional command alias name.
    pub command_name: Option<String>,
    /// Description lines.
    pub description: Vec<String>,
    /// Delay/cooldown in seconds.
    pub delay_secs: i64,
    /// Optional economy cost.
    pub money_cost: f64,
    /// Optional exp level cost.
    pub exp_cost: i64,
    /// Optional kit group.
    pub group: Option<String>,
    /// Weight inside group.
    pub weight: i32,
    /// Item entries.
    pub items: Vec<KitItem>,
    /// Console/player commands executed on claim.
    pub commands: Vec<String>,
    /// Extra permission conditions.
    pub conditions: Vec<String>,
}

/// Homes configuration parsed from `Settings/Homes.yml`.
#[derive(Clone, Debug)]
pub struct HomesConfig {
    /// Whether overriding an existing home requires confirmation.
    pub confirmation: bool,
    /// Open GUI when using `/home` with >1 home (`Homes.Gui.Use`).
    pub gui_use: bool,
    /// Expand GUI from 4 rows to 6 rows (`Homes.Gui.Options.Expanded`).
    pub expanded: bool,
    /// Border infill material (`Homes.Gui.Options.Infill`).
    pub infill_material: String,
    /// Show bed shortcut button.
    pub bed_button: bool,
    /// Show death location button.
    pub death_button: bool,
    /// Show back location button.
    pub back_button: bool,
    /// Default home name when omitted (`Home`).
    pub default_name: String,
    /// Whether extra homes over the player's limit are blocked.
    pub block_extra_homes: bool,
    /// Group-based home limits (`Newbie: 2`, `Vip: 5`).
    pub groups: BTreeMap<String, usize>,
    /// Disallowed-character regex string (`[^a-zA-Z0-9\-\_]`).
    pub invalid_name_regex: Option<Regex>,
}

impl Default for HomesConfig {
    fn default() -> Self {
        Self {
            confirmation: true,
            gui_use: true,
            expanded: false,
            infill_material: "WHITE_STAINED_GLASS_PANE".to_owned(),
            bed_button: true,
            death_button: true,
            back_button: true,
            default_name: "Home".to_owned(),
            block_extra_homes: true,
            groups: BTreeMap::new(),
            invalid_name_regex: Regex::new(r"[^a-zA-Z0-9\-_]").ok(),
        }
    }
}

/// AFK configuration parsed from `Settings/Afk.yml`.
#[derive(Clone, Debug)]
pub struct AfkConfig {
    /// Whether automatic AFK detection is enabled.
    pub enabled: bool,
    /// Idle seconds before auto-AFK (`0` = disabled).
    pub auto_afk_in_secs: u64,
    /// Check interval in seconds.
    pub check_interval_secs: u64,
    /// Whether AFK players are protected from damage.
    pub prevent_damage: bool,
    /// Whether playtime stops while AFK.
    pub stop_playtime: bool,
    /// Worlds where auto-AFK is disabled.
    pub disabled_worlds: HashSet<String>,
    /// Auto-kick idle timeout in seconds (`-1` = disabled).
    pub auto_kick_default_secs: i64,
    /// Clear AFK on movement.
    pub disable_on_move: bool,
    /// Clear AFK on chat.
    pub disable_on_chat: bool,
    /// Clear AFK on command.
    pub disable_on_command: bool,
}

impl Default for AfkConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            auto_afk_in_secs: 300,
            check_interval_secs: 10,
            prevent_damage: true,
            stop_playtime: false,
            disabled_worlds: HashSet::new(),
            auto_kick_default_secs: -1,
            disable_on_move: true,
            disable_on_chat: true,
            disable_on_command: true,
        }
    }
}

/// Chat configuration parsed from `Settings/Chat.yml`.
#[derive(Clone, Debug)]
pub struct ChatConfig {
    /// Whether CMI modifies public chat format.
    pub modify_format: bool,
    /// Reply to last sender (`true`) vs active conversation partner (`false`).
    pub reply_to_last_messenger: bool,
    /// Conversation timeout for `/reply` in seconds.
    pub last_messenger_timeout_secs: i64,
    /// General chat format template.
    pub general_format: String,
    /// Ranged chat distance (`-1` = global).
    pub range_general: i64,
}

impl Default for ChatConfig {
    fn default() -> Self {
        Self {
            modify_format: false,
            reply_to_last_messenger: false,
            last_messenger_timeout_secs: 120,
            general_format: "{prefix}&f{displayName}&7: &r{message}".to_owned(),
            range_general: -1,
        }
    }
}

/// Action to take when a chat filter deny rule matches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterBlockType {
    /// Everyone still receives the (possibly replaced) message.
    None,
    /// Sender sees their message, others do not (shadow block).
    Others,
    /// Cancel for everyone including the sender.
    All,
}

/// Compiled chat filter deny rule from `Settings/ChatFilter.yml`.
#[derive(Clone, Debug)]
pub struct ChatFilterRule {
    /// Rule key (e.g. `ipBlock`, `swearing1`).
    pub name: String,
    /// Bypass group (`cmi.chatfilter.bypass.<group>`).
    pub group: String,
    /// Inform console on trigger.
    pub inform_console: bool,
    /// Compiled match regexes.
    pub patterns: Vec<Regex>,
    /// Replacement string when matched (`Some("")` removes matched text).
    pub replace_with: Option<String>,
    /// Blocking mode.
    pub block_type: FilterBlockType,
    /// Apply to `/msg` / `/r`.
    pub include_private_messages: bool,
    /// Staff alert template.
    pub msg_to_staff: Option<String>,
}

/// Chat filter configuration parsed from `Settings/ChatFilter.yml`.
#[derive(Clone, Debug)]
pub struct ChatFilterConfig {
    /// Master enable toggle.
    pub enabled: bool,
    /// Ordered deny rules.
    pub deny_rules: Vec<ChatFilterRule>,
    /// Whitelist regexes exempt from deny rules.
    pub whitelist: Vec<Regex>,
    /// Caps filter toggle.
    pub caps_enabled: bool,
    /// Minimum letter count before caps check applies.
    pub caps_ignore_under: usize,
    /// Max allowed uppercase percentage (0..=100).
    pub caps_percentage: usize,
    /// Lowercase text instead of blocking.
    pub caps_lowercase: bool,
    /// Cancel event on excessive caps.
    pub caps_cancel: bool,
    /// Uppercase words exempted from caps check.
    pub caps_whitelist: HashSet<String>,
}

impl Default for ChatFilterConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            deny_rules: Vec::new(),
            whitelist: Vec::new(),
            caps_enabled: true,
            caps_ignore_under: 6,
            caps_percentage: 50,
            caps_lowercase: true,
            caps_cancel: false,
            caps_whitelist: HashSet::new(),
        }
    }
}

/// Result of applying [`ChatFilterConfig`] to a chat message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterOutcome {
    /// Resulting message text (possibly censored or lowercased).
    pub message: String,
    /// Effective block mode.
    pub block_type: FilterBlockType,
    /// Names of rules triggered.
    pub triggered_rules: Vec<String>,
    /// Staff notification messages.
    pub staff_alerts: Vec<String>,
}

impl ChatFilterConfig {
    /// Evaluates and optionally transforms `input`.
    /// Returns a [`FilterOutcome`] describing whether to modify, shadow-block, or cancel.
    #[must_use]
    pub fn evaluate(
        &self,
        sender_name: &str,
        input: &str,
        is_private: bool,
        bypass_all: bool,
        bypass_caps: bool,
    ) -> FilterOutcome {
        let mut outcome = FilterOutcome {
            message: input.to_owned(),
            block_type: FilterBlockType::None,
            triggered_rules: Vec::new(),
            staff_alerts: Vec::new(),
        };
        if !self.enabled || bypass_all {
            return outcome;
        }

        // Check if whitelisted token fully exempts the matched substring later.
        let has_whitelisted = self.whitelist.iter().any(|re| re.is_match(input));

        for rule in &self.deny_rules {
            if is_private && !rule.include_private_messages {
                continue;
            }
            let mut rule_matched = false;
            for re in &rule.patterns {
                if re.is_match(&outcome.message) {
                    // Skip IP/domain blocks if the entire message matches whitelist domain.
                    if has_whitelisted && rule.group.eq_ignore_ascii_case("advertising") {
                        continue;
                    }
                    rule_matched = true;
                    if let Some(ref repl) = rule.replace_with
                        && !repl.is_empty()
                    {
                        outcome.message = re.replace_all(&outcome.message, repl.as_str()).into_owned();
                    }
                }
            }
            if rule_matched {
                outcome.triggered_rules.push(rule.name.clone());
                match (outcome.block_type, rule.block_type) {
                    (_, FilterBlockType::All) => outcome.block_type = FilterBlockType::All,
                    (FilterBlockType::None, FilterBlockType::Others) => {
                        outcome.block_type = FilterBlockType::Others;
                    }
                    _ => {}
                }
                if let Some(ref msg) = rule.msg_to_staff {
                    outcome.staff_alerts.push(
                        msg.replace("[playerName]", sender_name)
                            .replace("[message]", input),
                    );
                }
            }
        }

        // Caps filtering
        if self.caps_enabled && !bypass_caps && outcome.block_type != FilterBlockType::All {
            let trimmed_upper = outcome.message.trim().to_ascii_uppercase();
            if !self.caps_whitelist.contains(&trimmed_upper) {
                let mut total_letters = 0usize;
                let mut upper_letters = 0usize;
                for ch in outcome.message.chars() {
                    if ch.is_alphabetic() {
                        total_letters += 1;
                        if ch.is_uppercase() {
                            upper_letters += 1;
                        }
                    }
                }
                if total_letters >= self.caps_ignore_under && total_letters > 0 {
                    let pct = (upper_letters * 100) / total_letters;
                    if pct > self.caps_percentage {
                        outcome.triggered_rules.push("caps".to_owned());
                        if self.caps_cancel {
                            outcome.block_type = FilterBlockType::All;
                        } else if self.caps_lowercase {
                            outcome.message = outcome.message.to_lowercase();
                        }
                    }
                }
            }
        }

        outcome
    }
}

/// Nickname validation settings parsed from `config.yml` (`NickName` section).
#[derive(Clone, Debug)]
pub struct NicknameConfig {
    /// Forbidden nicknames (lowercase).
    pub blacklist: HashSet<String>,
    /// Minimum nickname length (default 4).
    pub min_length: usize,
    /// Maximum nickname length (default 16).
    pub max_length: usize,
    /// Prefix prepended to nicknames (e.g. `~`).
    pub prefix: String,
}

impl Default for NicknameConfig {
    fn default() -> Self {
        Self {
            blacklist: ["admin", "administrator", "server", "staff"]
                .into_iter()
                .map(ToOwned::to_owned)
                .collect(),
            min_length: 4,
            max_length: 16,
            prefix: "~".to_owned(),
        }
    }
}

/// Jail and mute rules parsed from `config.yml` (`Jail`, `Mute`, `Warps` sections).
#[derive(Clone, Debug)]
pub struct CoreConfig {
    /// Active locale code from `config.yml` (`Language: EN` / `VI`, normalized lowercase on load).
    pub language: String,
    /// Whether muted players are blocked from private messages (`/msg`, `/r`).
    pub mute_deny_private_messages: bool,
    /// Whitelisted commands usable while jailed (lowercase base command names).
    pub jail_whitelisted_cmds: HashSet<String>,
    /// Prevent damage while jailed.
    pub jail_prevent_damage: bool,
    /// Minimum warp name length (default 4).
    pub warp_min_length: usize,
    /// Maximum warp name length (default 16).
    pub warp_max_length: usize,
    /// Default require-permission flag for new warps.
    pub warp_require_perm: bool,
    /// Nickname settings.
    pub nickname: NicknameConfig,
    /// Main spawn location configured in `config.yml` (`Spawn.Main.Location`).
    pub main_spawn: Option<CmiLocation>,
}

impl Default for CoreConfig {
    fn default() -> Self {
        Self {
            language: "en".to_owned(),
            mute_deny_private_messages: true,
            jail_whitelisted_cmds: ["msg", "tell", "w", "reply", "r", "rules", "mail"]
                .into_iter()
                .map(ToOwned::to_owned)
                .collect(),
            jail_prevent_damage: true,
            warp_min_length: 4,
            warp_max_length: 16,
            warp_require_perm: false,
            nickname: NicknameConfig::default(),
            main_spawn: None,
        }
    }
}

/// Complete configuration bundle loaded from `../CMI/` (with fallback to `data_dir`).
#[derive(Clone, Debug)]
pub struct CmiConfigBundle {
    /// Active source directory where CMI configs & DB live.
    pub source_dir: PathBuf,
    /// Core settings parsed from `config.yml`.
    pub core: CoreConfig,
    /// Kits keyed by lowercase kit name.
    pub kits: BTreeMap<String, KitDef>,
    /// Worth values keyed by uppercase material or `ITEM>ENCHANTxLVL`.
    pub worth: HashMap<String, f64>,
    /// Warps loaded from `Saves/Warps.yml` keyed by lowercase name.
    pub warps: BTreeMap<String, WarpEntry>,
    /// Disabled enchant names (lowercase).
    pub disabled_enchants: HashSet<String>,
    /// Homes settings.
    pub homes: HomesConfig,
    /// AFK settings.
    pub afk: AfkConfig,
    /// Chat settings.
    pub chat: ChatConfig,
    /// Chat filter settings.
    pub chat_filter: ChatFilterConfig,
    /// Server rules pages parsed from `CustomText/rules.txt`.
    pub rules_pages: Vec<Vec<String>>,
    /// Custom command aliases parsed from `CustomAlias/CustomAlias.yml`.
    pub custom_aliases: BTreeMap<String, Vec<String>>,
    /// Non-fatal parse warnings collected during load.
    pub warnings: Vec<String>,
}

impl CmiConfigBundle {
    /// Resolves sibling `../CMI/` if present (preserving real lab DB & configs),
    /// otherwise falls back to `data_dir`.
    #[must_use]
    pub fn resolve_source_dir(data_dir: &Path) -> PathBuf {
        if let Some(parent) = data_dir.parent() {
            let sibling = parent.join("CMI");
            if sibling.is_dir() && sibling.join("cmi.sqlite.db").is_file() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Loads all supported CMI YAML/text config files from `dir`.
    #[must_use]
    pub fn load_from_dir(dir: &Path) -> Self {
        let mut warnings = Vec::new();
        let core = load_core_config(&dir.join("config.yml"), &mut warnings);
        let kits = load_kits(&dir.join("Kits").join("Kits.yml"), &mut warnings);
        let worth = load_worth(&dir.join("Saves").join("Worth.yml"), &mut warnings);
        let warps = load_warps(&dir.join("Saves").join("Warps.yml"), &mut warnings);
        let disabled_enchants = load_disabled_enchants(
            &dir.join("Saves").join("DisabledEnchants.yml"),
            &mut warnings,
        );
        let homes = load_homes_config(&dir.join("Settings").join("Homes.yml"), &mut warnings);
        let afk = load_afk_config(&dir.join("Settings").join("Afk.yml"), &mut warnings);
        let chat = load_chat_config(&dir.join("Settings").join("Chat.yml"), &mut warnings);
        let chat_filter = load_chat_filter(
            &dir.join("Settings").join("ChatFilter.yml"),
            &mut warnings,
        );
        let rules_pages = load_rules(&dir.join("CustomText").join("rules.txt"));
        let custom_aliases = load_custom_aliases(
            &dir.join("CustomAlias").join("CustomAlias.yml"),
            &mut warnings,
        );

        Self {
            source_dir: dir.to_path_buf(),
            core,
            kits,
            worth,
            warps,
            disabled_enchants,
            homes,
            afk,
            chat,
            chat_filter,
            rules_pages,
            custom_aliases,
            warnings,
        }
    }

    /// Resolves the unit sell price for a material id (strips `minecraft:` prefix).
    #[must_use]
    pub fn lookup_worth(&self, item_id: &str) -> Option<f64> {
        let stripped = item_id
            .strip_prefix("minecraft:")
            .unwrap_or(item_id)
            .to_ascii_uppercase();
        self.worth.get(&stripped).copied()
    }

    /// Resolves a kit case-insensitively by key or `CommandName`.
    #[must_use]
    pub fn find_kit(&self, name: &str) -> Option<&KitDef> {
        let key = name.trim().to_ascii_lowercase();
        self.kits.get(&key).or_else(|| {
            self.kits.values().find(|k| {
                k.command_name
                    .as_deref()
                    .is_some_and(|c| c.eq_ignore_ascii_case(name.trim()))
            })
        })
    }

    /// Persists `warps` back to `Saves/Warps.yml` in CMI-compatible format.
    pub fn save_warps(&self, warps: &BTreeMap<String, WarpEntry>) -> AdminResult<()> {
        let path = self.source_dir.join("Saves").join("Warps.yml");
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut root = serde_yaml::Mapping::new();
        for warp in warps.values() {
            let mut entry = serde_yaml::Mapping::new();
            entry.insert(
                Value::String("Location".to_owned()),
                Value::String(warp.location.format_cmi()),
            );
            if let Some(ref creator) = warp.creator {
                entry.insert(
                    Value::String("Creator".to_owned()),
                    Value::String(creator.clone()),
                );
            }
            if warp.req_perm {
                entry.insert(Value::String("ReqPerm".to_owned()), Value::Bool(true));
            }
            if warp.hidden {
                entry.insert(Value::String("Hidden".to_owned()), Value::Bool(true));
            }
            root.insert(Value::String(warp.name.clone()), Value::Mapping(entry));
        }
        let yaml = serde_yaml::to_string(&Value::Mapping(root))?;
        std::fs::write(path, yaml)?;
        Ok(())
    }
}

fn read_yaml(path: &Path, warnings: &mut Vec<String>) -> Option<Value> {
    if !path.is_file() {
        return None;
    }
    let content = match std::fs::read_to_string(path) {
        Ok(c) => c,
        Err(e) => {
            warnings.push(format!("failed to read {}: {e}", path.display()));
            return None;
        }
    };
    if content.trim().is_empty() {
        return None;
    }
    match serde_yaml::from_str::<Value>(&content) {
        Ok(v) => Some(v),
        Err(e) => {
            warnings.push(format!("failed to parse {}: {e}", path.display()));
            None
        }
    }
}

fn get_str<'a>(map: &'a serde_yaml::Mapping, key: &str) -> Option<&'a str> {
    map.get(Value::String(key.to_owned()))?.as_str()
}

fn get_bool(map: &serde_yaml::Mapping, key: &str) -> Option<bool> {
    map.get(Value::String(key.to_owned()))?.as_bool()
}

fn get_i64(map: &serde_yaml::Mapping, key: &str) -> Option<i64> {
    let val = map.get(Value::String(key.to_owned()))?;
    val.as_i64()
        .or_else(|| val.as_u64().and_then(|u| i64::try_from(u).ok()))
        .or_else(|| val.as_f64().map(|f| f as i64))
        .or_else(|| val.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
}

fn get_f64(map: &serde_yaml::Mapping, key: &str) -> Option<f64> {
    let val = map.get(Value::String(key.to_owned()))?;
    val.as_f64()
        .or_else(|| val.as_i64().map(|i| i as f64))
        .or_else(|| val.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
}

fn get_string_list(map: &serde_yaml::Mapping, key: &str) -> Vec<String> {
    map.get(Value::String(key.to_owned()))
        .and_then(Value::as_sequence)
        .map(|seq| {
            seq.iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn load_kits(path: &Path, warnings: &mut Vec<String>) -> BTreeMap<String, KitDef> {
    let mut kits = BTreeMap::new();
    let Some(Value::Mapping(root)) = read_yaml(path, warnings) else {
        return kits;
    };
    for (k, v) in root {
        let Some(name) = k.as_str() else {
            continue;
        };
        let Some(map) = v.as_mapping() else {
            continue;
        };
        let mut items = Vec::new();
        if let Some(Value::Mapping(items_map)) = map.get(Value::String("Items".to_owned())) {
            for (slot_key, item_val) in items_map {
                let slot = slot_key
                    .as_str()
                    .map(ToOwned::to_owned)
                    .or_else(|| slot_key.as_i64().map(|n| n.to_string()))
                    .unwrap_or_default();
                let Some(item_map) = item_val.as_mapping() else {
                    continue;
                };
                let Some(material) = get_str(item_map, "type") else {
                    continue;
                };
                let amount = get_i64(item_map, "amount")
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|&n| n > 0)
                    .unwrap_or(1);
                let mut display_name = None;
                let mut lore = Vec::new();
                let mut enchants = BTreeMap::new();
                if let Some(Value::Mapping(meta)) = item_map.get(Value::String("meta".to_owned())) {
                    display_name = get_str(meta, "display-name").map(ToOwned::to_owned);
                    lore = get_string_list(meta, "lore");
                    if let Some(Value::Mapping(ench_map)) =
                        meta.get(Value::String("enchants".to_owned()))
                    {
                        for (ek, ev) in ench_map {
                            if let (Some(en), Some(lvl)) = (
                                ek.as_str(),
                                ev.as_i64().and_then(|n| i32::try_from(n).ok()),
                            ) {
                                enchants.insert(en.to_owned(), lvl);
                            }
                        }
                    }
                }
                items.push(KitItem {
                    slot,
                    material: material.to_owned(),
                    amount,
                    display_name,
                    lore,
                    enchants,
                });
            }
        }
        kits.insert(
            name.to_ascii_lowercase(),
            KitDef {
                name: name.to_owned(),
                command_name: get_str(map, "CommandName").map(ToOwned::to_owned),
                description: get_string_list(map, "Description"),
                delay_secs: get_i64(map, "Delay").unwrap_or(0),
                money_cost: get_f64(map, "MoneyCost").unwrap_or(0.0),
                exp_cost: get_i64(map, "ExpCost").unwrap_or(0),
                group: get_str(map, "Group").map(ToOwned::to_owned),
                weight: get_i64(map, "Weight")
                    .and_then(|n| i32::try_from(n).ok())
                    .unwrap_or(0),
                items,
                commands: get_string_list(map, "Commands"),
                conditions: get_string_list(map, "Conditions"),
            },
        );
    }
    kits
}

fn load_worth(path: &Path, warnings: &mut Vec<String>) -> HashMap<String, f64> {
    let mut worth = HashMap::new();
    let Some(Value::Mapping(root)) = read_yaml(path, warnings) else {
        return worth;
    };
    let table = root
        .get(Value::String("worth".to_owned()))
        .and_then(Value::as_mapping)
        .unwrap_or(&root);
    for (k, v) in table {
        let Some(key) = k.as_str() else {
            continue;
        };
        let price = v
            .as_f64()
            .or_else(|| v.as_i64().map(|i| i as f64))
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()));
        if let Some(p) = price
            && p.is_finite()
            && p >= 0.0
        {
            worth.insert(key.to_ascii_uppercase(), p);
        }
    }
    worth
}

fn load_warps(path: &Path, warnings: &mut Vec<String>) -> BTreeMap<String, WarpEntry> {
    let mut warps = BTreeMap::new();
    let Some(Value::Mapping(root)) = read_yaml(path, warnings) else {
        return warps;
    };
    for (k, v) in root {
        let Some(name) = k.as_str() else {
            continue;
        };
        let Some(map) = v.as_mapping() else {
            continue;
        };
        let loc_str = get_str(map, "Location").or_else(|| get_str(map, "location"));
        let Some(location) = loc_str.and_then(CmiLocation::parse) else {
            continue;
        };
        warps.insert(
            name.to_ascii_lowercase(),
            WarpEntry {
                name: name.to_owned(),
                location,
                creator: get_str(map, "Creator").map(ToOwned::to_owned),
                req_perm: get_bool(map, "ReqPerm").unwrap_or(false),
                hidden: get_bool(map, "Hidden").unwrap_or(false),
            },
        );
    }
    warps
}

fn load_disabled_enchants(path: &Path, warnings: &mut Vec<String>) -> HashSet<String> {
    let mut set = HashSet::new();
    let Some(Value::Mapping(root)) = read_yaml(path, warnings) else {
        return set;
    };
    for name in get_string_list(&root, "List") {
        set.insert(name.to_ascii_lowercase());
    }
    set
}

fn load_homes_config(path: &Path, warnings: &mut Vec<String>) -> HomesConfig {
    let mut cfg = HomesConfig::default();
    let Some(Value::Mapping(root)) = read_yaml(path, warnings) else {
        return cfg;
    };
    let section = root
        .get(Value::String("Homes".to_owned()))
        .and_then(Value::as_mapping)
        .unwrap_or(&root);
    if let Some(v) = get_bool(section, "Confirmation") {
        cfg.confirmation = v;
    }
    if let Some(Value::Mapping(gui)) = section.get(Value::String("Gui".to_owned())) {
        if let Some(v) = get_bool(gui, "Use") {
            cfg.gui_use = v;
        }
        if let Some(Value::Mapping(opts)) = gui.get(Value::String("Options".to_owned())) {
            if let Some(v) = get_bool(opts, "Expanded") {
                cfg.expanded = v;
            }
            if let Some(v) = get_str(opts, "Infill")
                && !v.trim().is_empty()
            {
                cfg.infill_material = v.trim().to_owned();
            }
            if let Some(Value::Mapping(b)) = opts.get(Value::String("bedButton".to_owned()))
                && let Some(v) = get_bool(b, "Use")
            {
                cfg.bed_button = v;
            }
            if let Some(Value::Mapping(b)) = opts.get(Value::String("deathButton".to_owned()))
                && let Some(v) = get_bool(b, "Use")
            {
                cfg.death_button = v;
            }
            if let Some(Value::Mapping(b)) = opts.get(Value::String("backButton".to_owned()))
                && let Some(v) = get_bool(b, "Use")
            {
                cfg.back_button = v;
            }
        }
    }
    if let Some(v) = get_str(section, "DefaultName")
        && !v.trim().is_empty()
    {
        cfg.default_name = v.trim().to_owned();
    }
    if let Some(Value::Mapping(limits)) = section.get(Value::String("Limits".to_owned()))
        && let Some(v) = get_bool(limits, "BlockExtraHomes")
    {
        cfg.block_extra_homes = v;
    }
    if let Some(Value::Mapping(groups)) = section.get(Value::String("Groups".to_owned())) {
        for (gk, gv) in groups {
            if let (Some(gname), Some(limit)) = (
                gk.as_str(),
                gv.as_u64().or_else(|| gv.as_i64().and_then(|n| usize::try_from(n).ok().map(|u| u as u64))),
            ) {
                cfg.groups.insert(gname.to_ascii_lowercase(), limit as usize);
            }
        }
    }
    if let Some(raw_re) = get_str(section, "ValidNameRegex")
        && let Ok(re) = Regex::new(raw_re)
    {
        cfg.invalid_name_regex = Some(re);
    }
    cfg
}

fn load_afk_config(path: &Path, warnings: &mut Vec<String>) -> AfkConfig {
    let mut cfg = AfkConfig::default();
    let Some(Value::Mapping(root)) = read_yaml(path, warnings) else {
        return cfg;
    };
    let section = root
        .get(Value::String("Afk".to_owned()))
        .and_then(Value::as_mapping)
        .unwrap_or(&root);
    if let Some(v) = get_bool(section, "Enabled") {
        cfg.enabled = v;
    }
    if let Some(v) = get_bool(section, "PreventDamage") {
        cfg.prevent_damage = v;
    }
    if let Some(v) = get_bool(section, "StopPlayTime") {
        cfg.stop_playtime = v;
    }
    if let Some(v) = get_i64(section, "CheckInterval")
        && v > 0
    {
        cfg.check_interval_secs = v as u64;
    }
    if let Some(v) = get_i64(section, "AutoAfkIn")
        && v >= 0
    {
        cfg.auto_afk_in_secs = v as u64;
    }
    if let Some(Value::Mapping(kick)) = section.get(Value::String("AutoKickTimes".to_owned()))
        && let Some(v) = get_i64(kick, "Default")
    {
        cfg.auto_kick_default_secs = v;
    }
    for w in get_string_list(section, "DisabledWorlds") {
        cfg.disabled_worlds.insert(w.to_ascii_lowercase());
    }
    if let Some(v) = get_bool(section, "DisableOnMove") {
        cfg.disable_on_move = v;
    }
    if let Some(v) = get_bool(section, "DisableOnPublicChat") {
        cfg.disable_on_chat = v;
    }
    if let Some(v) = get_bool(section, "DisableOnCommand") {
        cfg.disable_on_command = v;
    }
    cfg
}

fn load_chat_config(path: &Path, warnings: &mut Vec<String>) -> ChatConfig {
    let mut cfg = ChatConfig::default();
    let Some(Value::Mapping(root)) = read_yaml(path, warnings) else {
        return cfg;
    };
    let section = root
        .get(Value::String("Chat".to_owned()))
        .and_then(Value::as_mapping)
        .unwrap_or(&root);
    if let Some(Value::Mapping(mod_fmt)) =
        section.get(Value::String("ModifyChatFormat".to_owned()))
        && let Some(v) = get_bool(mod_fmt, "Enabled")
    {
        cfg.modify_format = v;
    }
    if let Some(v) = get_bool(section, "ReplyToLastMessenger") {
        cfg.reply_to_last_messenger = v;
    }
    if let Some(v) = get_i64(section, "LastMessengerTimeOut")
        && v > 0
    {
        cfg.last_messenger_timeout_secs = v;
    }
    if let Some(v) = get_str(section, "GeneralFormat") {
        cfg.general_format = v.to_owned();
    }
    if let Some(Value::Mapping(ranged)) = section.get(Value::String("Ranged".to_owned()))
        && let Some(v) = get_i64(ranged, "General")
    {
        cfg.range_general = v;
    }
    cfg
}

fn load_chat_filter(path: &Path, warnings: &mut Vec<String>) -> ChatFilterConfig {
    let mut cfg = ChatFilterConfig::default();
    let Some(Value::Mapping(root)) = read_yaml(path, warnings) else {
        return cfg;
    };
    let section = root
        .get(Value::String("ChatFilter".to_owned()))
        .and_then(Value::as_mapping)
        .unwrap_or(&root);
    if let Some(v) = get_bool(section, "Enabled") {
        cfg.enabled = v;
    }
    if let Some(Value::Mapping(deny)) = section.get(Value::String("Deny".to_owned())) {
        for (rk, rv) in deny {
            let Some(rule_name) = rk.as_str() else {
                continue;
            };
            let Some(rm) = rv.as_mapping() else {
                continue;
            };
            if !get_bool(rm, "Enabled").unwrap_or(false) {
                continue;
            }
            let mut patterns = Vec::new();
            for pat in get_string_list(rm, "Regex") {
                match Regex::new(&pat) {
                    Ok(re) => patterns.push(re),
                    Err(e) => {
                        warnings.push(format!("ChatFilter rule '{rule_name}' regex error: {e}"))
                    }
                }
            }
            if patterns.is_empty() {
                continue;
            }
            let block_type = match get_str(rm, "BlockType")
                .unwrap_or("none")
                .to_ascii_lowercase()
                .as_str()
            {
                "others" => FilterBlockType::Others,
                "all" => FilterBlockType::All,
                _ => FilterBlockType::None,
            };
            cfg.deny_rules.push(ChatFilterRule {
                name: rule_name.to_owned(),
                group: get_str(rm, "Group").unwrap_or("default").to_owned(),
                inform_console: get_bool(rm, "InformConsole").unwrap_or(true),
                patterns,
                replace_with: get_str(rm, "ReplaceWith").map(ToOwned::to_owned),
                block_type,
                include_private_messages: get_bool(rm, "includePrivateMessages").unwrap_or(false),
                msg_to_staff: get_str(rm, "msgToStaff").map(ToOwned::to_owned),
            });
        }
    }
    for pat in get_string_list(section, "WhiteList") {
        if let Ok(re) = Regex::new(&pat) {
            cfg.whitelist.push(re);
        }
    }
    if let Some(Value::Mapping(caps)) = section.get(Value::String("Caps".to_owned())) {
        if let Some(v) = get_bool(caps, "Filter") {
            cfg.caps_enabled = v;
        }
        if let Some(v) = get_i64(caps, "IgnoreUnder")
            && v >= 0
        {
            cfg.caps_ignore_under = v as usize;
        }
        if let Some(v) = get_i64(caps, "Percentage")
            && (0..=100).contains(&v)
        {
            cfg.caps_percentage = v as usize;
        }
        if let Some(v) = get_bool(caps, "LowerCase") {
            cfg.caps_lowercase = v;
        }
        if let Some(v) = get_bool(caps, "CancelEvent") {
            cfg.caps_cancel = v;
        }
        for w in get_string_list(caps, "WhiteList") {
            cfg.caps_whitelist.insert(w.to_ascii_uppercase());
        }
    }
    cfg
}

fn load_rules(path: &Path) -> Vec<Vec<String>> {
    let Ok(content) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut pages = Vec::new();
    let mut current = Vec::new();
    for raw_line in content.lines() {
        let line = raw_line.trim_end();
        if line.starts_with('#') {
            continue;
        }
        if line.eq_ignore_ascii_case("<AutoPage>") {
            continue;
        }
        if line.eq_ignore_ascii_case("<NextPage>") {
            if !current.is_empty() {
                pages.push(std::mem::take(&mut current));
            }
            continue;
        }
        current.push(line.to_owned());
    }
    if !current.is_empty() {
        pages.push(current);
    }
    pages
}

fn load_custom_aliases(path: &Path, warnings: &mut Vec<String>) -> BTreeMap<String, Vec<String>> {
    let mut aliases = BTreeMap::new();
    let Some(Value::Mapping(root)) = read_yaml(path, warnings) else {
        return aliases;
    };
    for (k, v) in root {
        let Some(name) = k.as_str() else {
            continue;
        };
        if let Some(map) = v.as_mapping() {
            let cmds = get_string_list(map, "Cmds");
            if !cmds.is_empty() {
                aliases.insert(name.to_ascii_lowercase(), cmds);
            }
        }
    }
    aliases
}

fn load_core_config(path: &Path, warnings: &mut Vec<String>) -> CoreConfig {
    let mut cfg = CoreConfig::default();
    let Some(Value::Mapping(root)) = read_yaml(path, warnings) else {
        return cfg;
    };
    if let Some(lang) = get_str(&root, "Language")
        && !lang.trim().is_empty()
    {
        cfg.language = lang.trim().to_ascii_lowercase();
    }
    if let Some(Value::Mapping(mute)) = root.get(Value::String("Mute".to_owned()))
        && let Some(v) = get_bool(mute, "DenyPrivateMessages")
    {
        cfg.mute_deny_private_messages = v;
    }
    if let Some(Value::Mapping(jail)) = root.get(Value::String("Jail".to_owned())) {
        if let Some(v) = get_bool(jail, "PreventDamage") {
            cfg.jail_prevent_damage = v;
        }
        let wl = get_string_list(jail, "WhiteListedCmds");
        if !wl.is_empty() {
            for entry in wl {
                let normalized = entry.trim().trim_start_matches('/').to_ascii_lowercase();
                if let Some(sub) = normalized.strip_prefix("cmi ") {
                    cfg.jail_whitelisted_cmds.insert(sub.trim().to_owned());
                } else if !normalized.is_empty() {
                    cfg.jail_whitelisted_cmds.insert(normalized);
                }
            }
        }
    }
    if let Some(Value::Mapping(warps)) = root.get(Value::String("Warps".to_owned())) {
        if let Some(v) = get_i64(warps, "MinLength")
            && v > 0
        {
            cfg.warp_min_length = v as usize;
        }
        if let Some(v) = get_i64(warps, "MaxLength")
            && v > 0
        {
            cfg.warp_max_length = v as usize;
        }
        if let Some(v) = get_bool(warps, "requirePerm") {
            cfg.warp_require_perm = v;
        }
    }
    if let Some(Value::Mapping(nick)) = root.get(Value::String("NickName".to_owned())) {
        let bl = get_string_list(nick, "BlackList");
        if !bl.is_empty() {
            cfg.nickname.blacklist = bl.into_iter().map(|s| s.to_ascii_lowercase()).collect();
        }
        if let Some(v) = get_i64(nick, "MinLength")
            && v > 0
        {
            cfg.nickname.min_length = v as usize;
        }
        if let Some(v) = get_i64(nick, "MaxLength")
            && v > 0
        {
            cfg.nickname.max_length = v as usize;
        }
        if let Some(v) = get_str(nick, "Prefix") {
            cfg.nickname.prefix = v.to_owned();
        }
    }
    if let Some(Value::Mapping(spawn)) = root.get(Value::String("Spawn".to_owned()))
        && let Some(Value::Mapping(main)) = spawn.get(Value::String("Main".to_owned()))
        && let Some(loc_str) = get_str(main, "Location")
    {
        cfg.main_spawn = CmiLocation::parse(loc_str);
    }
    cfg
}
