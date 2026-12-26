//! Configuration, rule matching, and language bundle loader for `mobstats`.
//!
//! Parses sibling `../custom-mob-attributes/{config.yml,lang.yml}` (or own data directory)
//! with full 1:1 schema compatibility while also supporting optional extended attributes
//! (`armor`, `knockback_resistance`, `attack_damage`, `movement_speed`, `health`, `scale`)
//! and optional `worlds`, `biomes`, `reasons` filters on rules.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_yaml::Value as YamlValue;

/// Sibling lab/server directory name for `custom-mob-attributes`.
pub const LEGACY_DIR_NAME: &str = "custom-mob-attributes";

/// Supported attribute keys for mob customization.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MobAttribute {
    /// `minecraft:max_health` (`health_multiplier` / `health`).
    Health,
    /// `minecraft:attack_damage` (`damage_multiplier` / `attack_damage`).
    Damage,
    /// `minecraft:movement_speed` (`speed_multiplier` / `movement_speed`).
    Speed,
    /// `minecraft:scale` (`scale_multiplier` / `scale`).
    Scale,
    /// `minecraft:armor` (`armor_multiplier` / `armor`).
    Armor,
    /// `minecraft:knockback_resistance` (`knockback_resistance_multiplier` / `knockback_resistance`).
    KnockbackResistance,
}

impl MobAttribute {
    /// Canonical Minecraft attribute registry key.
    #[must_use]
    pub const fn mc_key(self) -> &'static str {
        match self {
            Self::Health => "minecraft:max_health",
            Self::Damage => "minecraft:attack_damage",
            Self::Speed => "minecraft:movement_speed",
            Self::Scale => "minecraft:scale",
            Self::Armor => "minecraft:armor",
            Self::KnockbackResistance => "minecraft:knockback_resistance",
        }
    }

    /// Stable modifier identifier used with `EntityMut::add_modifier`.
    #[must_use]
    pub const fn modifier_id(self) -> &'static str {
        match self {
            Self::Health => "mobstats:health",
            Self::Damage => "mobstats:damage",
            Self::Speed => "mobstats:speed",
            Self::Scale => "mobstats:scale",
            Self::Armor => "mobstats:armor",
            Self::KnockbackResistance => "mobstats:knockback_resistance",
        }
    }

    /// Config multiplier key matching `custom-mob-attributes/config.yml`.
    #[must_use]
    pub const fn config_key(self) -> &'static str {
        match self {
            Self::Health => "health_multiplier",
            Self::Damage => "damage_multiplier",
            Self::Speed => "speed_multiplier",
            Self::Scale => "scale_multiplier",
            Self::Armor => "armor_multiplier",
            Self::KnockbackResistance => "knockback_resistance_multiplier",
        }
    }

    /// Minimum allowed multiplier value (matches upstream bounds).
    #[must_use]
    pub const fn min_multiplier(self) -> f64 {
        match self {
            Self::Health => 0.000_001,
            Self::Damage => 0.0,
            Self::Speed => 0.0,
            Self::Scale => 0.062_5,
            Self::Armor => 0.0,
            Self::KnockbackResistance => 0.0,
        }
    }

    /// Maximum allowed multiplier value (matches upstream bounds).
    #[must_use]
    pub const fn max_multiplier(self) -> f64 {
        match self {
            Self::Health => 1000.0,
            Self::Damage => 1000.0,
            Self::Speed => 100.0,
            Self::Scale => 16.0,
            Self::Armor => 30.0,
            Self::KnockbackResistance => 10.0,
        }
    }

    /// Parse an attribute name from user input or config keys.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "health" | "max_health" | "health_multiplier" | "hp" => Some(Self::Health),
            "damage" | "attack_damage" | "damage_multiplier" | "atk" => Some(Self::Damage),
            "speed" | "movement_speed" | "speed_multiplier" | "spd" => Some(Self::Speed),
            "scale" | "scale_multiplier" | "size" => Some(Self::Scale),
            "armor" | "armor_multiplier" => Some(Self::Armor),
            "knockback_resistance" | "knockback_resistance_multiplier" | "kb" | "knockback" => {
                Some(Self::KnockbackResistance)
            }
            _ => None,
        }
    }

    /// All supported attributes in display order.
    pub const ALL: [Self; 6] = [
        Self::Health,
        Self::Damage,
        Self::Speed,
        Self::Scale,
        Self::Armor,
        Self::KnockbackResistance,
    ];
}

/// Optional world, biome, and spawn-reason filter attached to a rule.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuleFilter {
    /// Allowed world names (lowercased, empty = any world).
    pub worlds: HashSet<String>,
    /// Allowed biome keys without namespace (lowercased, empty = any biome).
    pub biomes: HashSet<String>,
    /// Allowed spawn reason names (lowercased, empty = any reason).
    pub reasons: HashSet<String>,
}

impl RuleFilter {
    /// Returns `true` if all non-empty filters match the provided spawn context.
    #[must_use]
    pub fn matches(&self, world: &str, biome: Option<&str>, reason: &str) -> bool {
        if !self.worlds.is_empty() && !self.worlds.contains(&normalize_name(world)) {
            return false;
        }
        if !self.biomes.is_empty() {
            let Some(b) = biome else {
                return false;
            };
            if !self.biomes.contains(&normalize_name(b)) {
                return false;
            }
        }
        if !self.reasons.is_empty() && !self.reasons.contains(&normalize_name(reason)) {
            return false;
        }
        true
    }
}

/// Per-attribute multiplier and optional flat override settings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AttributeProfile {
    /// Health multiplier (`health_multiplier`).
    pub health_multiplier: Option<f64>,
    /// Attack damage multiplier (`damage_multiplier`).
    pub damage_multiplier: Option<f64>,
    /// Movement speed multiplier (`speed_multiplier`).
    pub speed_multiplier: Option<f64>,
    /// Scale multiplier (`scale_multiplier`).
    pub scale_multiplier: Option<f64>,
    /// Armor multiplier (`armor_multiplier`).
    pub armor_multiplier: Option<f64>,
    /// Knockback resistance multiplier (`knockback_resistance_multiplier`).
    pub knockback_resistance_multiplier: Option<f64>,
    /// Optional flat overrides (`health`, `attack_damage`, `movement_speed`, `scale`, `armor`, `knockback_resistance`).
    pub health_base: Option<f64>,
    /// Optional flat attack damage override.
    pub damage_base: Option<f64>,
    /// Optional flat movement speed override.
    pub speed_base: Option<f64>,
    /// Optional flat scale override.
    pub scale_base: Option<f64>,
    /// Optional flat armor override.
    pub armor_base: Option<f64>,
    /// Optional flat knockback resistance override.
    pub knockback_resistance_base: Option<f64>,
    /// Optional spawn context filters.
    pub filter: RuleFilter,
}

impl AttributeProfile {
    /// Returns the multiplier configured for `attr`, if present.
    #[must_use]
    pub const fn multiplier(&self, attr: MobAttribute) -> Option<f64> {
        match attr {
            MobAttribute::Health => self.health_multiplier,
            MobAttribute::Damage => self.damage_multiplier,
            MobAttribute::Speed => self.speed_multiplier,
            MobAttribute::Scale => self.scale_multiplier,
            MobAttribute::Armor => self.armor_multiplier,
            MobAttribute::KnockbackResistance => self.knockback_resistance_multiplier,
        }
    }

    /// Returns the optional flat base override configured for `attr`.
    #[must_use]
    pub const fn base_override(&self, attr: MobAttribute) -> Option<f64> {
        match attr {
            MobAttribute::Health => self.health_base,
            MobAttribute::Damage => self.damage_base,
            MobAttribute::Speed => self.speed_base,
            MobAttribute::Scale => self.scale_base,
            MobAttribute::Armor => self.armor_base,
            MobAttribute::KnockbackResistance => self.knockback_resistance_base,
        }
    }

    /// Returns `true` if any multiplier or base override differs from neutral (`1.0` / `None`).
    #[must_use]
    pub fn has_effective_change(&self) -> bool {
        MobAttribute::ALL.iter().any(|&attr| {
            let mult_changed = self
                .multiplier(attr)
                .is_some_and(|v| (v - 1.0).abs() > f64::EPSILON);
            mult_changed || self.base_override(attr).is_some()
        })
    }

    /// Sets a multiplier for `attr`.
    pub fn set_multiplier(&mut self, attr: MobAttribute, value: f64) {
        match attr {
            MobAttribute::Health => self.health_multiplier = Some(value),
            MobAttribute::Damage => self.damage_multiplier = Some(value),
            MobAttribute::Speed => self.speed_multiplier = Some(value),
            MobAttribute::Scale => self.scale_multiplier = Some(value),
            MobAttribute::Armor => self.armor_multiplier = Some(value),
            MobAttribute::KnockbackResistance => self.knockback_resistance_multiplier = Some(value),
        }
    }

    fn from_raw(raw: &RawProfile) -> Self {
        let mut filter = RuleFilter::default();
        for w in &raw.worlds {
            filter.worlds.insert(normalize_name(w));
        }
        for b in &raw.biomes {
            filter.biomes.insert(normalize_name(b));
        }
        for r in &raw.reasons {
            filter.reasons.insert(normalize_name(r));
        }
        Self {
            health_multiplier: raw.health_multiplier.filter(|v| v.is_finite()),
            damage_multiplier: raw.damage_multiplier.filter(|v| v.is_finite()),
            speed_multiplier: raw.speed_multiplier.filter(|v| v.is_finite()),
            scale_multiplier: raw.scale_multiplier.filter(|v| v.is_finite()),
            armor_multiplier: raw.armor_multiplier.filter(|v| v.is_finite()),
            knockback_resistance_multiplier: raw
                .knockback_resistance_multiplier
                .filter(|v| v.is_finite()),
            health_base: raw.health.filter(|v| v.is_finite()),
            damage_base: raw.attack_damage.filter(|v| v.is_finite()),
            speed_base: raw.movement_speed.filter(|v| v.is_finite()),
            scale_base: raw.scale.filter(|v| v.is_finite()),
            armor_base: raw.armor.filter(|v| v.is_finite()),
            knockback_resistance_base: raw.knockback_resistance.filter(|v| v.is_finite()),
            filter,
        }
    }
}

/// Configuration for a single mob type (adult + optional baby overrides).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MobRule {
    /// Adult attribute profile.
    pub adult: AttributeProfile,
    /// Optional baby attribute profile.
    pub baby: Option<AttributeProfile>,
}

/// Parsed `custom-mob-attributes/config.yml`.
#[derive(Clone, Debug, PartialEq)]
pub struct MobStatsConfig {
    /// Whether adult multipliers also apply to baby variants.
    pub adults_also_affect_babies: bool,
    /// Global multipliers applied to all mobs.
    pub all_mobs: AttributeProfile,
    /// Global multipliers applied to all baby mobs.
    pub all_baby_mobs: AttributeProfile,
    /// Per-mob rules keyed by uppercase entity name (e.g. `ZOMBIE`, `CREEPER`).
    pub mobs: BTreeMap<String, MobRule>,
    /// Optional global world/biome/reason filter.
    pub global_filter: RuleFilter,
    /// Upstream `config_version` marker (preserved verbatim if present).
    pub config_version: Option<String>,
}

impl Default for MobStatsConfig {
    fn default() -> Self {
        Self {
            adults_also_affect_babies: true,
            all_mobs: AttributeProfile::default(),
            all_baby_mobs: AttributeProfile::default(),
            mobs: BTreeMap::new(),
            global_filter: RuleFilter::default(),
            config_version: None,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct RawProfile {
    health_multiplier: Option<f64>,
    damage_multiplier: Option<f64>,
    speed_multiplier: Option<f64>,
    scale_multiplier: Option<f64>,
    armor_multiplier: Option<f64>,
    knockback_resistance_multiplier: Option<f64>,
    health: Option<f64>,
    attack_damage: Option<f64>,
    movement_speed: Option<f64>,
    scale: Option<f64>,
    armor: Option<f64>,
    knockback_resistance: Option<f64>,
    #[serde(default)]
    worlds: Vec<String>,
    #[serde(default)]
    biomes: Vec<String>,
    #[serde(default)]
    reasons: Vec<String>,
    baby: Option<Box<RawProfile>>,
}

#[derive(Debug, Default, Deserialize)]
struct RawConfig {
    #[serde(rename = "adultsAlsoAffectBabies")]
    adults_also_affect_babies: Option<bool>,
    all_mobs: Option<RawProfile>,
    all_baby_mobs: Option<RawProfile>,
    #[serde(default)]
    mobs: BTreeMap<String, RawProfile>,
    #[serde(default)]
    worlds: Vec<String>,
    #[serde(default)]
    biomes: Vec<String>,
    #[serde(default)]
    reasons: Vec<String>,
    config_version: Option<YamlValue>,
}

/// Spawn context used to evaluate matching rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpawnContext<'a> {
    /// Entity type key (e.g. `minecraft:zombie` or `ZOMBIE`).
    pub mob_key: &'a str,
    /// Whether the entity is a baby (`age < 0`).
    pub is_baby: bool,
    /// World name (e.g. `world`).
    pub world: &'a str,
    /// Optional biome key (e.g. `minecraft:plains`).
    pub biome: Option<&'a str>,
    /// Spawn reason name (e.g. `NATURAL`, `SPAWNER`).
    pub reason: &'a str,
}

/// Effective resolved modifiers for a single entity spawn.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectiveStats {
    /// Final multiplier per attribute (`1.0` = no modifier).
    pub multipliers: [f64; 6],
    /// Optional flat base value override per attribute.
    pub base_overrides: [Option<f64>; 6],
}

impl Default for EffectiveStats {
    fn default() -> Self {
        Self {
            multipliers: [1.0; 6],
            base_overrides: [None; 6],
        }
    }
}

impl EffectiveStats {
    /// Returns the resolved multiplier for `attr`.
    #[must_use]
    pub fn multiplier(&self, attr: MobAttribute) -> f64 {
        self.multipliers[attr_index(attr)]
    }

    /// Returns the resolved base override for `attr`.
    #[must_use]
    pub fn base_override(&self, attr: MobAttribute) -> Option<f64> {
        self.base_overrides[attr_index(attr)]
    }

    /// Returns `true` if any attribute needs modification.
    #[must_use]
    pub fn has_changes(&self) -> bool {
        self.multipliers
            .iter()
            .any(|&v| (v - 1.0).abs() > f64::EPSILON)
            || self.base_overrides.iter().any(Option::is_some)
    }

    fn apply_profile(&mut self, profile: &AttributeProfile) {
        for attr in MobAttribute::ALL {
            let idx = attr_index(attr);
            if let Some(m) = profile.multiplier(attr) {
                let clamped = m.clamp(attr.min_multiplier(), attr.max_multiplier());
                self.multipliers[idx] *= clamped;
            }
            if let Some(base) = profile.base_override(attr) {
                self.base_overrides[idx] = Some(base.max(0.0));
            }
        }
    }
}

const fn attr_index(attr: MobAttribute) -> usize {
    match attr {
        MobAttribute::Health => 0,
        MobAttribute::Damage => 1,
        MobAttribute::Speed => 2,
        MobAttribute::Scale => 3,
        MobAttribute::Armor => 4,
        MobAttribute::KnockbackResistance => 5,
    }
}

impl MobStatsConfig {
    /// Parse YAML text into a [`MobStatsConfig`].
    pub fn parse_yaml(yaml: &str) -> Result<Self, serde_yaml::Error> {
        let raw: RawConfig = serde_yaml::from_str(yaml)?;
        let mut mobs = BTreeMap::new();
        for (name, profile) in raw.mobs {
            let key = normalize_mob_key(&name);
            let adult = AttributeProfile::from_raw(&profile);
            let baby = profile.baby.as_deref().map(AttributeProfile::from_raw);
            mobs.insert(key, MobRule { adult, baby });
        }

        let mut global_filter = RuleFilter::default();
        for w in raw.worlds {
            global_filter.worlds.insert(normalize_name(&w));
        }
        for b in raw.biomes {
            global_filter.biomes.insert(normalize_name(&b));
        }
        for r in raw.reasons {
            global_filter.reasons.insert(normalize_name(&r));
        }

        let config_version = raw.config_version.map(|v| match v {
            YamlValue::String(s) => s,
            other => serde_yaml::to_string(&other)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default(),
        });

        Ok(Self {
            adults_also_affect_babies: raw.adults_also_affect_babies.unwrap_or(true),
            all_mobs: raw
                .all_mobs
                .as_ref()
                .map(AttributeProfile::from_raw)
                .unwrap_or_default(),
            all_baby_mobs: raw
                .all_baby_mobs
                .as_ref()
                .map(AttributeProfile::from_raw)
                .unwrap_or_default(),
            mobs,
            global_filter,
            config_version,
        })
    }

    /// Resolve effective multipliers & base overrides for a spawn context.
    ///
    /// Order matches `custom-mob-attributes`:
    /// 1. `all_mobs` (skipped for babies when `adultsAlsoAffectBabies` is `false`)
    /// 2. `all_baby_mobs` (babies only)
    /// 3. `mobs.<MOB>` adult profile (skipped for babies when `adultsAlsoAffectBabies` is `false`)
    /// 4. `mobs.<MOB>.baby` profile (babies only)
    #[must_use]
    pub fn resolve(&self, ctx: &SpawnContext<'_>) -> EffectiveStats {
        let mut out = EffectiveStats::default();
        if !self.global_filter.matches(ctx.world, ctx.biome, ctx.reason) {
            return out;
        }

        let include_adult = !ctx.is_baby || self.adults_also_affect_babies;
        if include_adult && self.all_mobs.filter.matches(ctx.world, ctx.biome, ctx.reason) {
            out.apply_profile(&self.all_mobs);
        }
        if ctx.is_baby
            && self
                .all_baby_mobs
                .filter
                .matches(ctx.world, ctx.biome, ctx.reason)
        {
            out.apply_profile(&self.all_baby_mobs);
        }

        let key = normalize_mob_key(ctx.mob_key);
        if let Some(rule) = self.mobs.get(&key) {
            if include_adult && rule.adult.filter.matches(ctx.world, ctx.biome, ctx.reason) {
                out.apply_profile(&rule.adult);
            }
            if ctx.is_baby
                && let Some(baby) = &rule.baby
                && baby.filter.matches(ctx.world, ctx.biome, ctx.reason)
            {
                out.apply_profile(baby);
            }
        }

        out
    }

    /// Look up a mob rule by key (case-insensitive, optional `minecraft:` prefix).
    #[must_use]
    pub fn mob_rule(&self, raw_key: &str) -> Option<&MobRule> {
        self.mobs.get(&normalize_mob_key(raw_key))
    }

    /// Count how many mobs have at least one non-neutral multiplier or base override.
    #[must_use]
    pub fn active_rule_count(&self) -> usize {
        self.mobs
            .values()
            .filter(|r| {
                r.adult.has_effective_change()
                    || r.baby
                        .as_ref()
                        .is_some_and(AttributeProfile::has_effective_change)
            })
            .count()
    }
}

/// Parsed `custom-mob-attributes/lang.yml` with MiniMessage-compatible color metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LangBundle {
    /// Message prefix (`prefix`).
    pub prefix: String,
    /// Flat key-value message table (nested keys joined with `.`).
    pub messages: BTreeMap<String, String>,
    /// Attribute color hex strings.
    pub health_color: String,
    /// Damage color hex string.
    pub damage_color: String,
    /// Speed color hex string.
    pub speed_color: String,
    /// Scale color hex string.
    pub scale_color: String,
    /// Upstream `lang_version` marker (preserved verbatim if present).
    pub lang_version: Option<String>,
}

impl Default for LangBundle {
    fn default() -> Self {
        let mut messages = BTreeMap::new();
        messages.insert(
            "generell.noPermission".to_owned(),
            "<gray>You do not have permission to use this command".to_owned(),
        );
        messages.insert(
            "reloadCustomMobAttributes.reloaded".to_owned(),
            "<#1fff17>Successfully reloaded the config and language files".to_owned(),
        );
        messages.insert(
            "getMultiplier.usage.mob.notValid".to_owned(),
            "<gray>{0} is not a valid option".to_owned(),
        );
        messages.insert(
            "getMultiplier.worked.header".to_owned(),
            "<gray>Multipliers for {0}:{1}{2}{3}{4}".to_owned(),
        );
        messages.insert(
            "getMultiplier.worked.health_multiplier".to_owned(),
            "\n<<health_color>>♥ Health Multiplier:<reset> <gray>{0,number,0.0#####}".to_owned(),
        );
        messages.insert(
            "getMultiplier.worked.damage_multiplier".to_owned(),
            "\n<<damage_color>>⚔ Damage Multiplier:<reset> <gray>{0,number,0.0#####}".to_owned(),
        );
        messages.insert(
            "getMultiplier.worked.speed_multiplier".to_owned(),
            "\n<<speed_color>>👞 Speed Multiplier:<reset> <gray>{0,number,0.0#####}".to_owned(),
        );
        messages.insert(
            "getMultiplier.worked.scale_multiplier".to_owned(),
            "\n<<scale_color>>↕ Scale Multiplier:<reset> <gray>{0,number,0.0#####}".to_owned(),
        );
        Self {
            prefix: "<dark_gray>[<gradient:#be77f8:#8420d6>Custom Mob Attributes<dark_gray>]<reset> "
                .to_owned(),
            messages,
            health_color: "#fa3939".to_owned(),
            damage_color: "#fab639".to_owned(),
            speed_color: "#39d7fa".to_owned(),
            scale_color: "#66fa39".to_owned(),
            lang_version: None,
        }
    }
}

impl LangBundle {
    /// Parse `lang.yml` text into a [`LangBundle`].
    pub fn parse_yaml(yaml: &str) -> Result<Self, serde_yaml::Error> {
        let value: YamlValue = serde_yaml::from_str(yaml)?;
        let mut bundle = Self::default();
        if let YamlValue::Mapping(map) = value {
            flatten_yaml("", &map, &mut bundle.messages);
        }
        if let Some(p) = bundle.messages.remove("prefix") {
            bundle.prefix = p;
        }
        if let Some(c) = bundle.messages.get("healthMultiplier.color").cloned() {
            bundle.health_color = c;
        }
        if let Some(c) = bundle.messages.get("damageMultiplier.color").cloned() {
            bundle.damage_color = c;
        }
        if let Some(c) = bundle.messages.get("speedMultiplier.color").cloned() {
            bundle.speed_color = c;
        }
        if let Some(c) = bundle.messages.get("scaleMultiplier.color").cloned() {
            bundle.scale_color = c;
        }
        bundle.lang_version = bundle.messages.get("lang_version").cloned();
        Ok(bundle)
    }

    /// Retrieve a raw message template by key, substituting `<<*_color>>` tokens.
    #[must_use]
    pub fn get(&self, key: &str) -> String {
        let raw = self
            .messages
            .get(key)
            .map(String::as_str)
            .unwrap_or(key);
        raw.replace("<<health_color>>", &format!("<{}>", self.health_color))
            .replace("<<damage_color>>", &format!("<{}>", self.damage_color))
            .replace("<<speed_color>>", &format!("<{}>", self.speed_color))
            .replace("<<scale_color>>", &format!("<{}>", self.scale_color))
            .replace("<newline>", "\n")
    }

    /// Format a message with positional `{0}`, `{1}`, ... replacements (and `{i,number,...}`).
    #[must_use]
    pub fn format(&self, key: &str, args: &[&str]) -> String {
        let mut out = self.get(key);
        for (idx, val) in args.iter().enumerate() {
            let simple = format!("{{{idx}}}");
            out = out.replace(&simple, val);
            let num_prefix = format!("{{{idx},number,");
            while let Some(start) = out.find(&num_prefix) {
                if let Some(rel_end) = out[start..].find('}') {
                    out.replace_range(start..=start + rel_end, val);
                } else {
                    break;
                }
            }
        }
        out
    }

    /// Prefix concatenated with formatted message.
    #[must_use]
    pub fn prefixed(&self, key: &str, args: &[&str]) -> String {
        format!("{}{}", self.prefix, self.format(key, args))
    }

    /// Strip MiniMessage/angle tags for plain-text console/chat delivery when needed.
    #[must_use]
    pub fn to_plain(mini: &str) -> String {
        let mut out = String::with_capacity(mini.len());
        let mut in_tag = false;
        for ch in mini.chars() {
            match ch {
                '<' => in_tag = true,
                '>' if in_tag => in_tag = false,
                _ if !in_tag => out.push(ch),
                _ => {}
            }
        }
        out
    }
}

fn flatten_yaml(prefix: &str, map: &serde_yaml::Mapping, out: &mut BTreeMap<String, String>) {
    for (k, v) in map {
        let key_str = match k {
            YamlValue::String(s) => s.as_str(),
            _ => continue,
        };
        let full = if prefix.is_empty() {
            key_str.to_owned()
        } else {
            format!("{prefix}.{key_str}")
        };
        match v {
            YamlValue::Mapping(sub) => flatten_yaml(&full, sub, out),
            YamlValue::String(s) => {
                out.insert(full, s.clone());
            }
            YamlValue::Bool(b) => {
                out.insert(full, b.to_string());
            }
            YamlValue::Number(n) => {
                out.insert(full, n.to_string());
            }
            YamlValue::Null => {}
            other => {
                if let Ok(s) = serde_yaml::to_string(other) {
                    out.insert(full, s.trim().to_owned());
                }
            }
        }
    }
}

/// Loaded configuration bundle together with source directory and any non-fatal warnings.
#[derive(Clone, Debug)]
pub struct LoadedBundle {
    /// Directory from which files were loaded.
    pub source_dir: PathBuf,
    /// Parsed `config.yml`.
    pub config: MobStatsConfig,
    /// Parsed `lang.yml`.
    pub lang: LangBundle,
    /// Non-fatal parse/IO warnings.
    pub warnings: Vec<String>,
}

/// Resolve the config directory, preferring sibling `../custom-mob-attributes` when present.
#[must_use]
pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
    if let Some(parent) = data_dir.parent() {
        let sibling = parent.join(LEGACY_DIR_NAME);
        if sibling.join("config.yml").is_file() || sibling.join("lang.yml").is_file() {
            return sibling;
        }
    }
    data_dir.to_path_buf()
}

/// Load `config.yml` and `lang.yml` from `dir` without modifying files on disk.
#[must_use]
pub fn load_from_dir(dir: &Path) -> LoadedBundle {
    let mut warnings = Vec::new();

    let cfg_path = dir.join("config.yml");
    let config = match fs::read_to_string(&cfg_path) {
        Ok(text) => match MobStatsConfig::parse_yaml(&text) {
            Ok(parsed) => parsed,
            Err(err) => {
                warnings.push(format!("failed to parse {}: {err}", cfg_path.display()));
                MobStatsConfig::default()
            }
        },
        Err(err) => {
            warnings.push(format!("could not read {}: {err}", cfg_path.display()));
            MobStatsConfig::default()
        }
    };

    let lang_path = dir.join("lang.yml");
    let lang = match fs::read_to_string(&lang_path) {
        Ok(text) => match LangBundle::parse_yaml(&text) {
            Ok(parsed) => parsed,
            Err(err) => {
                warnings.push(format!("failed to parse {}: {err}", lang_path.display()));
                LangBundle::default()
            }
        },
        Err(err) => {
            warnings.push(format!("could not read {}: {err}", lang_path.display()));
            LangBundle::default()
        }
    };

    LoadedBundle {
        source_dir: dir.to_path_buf(),
        config,
        lang,
        warnings,
    }
}

/// Load config/lang using the preferred sibling directory if present.
#[must_use]
pub fn load_from_disk(data_dir: &Path) -> LoadedBundle {
    let dir = resolve_config_dir(data_dir);
    load_from_dir(&dir)
}

/// Normalize a mob entity key to uppercase without `minecraft:` namespace.
#[must_use]
pub fn normalize_mob_key(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("minecraft:")
        .or_else(|| trimmed.strip_prefix("MINECRAFT:"))
        .unwrap_or(trimmed);
    stripped.to_ascii_uppercase()
}

/// Normalize a world/biome/reason name to lowercase without `minecraft:` namespace.
#[must_use]
pub fn normalize_name(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("minecraft:")
        .or_else(|| trimmed.strip_prefix("MINECRAFT:"))
        .unwrap_or(trimmed);
    stripped.to_ascii_lowercase()
}
