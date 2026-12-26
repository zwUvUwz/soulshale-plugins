//! Configuration loaders for sibling `../mcMMO/` (or plugin `data_dir()`):
//! - `config.yml`
//! - `experience.yml`
//! - `advanced.yml`
//! - `skillranks.yml`
//! - `party.yml`
//! - `treasures.yml`
//! - `fishing_treasures.yml`
//! - `world_blacklist.txt`
//! - `flatfile/formula.yml`

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_yaml::Value;

use crate::skills::SkillType;

/// XP formula curve mode matching `experience.yml -> Experience_Formula.Curve`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum XpCurve {
    /// `base + level * multiplier`
    #[default]
    Linear,
    /// `multiplier * level^exponent + base`
    Exponential,
}

/// Complete parsed mcMMO configuration bundle.
#[derive(Clone, Debug)]
pub struct RpgConfig {
    /// Resolved config directory (sibling `../mcMMO` when present, else `data_dir`).
    pub config_dir: PathBuf,
    /// Retro mode scales levels around 1-1000 instead of 1-100.
    pub retro_mode: bool,
    /// Power level cap (0 = unlimited).
    pub power_level_cap: i32,
    /// Auto-save interval in minutes.
    pub save_interval_minutes: u64,
    /// Play level-up sound effect.
    pub level_up_sounds: bool,
    /// Send title notifications on level-up.
    pub level_up_titles: bool,
    /// Broadcast milestone level-ups.
    pub level_up_broadcast_enabled: bool,
    /// Interval for milestone level-up broadcasts (e.g. 100).
    pub level_up_milestone_interval: i32,
    /// Enable party system (`party.yml`).
    pub party_enabled: bool,
    /// Maximum members per party (-1 = infinite).
    pub party_max_size: i32,
    /// Party friendly fire toggle.
    pub party_friendly_fire: bool,
    /// Party XP sharing range in blocks.
    pub party_share_range: f64,
    /// Base bonus multiplier for party XP sharing.
    pub party_exp_share_bonus_base: f64,
    /// Per-member bonus increase for party XP sharing.
    pub party_exp_share_bonus_increase: f64,
    /// Cap on party XP share bonus multiplier.
    pub party_exp_share_bonus_cap: f64,
    /// Active XP curve formula.
    pub xp_curve: XpCurve,
    /// Linear curve base XP (`Experience_Formula.Linear_Values.base`).
    pub linear_base: f64,
    /// Linear curve multiplier (`Experience_Formula.Linear_Values.multiplier`).
    pub linear_multiplier: f64,
    /// Exponential curve multiplier.
    pub exp_multiplier: f64,
    /// Exponential curve exponent.
    pub exp_exponent: f64,
    /// Exponential curve base.
    pub exp_base: f64,
    /// Global XP gain multiplier.
    pub global_xp_multiplier: f64,
    /// PVP XP gain multiplier.
    pub pvp_xp_multiplier: f64,
    /// Per-skill XP gain multipliers.
    pub skill_xp_multipliers: [f64; SkillType::COUNT],
    /// Per-skill level caps (0 = unlimited).
    pub skill_level_caps: [i32; SkillType::COUNT],
    /// Ability cooldowns in seconds keyed by `Abilities.Cooldowns.<name>`.
    pub ability_cooldowns: HashMap<String, u64>,
    /// Whether super abilities are enabled globally.
    pub abilities_enabled: bool,
    /// Ability length cap level (`advanced.yml`).
    pub ability_length_cap_level: i32,
    /// Ability length increase interval in levels (`advanced.yml`).
    pub ability_length_increase_level: i32,
    /// Bonus drop enabled flags per skill and block/material key (lowercase).
    pub bonus_drops: HashMap<SkillType, HashSet<String>>,
    /// Block XP rewards from `experience.yml -> Experience_Values.<Skill>.<Material>`.
    pub block_xp: HashMap<SkillType, HashMap<String, i64>>,
    /// Combat mob XP multipliers from `experience.yml -> Experience_Values.Combat.Multiplier`.
    pub combat_multipliers: HashMap<String, f64>,
    /// Fishing catch XP rewards from `experience.yml -> Experience_Values.Fishing`.
    pub fishing_xp: HashMap<String, i64>,
    /// Skill rank unlock thresholds from `skillranks.yml`.
    pub skill_ranks: HashMap<String, Vec<(String, Vec<i32>)>>,
    /// Excavation treasures loaded from `treasures.yml`.
    pub excavation_treasures: Vec<TreasureEntry>,
    /// Fishing treasures loaded from `fishing_treasures.yml`.
    pub fishing_treasures: Vec<FishingTreasureEntry>,
    /// Blacklisted world names (lowercase) from `world_blacklist.txt`.
    pub world_blacklist: HashSet<String>,
    /// Previous XP formula recorded in `flatfile/formula.yml`.
    pub previous_formula: String,
    /// Non-fatal parse warnings collected during load.
    pub warnings: Vec<String>,
}

/// Excavation treasure definition parsed from `treasures.yml`.
#[derive(Clone, Debug)]
pub struct TreasureEntry {
    /// Material identifier (uppercase, e.g. `DIAMOND`).
    pub material: String,
    /// Stack amount.
    pub amount: u32,
    /// Bonus XP awarded.
    pub xp: i64,
    /// Drop chance percentage (0.0..=100.0).
    pub drop_chance: f64,
    /// Standard mode minimum level.
    pub level_standard: i32,
    /// Retro mode minimum level.
    pub level_retro: i32,
    /// Block names (lowercase) that can drop this treasure.
    pub drops_from: Vec<String>,
}

/// Fishing treasure definition parsed from `fishing_treasures.yml`.
#[derive(Clone, Debug)]
pub struct FishingTreasureEntry {
    /// Material identifier (uppercase).
    pub material: String,
    /// Stack amount.
    pub amount: u32,
    /// Bonus XP awarded.
    pub xp: i64,
    /// Rarity tier (`COMMON`, `UNCOMMON`, `RARE`, `EPIC`, `LEGENDARY`, `MYTHIC`).
    pub rarity: String,
}

impl Default for RpgConfig {
    fn default() -> Self {
        Self {
            config_dir: PathBuf::from("plugins/rpgskills"),
            retro_mode: true,
            power_level_cap: 0,
            save_interval_minutes: 10,
            level_up_sounds: true,
            level_up_titles: true,
            level_up_broadcast_enabled: true,
            level_up_milestone_interval: 100,
            party_enabled: true,
            party_max_size: -1,
            party_friendly_fire: false,
            party_share_range: 75.0,
            party_exp_share_bonus_base: 1.1,
            party_exp_share_bonus_increase: 1.05,
            party_exp_share_bonus_cap: 1.5,
            xp_curve: XpCurve::Linear,
            linear_base: 1020.0,
            linear_multiplier: 20.0,
            exp_multiplier: 0.1,
            exp_exponent: 1.8,
            exp_base: 2000.0,
            global_xp_multiplier: 1.0,
            pvp_xp_multiplier: 1.0,
            skill_xp_multipliers: [1.0; SkillType::COUNT],
            skill_level_caps: [0; SkillType::COUNT],
            ability_cooldowns: HashMap::new(),
            abilities_enabled: true,
            ability_length_cap_level: 1000,
            ability_length_increase_level: 50,
            bonus_drops: HashMap::new(),
            block_xp: HashMap::new(),
            combat_multipliers: HashMap::new(),
            fishing_xp: HashMap::new(),
            skill_ranks: HashMap::new(),
            excavation_treasures: Vec::new(),
            fishing_treasures: Vec::new(),
            world_blacklist: HashSet::new(),
            previous_formula: "UNKNOWN".to_owned(),
            warnings: Vec::new(),
        }
    }
}

impl RpgConfig {
    /// Calculates XP needed to go from `level` to `level + 1` using the configured formula.
    #[must_use]
    pub fn xp_to_next_level(&self, level: i32) -> i64 {
        let lvl = f64::from(level.max(0));
        let raw = match self.xp_curve {
            XpCurve::Linear => self.linear_base + (lvl * self.linear_multiplier),
            XpCurve::Exponential => self.exp_multiplier * lvl.powf(self.exp_exponent) + self.exp_base,
        };
        if raw.is_finite() && raw >= 1.0 {
            raw.round() as i64
        } else {
            1
        }
    }

    /// Returns the effective level cap for `skill` (`None` means unlimited).
    #[must_use]
    pub fn level_cap_for(&self, skill: SkillType) -> Option<i32> {
        let cap = self.skill_level_caps[skill.index()];
        if cap > 0 { Some(cap) } else { None }
    }

    /// Applies global and per-skill XP multipliers to a base XP amount.
    #[must_use]
    pub fn apply_xp_multipliers(&self, skill: SkillType, base_xp: i64, is_pvp: bool) -> i64 {
        if base_xp <= 0 {
            return 0;
        }
        let mult = self.skill_xp_multipliers[skill.index()]
            * self.global_xp_multiplier
            * if is_pvp { self.pvp_xp_multiplier } else { 1.0 };
        let scaled = (base_xp as f64) * mult.max(0.0);
        if scaled.is_finite() && scaled >= 0.0 {
            scaled.round() as i64
        } else {
            base_xp
        }
    }

    /// Returns whether `world_name` is blacklisted.
    #[must_use]
    pub fn is_world_blacklisted(&self, world_name: &str) -> bool {
        self.world_blacklist
            .contains(&world_name.trim().to_ascii_lowercase())
    }

    /// Returns the configured ability cooldown in seconds (default 240s, Blast Mining 60s).
    #[must_use]
    pub fn ability_cooldown_secs(&self, skill: SkillType) -> u64 {
        let Some(key) = skill.ability_config_key() else {
            return 0;
        };
        self.ability_cooldowns.get(key).copied().unwrap_or(240)
    }

    /// Returns the super ability duration in seconds for `level`.
    #[must_use]
    pub fn ability_duration_secs(&self, level: i32) -> u64 {
        let inc = self.ability_length_increase_level.max(1);
        let cap = self.ability_length_cap_level.max(inc);
        let effective = level.clamp(0, cap);
        2 + (effective / inc) as u64
    }

    /// Returns double-drop chance percentage (`0.0..=100.0`) for a skill and level.
    /// Matches mcMMO's standard 0.1% per level (0.01% per retro level? No, 100% at level 1000 in retro / 100 in standard).
    #[must_use]
    pub fn bonus_drop_chance(&self, skill: SkillType, level: i32, material: &str) -> f64 {
        if !skill.has_bonus_drops() {
            return 0.0;
        }
        if let Some(set) = self.bonus_drops.get(&skill)
            && !set.is_empty()
            && !set.contains(&material.trim().to_ascii_lowercase())
        {
            return 0.0;
        }
        let max_level = if self.retro_mode { 1000.0 } else { 100.0 };
        let pct = (f64::from(level.max(0)) / max_level) * 100.0;
        pct.clamp(0.0, 100.0)
    }

    /// Looks up configured block XP for a gathering skill and material name.
    #[must_use]
    pub fn block_xp_for(&self, skill: SkillType, material: &str) -> Option<i64> {
        let key = material
            .trim()
            .strip_prefix("minecraft:")
            .unwrap_or(material.trim())
            .to_ascii_lowercase();
        self.block_xp.get(&skill)?.get(&key).copied()
    }
}

/// Resolves sibling `../mcMMO/` if it exists, otherwise falls back to `data_dir`.
#[must_use]
pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
    if let Some(parent) = data_dir.parent() {
        let sibling = parent.join("mcMMO");
        if sibling.is_dir() {
            return sibling;
        }
    }
    data_dir.to_path_buf()
}

/// Loads all mcMMO YAML/flatfile configs from `dir`. Missing optional files emit warnings
/// without failing startup.
#[must_use]
pub fn load_from_dir(dir: &Path) -> RpgConfig {
    let mut cfg = RpgConfig {
        config_dir: dir.to_path_buf(),
        ..RpgConfig::default()
    };

    if let Some(doc) = read_yaml(dir.join("config.yml"), &mut cfg.warnings) {
        parse_main_config(&doc, &mut cfg);
    }
    if let Some(doc) = read_yaml(dir.join("experience.yml"), &mut cfg.warnings) {
        parse_experience_config(&doc, &mut cfg);
    }
    if let Some(doc) = read_yaml(dir.join("advanced.yml"), &mut cfg.warnings) {
        parse_advanced_config(&doc, &mut cfg);
    }
    if let Some(doc) = read_yaml(dir.join("skillranks.yml"), &mut cfg.warnings) {
        parse_skillranks_config(&doc, &mut cfg);
    }
    if let Some(doc) = read_yaml(dir.join("party.yml"), &mut cfg.warnings)
        && let Some(enabled) = yaml_bool(&doc, &["Party", "Enabled"])
    {
        cfg.party_enabled = enabled;
    }
    if let Some(doc) = read_yaml(dir.join("treasures.yml"), &mut cfg.warnings) {
        parse_treasures_config(&doc, &mut cfg);
    }
    if let Some(doc) = read_yaml(dir.join("fishing_treasures.yml"), &mut cfg.warnings) {
        parse_fishing_treasures_config(&doc, &mut cfg);
    }
    if let Some(doc) = read_yaml(dir.join("flatfile").join("formula.yml"), &mut cfg.warnings)
        && let Some(prev) = yaml_str(&doc, &["Previous_Formula"])
    {
        cfg.previous_formula = prev.to_owned();
    }

    let blacklist_path = dir.join("world_blacklist.txt");
    if blacklist_path.is_file()
        && let Ok(text) = fs::read_to_string(&blacklist_path)
    {
        for line in text.lines() {
            let trimmed = line.trim();
            if !trimmed.is_empty() && !trimmed.starts_with('#') {
                cfg.world_blacklist.insert(trimmed.to_ascii_lowercase());
            }
        }
    }

    cfg
}

fn read_yaml(path: PathBuf, warnings: &mut Vec<String>) -> Option<Value> {
    if !path.is_file() {
        return None;
    }
    match fs::read_to_string(&path) {
        Ok(text) => match serde_yaml::from_str::<Value>(&text) {
            Ok(v) => Some(v),
            Err(e) => {
                warnings.push(format!("failed to parse {}: {e}", path.display()));
                None
            }
        },
        Err(e) => {
            warnings.push(format!("failed to read {}: {e}", path.display()));
            None
        }
    }
}

fn yaml_get<'a>(root: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut cur = root;
    for key in path {
        cur = cur.as_mapping()?.get(Value::String((*key).to_owned()))?;
    }
    Some(cur)
}

fn yaml_bool(root: &Value, path: &[&str]) -> Option<bool> {
    yaml_get(root, path)?.as_bool()
}

fn yaml_i64(root: &Value, path: &[&str]) -> Option<i64> {
    let v = yaml_get(root, path)?;
    v.as_i64()
        .or_else(|| v.as_u64().and_then(|u| i64::try_from(u).ok()))
        .or_else(|| v.as_f64().map(|f| f.round() as i64))
}

fn yaml_f64(root: &Value, path: &[&str]) -> Option<f64> {
    let v = yaml_get(root, path)?;
    v.as_f64()
        .or_else(|| v.as_i64().map(|i| i as f64))
        .or_else(|| v.as_u64().map(|u| u as f64))
}

fn yaml_str<'a>(root: &'a Value, path: &[&str]) -> Option<&'a str> {
    yaml_get(root, path)?.as_str()
}

fn parse_main_config(doc: &Value, cfg: &mut RpgConfig) {
    if let Some(v) = yaml_bool(doc, &["General", "RetroMode", "Enabled"]) {
        cfg.retro_mode = v;
    }
    if let Some(v) = yaml_i64(doc, &["General", "Power_Level_Cap"]) {
        cfg.power_level_cap = v.clamp(0, i32::MAX as i64) as i32;
    }
    if let Some(v) = yaml_i64(doc, &["General", "Save_Interval"]) {
        cfg.save_interval_minutes = v.max(1) as u64;
    }
    if let Some(v) = yaml_bool(doc, &["General", "LevelUp_Sounds"]) {
        cfg.level_up_sounds = v;
    }
    if let Some(v) = yaml_bool(doc, &["General", "Level_Up_Chat_Broadcasts", "Enabled"]) {
        cfg.level_up_broadcast_enabled = v;
    }
    if let Some(v) = yaml_i64(
        doc,
        &["General", "Level_Up_Chat_Broadcasts", "Milestone_Interval"],
    ) {
        cfg.level_up_milestone_interval = v.max(1).min(i32::MAX as i64) as i32;
    }

    if let Some(v) = yaml_bool(doc, &["Party", "FriendlyFire"]) {
        cfg.party_friendly_fire = v;
    }
    if let Some(v) = yaml_i64(doc, &["Party", "MaxSize"]) {
        cfg.party_max_size = v.clamp(-1, i32::MAX as i64) as i32;
    }
    if let Some(v) = yaml_f64(doc, &["Party", "Sharing", "Range"]) {
        cfg.party_share_range = v.max(0.0);
    }
    if let Some(v) = yaml_f64(doc, &["Party", "Sharing", "ExpShare_bonus_base"]) {
        cfg.party_exp_share_bonus_base = v.max(1.0);
    }
    if let Some(v) = yaml_f64(doc, &["Party", "Sharing", "ExpShare_bonus_increase"]) {
        cfg.party_exp_share_bonus_increase = v.max(0.0);
    }
    if let Some(v) = yaml_f64(doc, &["Party", "Sharing", "ExpShare_bonus_cap"]) {
        cfg.party_exp_share_bonus_cap = v.max(1.0);
    }

    if let Some(v) = yaml_bool(doc, &["Abilities", "Enabled"]) {
        cfg.abilities_enabled = v;
    }
    if let Some(map) = yaml_get(doc, &["Abilities", "Cooldowns"]).and_then(Value::as_mapping) {
        for (k, v) in map {
            if let (Some(name), Some(secs)) = (k.as_str(), v.as_u64().or_else(|| v.as_i64().and_then(|i| u64::try_from(i).ok()))) {
                cfg.ability_cooldowns.insert(name.to_owned(), secs);
            }
        }
    }

    for skill in SkillType::ALL {
        if let Some(cap) = yaml_i64(doc, &["Skills", skill.display_name(), "Level_Cap"]) {
            cfg.skill_level_caps[skill.index()] = cap.clamp(0, i32::MAX as i64) as i32;
        }
    }

    if let Some(bonus_map) = yaml_get(doc, &["Bonus_Drops"]).and_then(Value::as_mapping) {
        for (skill_key, entries) in bonus_map {
            let (Some(sk_str), Some(entry_map)) = (skill_key.as_str(), entries.as_mapping()) else {
                continue;
            };
            let Some(skill) = SkillType::parse(sk_str) else {
                continue;
            };
            let set = cfg.bonus_drops.entry(skill).or_default();
            for (mat_key, enabled_val) in entry_map {
                if let (Some(mat), Some(true)) = (mat_key.as_str(), enabled_val.as_bool()) {
                    set.insert(mat.to_ascii_lowercase());
                }
            }
        }
    }
}

fn parse_experience_config(doc: &Value, cfg: &mut RpgConfig) {
    if let Some(curve) = yaml_str(doc, &["Experience_Formula", "Curve"]) {
        cfg.xp_curve = if curve.eq_ignore_ascii_case("EXPONENTIAL") {
            XpCurve::Exponential
        } else {
            XpCurve::Linear
        };
    }
    if let Some(v) = yaml_f64(doc, &["Experience_Formula", "Linear_Values", "base"]) {
        cfg.linear_base = v;
    }
    if let Some(v) = yaml_f64(doc, &["Experience_Formula", "Linear_Values", "multiplier"]) {
        cfg.linear_multiplier = v;
    }
    if let Some(v) = yaml_f64(
        doc,
        &["Experience_Formula", "Exponential_Values", "multiplier"],
    ) {
        cfg.exp_multiplier = v;
    }
    if let Some(v) = yaml_f64(
        doc,
        &["Experience_Formula", "Exponential_Values", "exponent"],
    ) {
        cfg.exp_exponent = v;
    }
    if let Some(v) = yaml_f64(doc, &["Experience_Formula", "Exponential_Values", "base"]) {
        cfg.exp_base = v;
    }
    if let Some(v) = yaml_f64(doc, &["Experience_Formula", "Multiplier", "Global"]) {
        cfg.global_xp_multiplier = v.max(0.0);
    }
    if let Some(v) = yaml_f64(doc, &["Experience_Formula", "Multiplier", "PVP"]) {
        cfg.pvp_xp_multiplier = v.max(0.0);
    }
    if let Some(map) =
        yaml_get(doc, &["Experience_Formula", "Skill_Multiplier"]).and_then(Value::as_mapping)
    {
        for (k, v) in map {
            if let (Some(name), Some(mult)) = (
                k.as_str(),
                v.as_f64().or_else(|| v.as_i64().map(|i| i as f64)),
            ) && let Some(skill) = SkillType::parse(name)
            {
                cfg.skill_xp_multipliers[skill.index()] = mult.max(0.0);
            }
        }
    }

    // Block XP tables for gathering skills
    for skill in [
        SkillType::Mining,
        SkillType::Woodcutting,
        SkillType::Herbalism,
        SkillType::Excavation,
        SkillType::Smelting,
    ] {
        if let Some(map) =
            yaml_get(doc, &["Experience_Values", skill.display_name()]).and_then(Value::as_mapping)
        {
            let table = cfg.block_xp.entry(skill).or_default();
            for (k, v) in map {
                if let (Some(mat), Some(xp)) = (
                    k.as_str(),
                    v.as_i64()
                        .or_else(|| v.as_u64().and_then(|u| i64::try_from(u).ok())),
                ) {
                    table.insert(mat.to_ascii_lowercase(), xp);
                }
            }
        }
    }

    if let Some(map) =
        yaml_get(doc, &["Experience_Values", "Fishing"]).and_then(Value::as_mapping)
    {
        for (k, v) in map {
            if let (Some(name), Some(xp)) = (
                k.as_str(),
                v.as_i64()
                    .or_else(|| v.as_u64().and_then(|u| i64::try_from(u).ok())),
            ) {
                cfg.fishing_xp.insert(name.to_ascii_lowercase(), xp);
            }
        }
    }

    if let Some(map) =
        yaml_get(doc, &["Experience_Values", "Combat", "Multiplier"]).and_then(Value::as_mapping)
    {
        for (k, v) in map {
            if let (Some(name), Some(mult)) = (
                k.as_str(),
                v.as_f64().or_else(|| v.as_i64().map(|i| i as f64)),
            ) {
                cfg.combat_multipliers.insert(name.to_ascii_lowercase(), mult);
            }
        }
    }
}

fn parse_advanced_config(doc: &Value, cfg: &mut RpgConfig) {
    if let Some(v) = yaml_bool(doc, &["Feedback", "Events", "XP", "SendTitles"]) {
        cfg.level_up_titles = v;
    }
    let mode = if cfg.retro_mode {
        "RetroMode"
    } else {
        "Standard"
    };
    if let Some(v) = yaml_i64(
        doc,
        &["Skills", "General", "Ability", "Length", mode, "CapLevel"],
    ) {
        cfg.ability_length_cap_level = v.max(1).min(i32::MAX as i64) as i32;
    }
    if let Some(v) = yaml_i64(
        doc,
        &[
            "Skills",
            "General",
            "Ability",
            "Length",
            mode,
            "IncreaseLevel",
        ],
    ) {
        cfg.ability_length_increase_level = v.max(1).min(i32::MAX as i64) as i32;
    }
}

fn parse_skillranks_config(doc: &Value, cfg: &mut RpgConfig) {
    let Some(root) = doc.as_mapping() else {
        return;
    };
    let mode = if cfg.retro_mode {
        "RetroMode"
    } else {
        "Standard"
    };
    for (skill_key, sub_val) in root {
        let (Some(skill_name), Some(sub_map)) = (skill_key.as_str(), sub_val.as_mapping()) else {
            continue;
        };
        let mut subskills = Vec::new();
        for (sub_key, mode_val) in sub_map {
            let (Some(sub_name), Some(ranks_map)) = (
                sub_key.as_str(),
                yaml_get(mode_val, &[mode]).and_then(Value::as_mapping),
            ) else {
                continue;
            };
            let mut ranks: Vec<(u32, i32)> = Vec::new();
            for (rk, rv) in ranks_map {
                let Some(rk_str) = rk.as_str() else { continue };
                let num = rk_str
                    .strip_prefix("Rank_")
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(0);
                let lvl = rv
                    .as_i64()
                    .or_else(|| rv.as_u64().and_then(|u| i64::try_from(u).ok()))
                    .unwrap_or(0) as i32;
                ranks.push((num, lvl));
            }
            ranks.sort_by_key(|(n, _)| *n);
            subskills.push((
                sub_name.to_owned(),
                ranks.into_iter().map(|(_, l)| l).collect(),
            ));
        }
        cfg.skill_ranks.insert(skill_name.to_owned(), subskills);
    }
}

fn parse_treasures_config(doc: &Value, cfg: &mut RpgConfig) {
    let Some(excav) = yaml_get(doc, &["Excavation"]).and_then(Value::as_mapping) else {
        return;
    };
    for (mat_key, entry_val) in excav {
        let Some(material) = mat_key.as_str() else {
            continue;
        };
        let amount = yaml_i64(entry_val, &["Amount"]).unwrap_or(1).max(1) as u32;
        let xp = yaml_i64(entry_val, &["XP"]).unwrap_or(0).max(0);
        let drop_chance = yaml_f64(entry_val, &["Drop_Chance"]).unwrap_or(0.0);
        let level_standard =
            yaml_i64(entry_val, &["Level_Requirement", "Standard_Mode"]).unwrap_or(0) as i32;
        let level_retro =
            yaml_i64(entry_val, &["Level_Requirement", "Retro_Mode"]).unwrap_or(0) as i32;
        let drops_from = yaml_get(entry_val, &["Drops_From"])
            .and_then(Value::as_sequence)
            .map(|seq| {
                seq.iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.to_ascii_lowercase())
                    .collect()
            })
            .unwrap_or_default();
        cfg.excavation_treasures.push(TreasureEntry {
            material: material.to_owned(),
            amount,
            xp,
            drop_chance,
            level_standard,
            level_retro,
            drops_from,
        });
    }
}

fn parse_fishing_treasures_config(doc: &Value, cfg: &mut RpgConfig) {
    let Some(fishing) = yaml_get(doc, &["Fishing"]).and_then(Value::as_mapping) else {
        return;
    };
    for (mat_key, entry_val) in fishing {
        let Some(material) = mat_key.as_str() else {
            continue;
        };
        let amount = yaml_i64(entry_val, &["Amount"]).unwrap_or(1).max(1) as u32;
        let xp = yaml_i64(entry_val, &["XP"]).unwrap_or(0).max(0);
        let rarity = yaml_str(entry_val, &["Rarity"])
            .unwrap_or("COMMON")
            .to_owned();
        cfg.fishing_treasures.push(FishingTreasureEntry {
            material: material.to_owned(),
            amount,
            xp,
            rarity,
        });
    }
}
