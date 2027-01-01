//! Configuration loader for `mobcoins` (config compatibility with `Coins-1.16.4/config.yml`).
//!
//! Lookup order:
//! 1. Sibling `../Coins/config.yml` relative to `data_dir()` (seamless drop-in migration)
//! 2. `<data_dir>/config.yml` (`plugins/mobcoins/config.yml`)
//! 3. Safe built-in defaults (never panics on missing or malformed YAML).

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

/// Default value for `coin-item`.
pub const DEFAULT_COIN_ITEM: &str = "minecraft:sunflower";
/// Default value for `sound-name`.
pub const DEFAULT_SOUND_NAME: &str = "minecraft:item.armor.equip_gold";
/// Well-known UUID used by `Coins` for custom skull textures.
pub const COIN_SKULL_UUID: u128 = 0x0000_0001_0001_0001_0001_0000_0000_0002;

/// Numeric range supporting Coins' `{ from: min, to: max }`, `"min..max"`, or single scalar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RangeF64 {
    /// Lower bound (inclusive).
    pub from: f64,
    /// Upper bound (inclusive).
    pub to: f64,
}

impl RangeF64 {
    /// Constructs a normalized range, swapping if `from > to`.
    pub fn new(from: f64, to: f64) -> Self {
        let f = if from.is_finite() { from } else { 0.0 };
        let t = if to.is_finite() { to } else { f };
        if f <= t {
            Self { from: f, to: t }
        } else {
            Self { from: t, to: f }
        }
    }

    /// Parses `"min..max"` or single number string.
    pub fn parse_str(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if let Some((a, b)) = trimmed.split_once("..") {
            let from = a
                .trim()
                .parse::<f64>()
                .map_err(|e| format!("invalid range start '{a}': {e}"))?;
            let to = b
                .trim()
                .parse::<f64>()
                .map_err(|e| format!("invalid range end '{b}': {e}"))?;
            Ok(Self::new(from, to))
        } else {
            let val = trimmed
                .parse::<f64>()
                .map_err(|e| format!("invalid range value '{trimmed}': {e}"))?;
            Ok(Self::new(val, val))
        }
    }
}

impl<'de> Deserialize<'de> for RangeF64 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct RangeVisitor;

        impl<'de> Visitor<'de> for RangeVisitor {
            type Value = RangeF64;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a { from, to } map, a 'min..max' string, or a number")
            }

            fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E> {
                Ok(RangeF64::new(v, v))
            }

            fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
                let f = v as f64;
                Ok(RangeF64::new(f, f))
            }

            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
                let f = v as f64;
                Ok(RangeF64::new(f, f))
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                RangeF64::parse_str(v).map_err(de::Error::custom)
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut from: Option<f64> = None;
                let mut to: Option<f64> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "from" | "min" => from = Some(map.next_value::<f64>()?),
                        "to" | "max" => to = Some(map.next_value::<f64>()?),
                        _ => {
                            let _: serde::de::IgnoredAny = map.next_value()?;
                        }
                    }
                }
                let f = from.unwrap_or(0.0);
                let t = to.unwrap_or(f);
                Ok(RangeF64::new(f, t))
            }
        }

        deserializer.deserialize_any(RangeVisitor)
    }
}

/// Where pickup, withdraw, and death messages are displayed to the player.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MessagePosition {
    /// Above the hotbar.
    #[default]
    ActionBar,
    /// Middle of screen (subtitle).
    Subtitle,
    /// Center of screen (title).
    Title,
    /// Standard chat message.
    Chat,
}

impl MessagePosition {
    /// Parses a position string from config (case-insensitive).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "actionbar" | "action_bar" | "action-bar" => Some(Self::ActionBar),
            "subtitle" | "sub_title" | "sub-title" => Some(Self::Subtitle),
            "title" => Some(Self::Title),
            "chat" | "message" => Some(Self::Chat),
            _ => None,
        }
    }

    /// Canonical lowercase label matching `Coins/config.yml`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ActionBar => "actionbar",
            Self::Subtitle => "subtitle",
            Self::Title => "title",
            Self::Chat => "chat",
        }
    }
}

impl<'de> Deserialize<'de> for MessagePosition {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(Self::parse(&raw).unwrap_or_default())
    }
}

/// Display names for withdrawn physical coins.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct WithdrawnCoinNames {
    /// Name when worth == 1.
    pub singular: String,
    /// Name when worth != 1.
    pub plural: String,
}

impl Default for WithdrawnCoinNames {
    fn default() -> Self {
        Self {
            singular: "<var>{amount} <coins>Coin".to_owned(),
            plural: "<var>{amount} <coins>Coins".to_owned(),
        }
    }
}

/// Complete `Coins-1.16.4` compatible configuration.
#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct CoinsConfig {
    /// Whether startup update check is enabled (no-op in offline/native replacement).
    #[serde(rename = "check-for-updates")]
    pub check_for_updates: bool,
    /// Locale code (`vi-VN`, `en-US`, etc.).
    pub locale: String,
    /// Currency symbol replacing `{currency}`.
    #[serde(rename = "currency-symbol")]
    pub currency_symbol: String,
    /// Pickup feedback message template.
    #[serde(rename = "pickup-message")]
    pub pickup_message: String,
    /// Pickup feedback position.
    #[serde(rename = "pickup-message-position")]
    pub pickup_message_position: MessagePosition,
    /// Decimal digits shown in formatted coin amounts.
    #[serde(rename = "money-decimals")]
    pub money_decimals: u32,
    /// Decimal separator character(s).
    #[serde(rename = "digit-decimal-separator")]
    pub digit_decimal_separator: String,
    /// Thousands grouping separator character(s).
    #[serde(rename = "digit-group-separator")]
    pub digit_group_separator: String,

    /// Display name for dropped coins.
    #[serde(rename = "dropped-coin-name")]
    pub dropped_coin_name: String,
    /// Display names for withdrawn coins.
    #[serde(rename = "withdrawn-coin-names")]
    pub withdrawn_coin_names: WithdrawnCoinNames,
    /// Namespaced item ID for physical coins.
    #[serde(rename = "coin-item")]
    pub coin_item: String,
    /// Optional Base64 skin texture value for player-head coins.
    #[serde(rename = "skull-texture")]
    pub skull_texture: String,
    /// Whether non-head coins have an enchantment glint.
    #[serde(rename = "enchanted-coin")]
    pub enchanted_coin: bool,
    /// Custom model data float/int (0 disables).
    #[serde(rename = "custom-model-data")]
    pub custom_model_data: u32,

    /// Monetary value range per dropped coin.
    #[serde(rename = "money-amount")]
    pub money_amount: RangeF64,
    /// Prevent hoppers/minecarts from picking up dropped coins (withdrawn coins stay allowed).
    #[serde(rename = "disable-hoppers")]
    pub disable_hoppers: bool,
    /// Drop `amount` separate $1 coins instead of 1 coin worth `amount`.
    #[serde(rename = "drop-each-coin")]
    pub drop_each_coin: bool,
    /// Allow dropped coins to stack (ignored when `drop-each-coin` is true).
    #[serde(rename = "stack-coins")]
    pub stack_coins: bool,
    /// Play sound on coin pickup.
    #[serde(rename = "pickup-sound")]
    pub pickup_sound: bool,
    /// Namespaced pickup sound event.
    #[serde(rename = "sound-name")]
    pub sound_name: String,
    /// Pickup sound pitch.
    #[serde(rename = "sound-pitch")]
    pub sound_pitch: f32,
    /// Pickup sound volume.
    #[serde(rename = "sound-volume")]
    pub sound_volume: f32,
    /// Case-sensitive list of worlds where Coins is disabled.
    #[serde(rename = "disabled-worlds")]
    pub disabled_worlds: Vec<String>,
    /// Allow renaming coins in an anvil.
    #[serde(rename = "allow-name-change")]
    pub allow_name_change: bool,
    /// Allow using coins in crafting/modification recipes.
    #[serde(rename = "allow-modification")]
    pub allow_modification: bool,
    /// Extra multiplier per Looting/Fortune level (e.g. 0.05 = +5%/level).
    #[serde(rename = "enchant-increment")]
    pub enchant_increment: f64,

    /// Drop coins for hostile mobs.
    #[serde(rename = "hostile-drop")]
    pub hostile_drop: bool,
    /// Drop coins for passive mobs.
    #[serde(rename = "passive-drop")]
    pub passive_drop: bool,
    /// Minimum fraction of total mob damage a player must deal (0.0..=1.0).
    #[serde(rename = "percentage-player-hit")]
    pub percentage_player_hit: f64,
    /// Max coin drops per block location within `location-limit-hours` (0 disables).
    #[serde(rename = "limit-for-location")]
    pub limit_for_location: u32,
    /// Rolling window duration in hours for `limit-for-location`.
    #[serde(rename = "location-limit-hours")]
    pub location_limit_hours: f64,
    /// Probability a killed mob drops coins (0.0..=1.0).
    #[serde(rename = "drop-chance")]
    pub drop_chance: f64,
    /// Drop coins for spawner-origin mobs.
    #[serde(rename = "spawner-drop")]
    pub spawner_drop: bool,
    /// Drop coins even on non-player deaths.
    #[serde(rename = "drop-with-any-death")]
    pub drop_with_any_death: bool,
    /// Per-entity-type multiplier overrides (0 disables that mob).
    #[serde(rename = "mob-multiplier")]
    pub mob_multiplier: BTreeMap<String, f64>,
    /// Prevent slime/magma-cube split children from dropping coins.
    #[serde(rename = "prevent-splits")]
    pub prevent_splits: bool,
    /// Drop coins on PvP kills.
    #[serde(rename = "player-drop")]
    pub player_drop: bool,
    /// Block PvP/attribution coin drops when both players share the same IP.
    #[serde(rename = "prevent-alts")]
    pub prevent_alts: bool,

    /// Per-block-material multipliers for mining drops.
    #[serde(rename = "block-drops")]
    pub block_drops: BTreeMap<String, f64>,
    /// Probability a broken configured block drops coins (0.0..=1.0).
    #[serde(rename = "mine-percentage")]
    pub mine_percentage: f64,

    /// Enable `/withdraw`.
    #[serde(rename = "enable-withdraw")]
    pub enable_withdraw: bool,
    /// Maximum total value allowed per `/withdraw`.
    #[serde(rename = "max-withdraw-amount")]
    pub max_withdraw_amount: f64,
    /// Feedback template for `/withdraw`.
    #[serde(rename = "withdraw-message")]
    pub withdraw_message: String,
    /// Display position for `/withdraw` message.
    #[serde(rename = "withdraw-message-position")]
    pub withdraw_message_position: MessagePosition,

    /// Disable plugin handling for MythicMobs (compatibility flag).
    #[serde(rename = "disable-mythic-mob-handling")]
    pub disable_mythic_mob_handling: bool,

    /// Deduct coins from players on death.
    #[serde(rename = "lose-on-death")]
    pub lose_on_death: bool,
    /// Amount or percentage range taken on death.
    #[serde(rename = "money-taken")]
    pub money_taken: RangeF64,
    /// Interpret `money-taken` as percentage of balance instead of flat currency.
    #[serde(rename = "take-percentage")]
    pub take_percentage: bool,
    /// Drop deducted death money as a physical coin item.
    #[serde(rename = "drop-on-death")]
    pub drop_on_death: bool,
    /// Feedback template when losing money on death.
    #[serde(rename = "death-message")]
    pub death_message: String,
    /// Display position for death message.
    #[serde(rename = "death-message-position")]
    pub death_message_position: MessagePosition,

    /// Precomputed normalized disabled world names.
    #[serde(skip)]
    disabled_worlds_set: HashSet<String>,
    /// Precomputed normalized mob multipliers.
    #[serde(skip)]
    normalized_mob_multipliers: BTreeMap<String, f64>,
    /// Precomputed normalized block drops.
    #[serde(skip)]
    normalized_block_drops: BTreeMap<String, f64>,
}

impl Default for CoinsConfig {
    fn default() -> Self {
        let mut mob_multiplier = BTreeMap::new();
        mob_multiplier.insert("minecraft:ender_dragon".to_owned(), 20.0);
        mob_multiplier.insert("minecraft:wither".to_owned(), 10.0);

        let block_drops = default_block_drops();

        let mut cfg = Self {
            check_for_updates: true,
            locale: "en-US".to_owned(),
            currency_symbol: "$".to_owned(),
            pickup_message: "<up>↑ <money>{currency}{amount}".to_owned(),
            pickup_message_position: MessagePosition::ActionBar,
            money_decimals: 2,
            digit_decimal_separator: ".".to_owned(),
            digit_group_separator: ",".to_owned(),
            dropped_coin_name: "<coins>Coin".to_owned(),
            withdrawn_coin_names: WithdrawnCoinNames::default(),
            coin_item: DEFAULT_COIN_ITEM.to_owned(),
            skull_texture: String::new(),
            enchanted_coin: false,
            custom_model_data: 0,
            money_amount: RangeF64::new(3.0, 7.0),
            disable_hoppers: false,
            drop_each_coin: false,
            stack_coins: false,
            pickup_sound: true,
            sound_name: DEFAULT_SOUND_NAME.to_owned(),
            sound_pitch: 0.30,
            sound_volume: 0.50,
            disabled_worlds: Vec::new(),
            allow_name_change: false,
            allow_modification: false,
            enchant_increment: 0.05,
            hostile_drop: true,
            passive_drop: false,
            percentage_player_hit: 0.80,
            limit_for_location: 1,
            location_limit_hours: 1.0,
            drop_chance: 0.90,
            spawner_drop: false,
            drop_with_any_death: false,
            mob_multiplier,
            prevent_splits: true,
            player_drop: true,
            prevent_alts: true,
            block_drops,
            mine_percentage: 0.20,
            enable_withdraw: true,
            max_withdraw_amount: 10_000.0,
            withdraw_message: "<coins>→ <money>{currency}{amount}".to_owned(),
            withdraw_message_position: MessagePosition::ActionBar,
            disable_mythic_mob_handling: false,
            lose_on_death: true,
            money_taken: RangeF64::new(10.0, 30.0),
            take_percentage: false,
            drop_on_death: false,
            death_message: "<down>↓ <money>{currency}{amount}".to_owned(),
            death_message_position: MessagePosition::Subtitle,
            disabled_worlds_set: HashSet::new(),
            normalized_mob_multipliers: BTreeMap::new(),
            normalized_block_drops: BTreeMap::new(),
        };
        cfg.rebuild_indexes();
        cfg
    }
}

/// Returns the 19 default ore & spawner materials from `Coins-1.16.4`.
pub fn default_block_drops() -> BTreeMap<String, f64> {
    let entries = [
        ("minecraft:diamond_ore", 2.0),
        ("minecraft:deepslate_diamond_ore", 3.0),
        ("minecraft:spawner", 5.0),
        ("minecraft:emerald_ore", 2.0),
        ("minecraft:deepslate_emerald_ore", 2.0),
        ("minecraft:gold_ore", 1.0),
        ("minecraft:deepslate_gold_ore", 1.0),
        ("minecraft:nether_gold_ore", 1.0),
        ("minecraft:iron_ore", 1.0),
        ("minecraft:deepslate_iron_ore", 1.0),
        ("minecraft:lapis_ore", 1.0),
        ("minecraft:deepslate_lapis_ore", 1.0),
        ("minecraft:copper_ore", 1.0),
        ("minecraft:deepslate_copper_ore", 1.0),
        ("minecraft:nether_quartz_ore", 1.0),
        ("minecraft:coal_ore", 1.0),
        ("minecraft:deepslate_coal_ore", 1.0),
        ("minecraft:redstone_ore", 1.0),
        ("minecraft:deepslate_redstone_ore", 1.0),
    ];
    entries
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect()
}

/// Normalizes a Minecraft namespaced key (lowercases and prefixes `minecraft:` if omitted).
pub fn normalize_key(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.contains(':') {
        trimmed
    } else {
        format!("minecraft:{trimmed}")
    }
}

impl CoinsConfig {
    /// Parses YAML text into a [`CoinsConfig`], collecting non-fatal validation warnings.
    pub fn from_yaml_str(yaml: &str) -> Result<(Self, Vec<String>), String> {
        let mut cfg: CoinsConfig =
            serde_yaml::from_str(yaml).map_err(|e| format!("failed to parse config.yml: {e}"))?;
        cfg.rebuild_indexes();
        let warnings = cfg.validate_and_clamp();
        Ok((cfg, warnings))
    }

    /// Resolves config path (sibling `../Coins/config.yml`, then `<data_dir>/config.yml`).
    pub fn resolve_config_path(plugin_data_dir: &Path) -> Option<PathBuf> {
        if let Some(parent) = plugin_data_dir.parent() {
            let sibling = parent.join("Coins").join("config.yml");
            if sibling.is_file() {
                return Some(sibling);
            }
        }
        let own = plugin_data_dir.join("config.yml");
        if own.is_file() {
            return Some(own);
        }
        None
    }

    /// Resolves locale directory (sibling `../Coins/locale`, then `<data_dir>/locale`).
    pub fn resolve_locale_dir(plugin_data_dir: &Path) -> Option<PathBuf> {
        if let Some(parent) = plugin_data_dir.parent() {
            let sibling = parent.join("Coins").join("locale");
            if sibling.is_dir() {
                return Some(sibling);
            }
        }
        let own = plugin_data_dir.join("locale");
        if own.is_dir() {
            return Some(own);
        }
        None
    }

    /// Loads config from disk relative to `plugin_data_dir`. Never panics; returns defaults
    /// plus warnings if missing or invalid.
    pub fn load_from_data_dir(plugin_data_dir: &Path) -> (Self, Option<PathBuf>, Vec<String>) {
        let Some(path) = Self::resolve_config_path(plugin_data_dir) else {
            return (
                Self::default(),
                None,
                vec!["config.yml not found; using built-in defaults".to_owned()],
            );
        };
        let raw = match fs::read_to_string(&path) {
            Ok(content) => content,
            Err(e) => {
                return (
                    Self::default(),
                    Some(path.clone()),
                    vec![format!(
                        "failed to read {}: {e}; using defaults",
                        path.display()
                    )],
                );
            }
        };
        match Self::from_yaml_str(&raw) {
            Ok((cfg, warnings)) => (cfg, Some(path), warnings),
            Err(err) => (
                Self::default(),
                Some(path.clone()),
                vec![format!("{err} in {}; using defaults", path.display())],
            ),
        }
    }

    /// Rebuilds precomputed normalized lookup maps/sets.
    pub fn rebuild_indexes(&mut self) {
        self.coin_item = normalize_key(&self.coin_item);
        self.sound_name = normalize_key(&self.sound_name);
        self.disabled_worlds_set = self.disabled_worlds.iter().cloned().collect();
        self.normalized_mob_multipliers = self
            .mob_multiplier
            .iter()
            .map(|(k, v)| (normalize_key(k), *v))
            .collect();
        self.normalized_block_drops = self
            .block_drops
            .iter()
            .map(|(k, v)| (normalize_key(k), *v))
            .collect();
    }

    /// Validates numeric bounds and clamps out-of-range settings with descriptive warnings.
    pub fn validate_and_clamp(&mut self) -> Vec<String> {
        let mut warnings = Vec::new();

        if !self.money_amount.from.is_finite() || self.money_amount.from < 0.0 {
            warnings.push("money-amount.from invalid or < 0; clamped to 0".to_owned());
            self.money_amount.from = 0.0;
        }
        if !self.money_amount.to.is_finite() || self.money_amount.to < self.money_amount.from {
            warnings.push("money-amount.to invalid or < from; normalized range".to_owned());
            let hi = if self.money_amount.to.is_finite() {
                self.money_amount.to
            } else {
                self.money_amount.from
            };
            self.money_amount = RangeF64::new(self.money_amount.from, hi);
        }

        if !self.drop_chance.is_finite() || !(0.0..=1.0).contains(&self.drop_chance) {
            warnings.push(format!(
                "drop-chance {} out of [0, 1]; clamped",
                self.drop_chance
            ));
            self.drop_chance = if self.drop_chance.is_finite() {
                self.drop_chance.clamp(0.0, 1.0)
            } else {
                0.0
            };
        }
        if !self.mine_percentage.is_finite() || !(0.0..=1.0).contains(&self.mine_percentage) {
            warnings.push(format!(
                "mine-percentage {} out of [0, 1]; clamped",
                self.mine_percentage
            ));
            self.mine_percentage = if self.mine_percentage.is_finite() {
                self.mine_percentage.clamp(0.0, 1.0)
            } else {
                0.0
            };
        }
        if !self.percentage_player_hit.is_finite()
            || !(0.0..=1.0).contains(&self.percentage_player_hit)
        {
            warnings.push(format!(
                "percentage-player-hit {} out of [0, 1]; clamped",
                self.percentage_player_hit
            ));
            self.percentage_player_hit = if self.percentage_player_hit.is_finite() {
                self.percentage_player_hit.clamp(0.0, 1.0)
            } else {
                0.0
            };
        }
        if !self.enchant_increment.is_finite() || self.enchant_increment < 0.0 {
            warnings.push("enchant-increment invalid or < 0; clamped to 0".to_owned());
            self.enchant_increment = 0.0;
        }
        if !self.location_limit_hours.is_finite() || self.location_limit_hours < 0.0 {
            warnings.push("location-limit-hours invalid or < 0; clamped to 0".to_owned());
            self.location_limit_hours = 0.0;
        }
        if !self.max_withdraw_amount.is_finite() || self.max_withdraw_amount < 0.0 {
            warnings.push("max-withdraw-amount invalid or < 0; clamped to 0".to_owned());
            self.max_withdraw_amount = 0.0;
        }
        if !self.money_taken.from.is_finite() || self.money_taken.from < 0.0 {
            warnings.push("money-taken.from invalid or < 0; clamped to 0".to_owned());
            self.money_taken.from = 0.0;
        }
        if !self.money_taken.to.is_finite() || self.money_taken.to < 0.0 {
            warnings.push("money-taken.to invalid or < 0; reset to from".to_owned());
            self.money_taken.to = self.money_taken.from;
        }
        if self.take_percentage && self.money_taken.to > 100.0 {
            warnings.push("money-taken.to > 100% with take-percentage=true; clamped".to_owned());
            self.money_taken.to = 100.0;
        }
        if !self.sound_pitch.is_finite() || self.sound_pitch <= 0.0 {
            warnings.push("sound-pitch invalid; reset to 0.30".to_owned());
            self.sound_pitch = 0.30;
        }
        if !self.sound_volume.is_finite() || self.sound_volume < 0.0 {
            warnings.push("sound-volume invalid; reset to 0.50".to_owned());
            self.sound_volume = 0.50;
        }
        if self.money_decimals > 6 {
            warnings.push(format!(
                "money-decimals {} > 6; clamped to 6",
                self.money_decimals
            ));
            self.money_decimals = 6;
        }

        self.rebuild_indexes();
        warnings
    }

    /// Effective decimal digits (`drop-each-coin` forces 0).
    pub fn effective_decimals(&self) -> u32 {
        if self.drop_each_coin {
            0
        } else {
            self.money_decimals
        }
    }

    /// Effective coin stacking flag (`drop-each-coin` forces false).
    pub fn effective_stack_coins(&self) -> bool {
        !self.drop_each_coin && self.stack_coins
    }

    /// Returns `true` if `world_name` is in `disabled-worlds` (case-sensitive).
    pub fn is_world_disabled(&self, world_name: &str) -> bool {
        self.disabled_worlds_set.contains(world_name)
    }

    /// Returns the configured mob multiplier override if present.
    pub fn mob_multiplier_for(&self, entity_key: &str) -> Option<f64> {
        let key = normalize_key(entity_key);
        self.normalized_mob_multipliers.get(&key).copied()
    }

    /// Returns the configured block drop multiplier if present and positive.
    pub fn block_drop_multiplier_for(&self, block_key: &str) -> Option<f64> {
        let key = normalize_key(block_key);
        self.normalized_block_drops
            .get(&key)
            .copied()
            .filter(|&m| m > 0.0)
    }

    /// Returns all configured block drop keys (normalized).
    pub fn block_drop_keys(&self) -> &BTreeMap<String, f64> {
        &self.normalized_block_drops
    }

    /// Formats a monetary amount according to `money-decimals`, `digit-decimal-separator`, and
    /// `digit-group-separator`.
    pub fn format_money(&self, amount: f64) -> String {
        let decimals = self.effective_decimals() as usize;
        let safe = if amount.is_finite() { amount } else { 0.0 };
        let negative = safe < 0.0;
        let abs = safe.abs();
        let raw = format!("{abs:.decimals$}");
        let (int_part, frac_part) = match raw.split_once('.') {
            Some((i, f)) => (i, Some(f)),
            None => (raw.as_str(), None),
        };

        let grouped = if self.digit_group_separator.is_empty() {
            int_part.to_owned()
        } else {
            let mut out = String::with_capacity(int_part.len() + int_part.len() / 3);
            let bytes = int_part.as_bytes();
            for (idx, &b) in bytes.iter().enumerate() {
                if idx > 0 && (bytes.len() - idx).is_multiple_of(3) {
                    out.push_str(&self.digit_group_separator);
                }
                out.push(b as char);
            }
            out
        };

        let mut result = String::with_capacity(grouped.len() + decimals + 2);
        if negative {
            result.push('-');
        }
        result.push_str(&grouped);
        if let Some(frac) = frac_part
            && !frac.is_empty()
        {
            result.push_str(&self.digit_decimal_separator);
            result.push_str(frac);
        }
        result
    }

    /// Summarizes active config settings into paginated lines for `/coins settings`.
    pub fn settings_lines(&self) -> Vec<(String, String)> {
        vec![
            ("locale".to_owned(), self.locale.clone()),
            ("currency-symbol".to_owned(), self.currency_symbol.clone()),
            (
                "money-decimals".to_owned(),
                self.effective_decimals().to_string(),
            ),
            ("coin-item".to_owned(), self.coin_item.clone()),
            (
                "custom-model-data".to_owned(),
                self.custom_model_data.to_string(),
            ),
            ("enchanted-coin".to_owned(), self.enchanted_coin.to_string()),
            (
                "money-amount".to_owned(),
                format!("{}..{}", self.money_amount.from, self.money_amount.to),
            ),
            ("drop-each-coin".to_owned(), self.drop_each_coin.to_string()),
            (
                "stack-coins".to_owned(),
                self.effective_stack_coins().to_string(),
            ),
            (
                "disable-hoppers".to_owned(),
                self.disable_hoppers.to_string(),
            ),
            (
                "allow-name-change".to_owned(),
                self.allow_name_change.to_string(),
            ),
            (
                "allow-modification".to_owned(),
                self.allow_modification.to_string(),
            ),
            (
                "enchant-increment".to_owned(),
                format!("{:.2}", self.enchant_increment),
            ),
            ("hostile-drop".to_owned(), self.hostile_drop.to_string()),
            ("passive-drop".to_owned(), self.passive_drop.to_string()),
            (
                "percentage-player-hit".to_owned(),
                format!("{:.2}", self.percentage_player_hit),
            ),
            (
                "limit-for-location".to_owned(),
                format!(
                    "{} / {}h",
                    self.limit_for_location, self.location_limit_hours
                ),
            ),
            ("drop-chance".to_owned(), format!("{:.2}", self.drop_chance)),
            ("spawner-drop".to_owned(), self.spawner_drop.to_string()),
            (
                "drop-with-any-death".to_owned(),
                self.drop_with_any_death.to_string(),
            ),
            ("prevent-splits".to_owned(), self.prevent_splits.to_string()),
            ("player-drop".to_owned(), self.player_drop.to_string()),
            ("prevent-alts".to_owned(), self.prevent_alts.to_string()),
            (
                "mine-percentage".to_owned(),
                format!("{:.2}", self.mine_percentage),
            ),
            (
                "block-drops".to_owned(),
                format!("{} blocks", self.normalized_block_drops.len()),
            ),
            (
                "mob-multiplier".to_owned(),
                format!("{} mobs", self.normalized_mob_multipliers.len()),
            ),
            (
                "enable-withdraw".to_owned(),
                self.enable_withdraw.to_string(),
            ),
            (
                "max-withdraw-amount".to_owned(),
                self.format_money(self.max_withdraw_amount),
            ),
            ("lose-on-death".to_owned(), self.lose_on_death.to_string()),
            (
                "money-taken".to_owned(),
                if self.take_percentage {
                    format!("{}%..{}%", self.money_taken.from, self.money_taken.to)
                } else {
                    format!("{}..{}", self.money_taken.from, self.money_taken.to)
                },
            ),
            ("drop-on-death".to_owned(), self.drop_on_death.to_string()),
            (
                "disabled-worlds".to_owned(),
                if self.disabled_worlds.is_empty() {
                    "none".to_owned()
                } else {
                    self.disabled_worlds.join(", ")
                },
            ),
        ]
    }
}
