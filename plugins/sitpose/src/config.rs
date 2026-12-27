//! Configuration and language loader directly compatible with sibling `../GSit/`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Parsed configuration matching GSit's `config.yml` layout.
#[derive(Clone, Debug)]
pub struct SitPoseConfig {
    /// Active language code (e.g. `"en_us"`).
    pub lang: String,
    /// Prefer client locale when matching language files exist.
    pub client_lang: bool,
    /// Stand up after taking damage.
    pub get_up_damage: bool,
    /// Stand up by sneaking.
    pub get_up_sneak: bool,
    /// Return player to original position when standing up.
    pub get_up_return: bool,
    /// Stand up when the block beneath breaks.
    pub get_up_break: bool,
    /// Allow sitting/posing in unsafe locations.
    pub allow_unsafe: bool,
    /// Allow only one player per block when true.
    pub same_block_rest: bool,
    /// Center the player horizontally on the block.
    pub center_block: bool,
    /// Show action-bar info message when sitting/posing/crawling.
    pub custom_message: bool,
    /// Sit click interaction settings.
    pub sit: SitOptions,
    /// Player-on-player sit settings.
    pub player_sit: PlayerSitOptions,
    /// Pose settings.
    pub pose: PoseOptions,
    /// Crawl settings.
    pub crawl: CrawlOptions,
    /// Restrict features to trusted players in regions (reserved hook).
    pub trusted_region_only: bool,
    /// Worlds where all features are disabled (lowercased).
    pub world_blacklist: HashSet<String>,
    /// Worlds where all features are enabled; if non-empty, other worlds are blocked.
    pub world_whitelist: HashSet<String>,
    /// Materials where sitting/posing is disabled (lowercased, stripped of `minecraft:`).
    pub material_blacklist: HashSet<String>,
    /// Commands blocked while sitting/posing/crawling (lowercased, no leading `/`).
    pub command_blacklist: HashSet<String>,
    /// Optional feature flags.
    pub feature_flags: Vec<String>,
}

/// Click-to-sit options (`Options.Sit`).
#[derive(Clone, Debug)]
pub struct SitOptions {
    /// Configured clickable material / tag rules.
    pub sit_materials: Vec<MaterialRule>,
    /// Only allow sitting on bottom halves of stairs/slabs.
    pub bottom_part_only: bool,
    /// Require an empty main hand for click-to-sit.
    pub empty_hand_only: bool,
    /// Maximum distance from block (`0.0` = unlimited).
    pub max_distance: f64,
    /// Default click-to-sit state when no DB row exists.
    pub default_sit_mode: bool,
}

/// Player-stack sitting options (`Options.PlayerSit`).
#[derive(Clone, Debug)]
pub struct PlayerSitOptions {
    /// Allow sitting on other players by right-clicking.
    pub allow_sit: bool,
    /// Allow sitting on NPCs.
    pub allow_sit_npc: bool,
    /// Maximum stack height (`0` = unlimited).
    pub max_stack: u32,
    /// Eject passengers when host sneaks.
    pub sneak_ejects: bool,
    /// Place dismounting player at bottom of stack.
    pub bottom_return: bool,
    /// Require empty main hand.
    pub empty_hand_only: bool,
    /// Maximum interaction distance (`0.0` = unlimited).
    pub max_distance: f64,
    /// Default player-sit toggle when no DB row exists.
    pub default_sit_mode: bool,
}

/// Pose options (`Options.Pose`).
#[derive(Clone, Debug)]
pub struct PoseOptions {
    /// Allow environment interactions while posing.
    pub interact: bool,
    /// Reset phantom rest timer when lying down.
    pub lay_rest: bool,
    /// Emit snoring sounds when lying down.
    pub lay_snoring_sounds: bool,
    /// Emit snoring sounds only at night.
    pub lay_snoring_night_only: bool,
    /// Count lying players toward night skip.
    pub lay_night_skip: bool,
}

/// Crawl options (`Options.Crawl`).
#[derive(Clone, Debug)]
pub struct CrawlOptions {
    /// Stand up from crawling by sneaking.
    pub get_up_sneak: bool,
    /// Double-sneak while looking down to start crawling.
    pub double_sneak: bool,
    /// Default crawl toggle when no DB row exists.
    pub default_crawl_mode: bool,
}

/// A parsed `SitMaterials` rule with optional custom height offset (`;offset`).
#[derive(Clone, Debug, PartialEq)]
pub struct MaterialRule {
    /// Raw entry from `config.yml`.
    pub raw: String,
    /// Pattern without offset, lowercased, with `minecraft:` stripped (may begin with `#`).
    pub pattern: String,
    /// Additional vertical seat offset specified via `;offset`.
    pub height_offset: f64,
}

impl MaterialRule {
    /// Parses a GSit `SitMaterials` entry such as `"#stairs"`, `"#slabs;0.1"`, `"moss_carpet"`.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let (pattern_part, offset_part) = match trimmed.split_once(';') {
            Some((p, o)) => (p.trim(), Some(o.trim())),
            None => (trimmed, None),
        };
        if pattern_part.is_empty() {
            return None;
        }
        let height_offset = offset_part
            .and_then(|o| o.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(0.0);
        let pattern = normalize_pattern(pattern_part);
        Some(Self {
            raw: trimmed.to_owned(),
            pattern,
            height_offset,
        })
    }

    /// Returns `true` if `block_id` matches this rule (exact material or GSit tag group).
    #[must_use]
    pub fn matches(&self, block_id: &str) -> bool {
        let id = strip_mc_namespace(block_id);
        if let Some(tag) = self.pattern.strip_prefix('#') {
            matches_block_tag(tag, id)
        } else {
            self.pattern == id
        }
    }
}

/// Strips optional `minecraft:` prefix and lowercases a block/tag identifier.
#[must_use]
pub fn strip_mc_namespace(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("minecraft:") {
        rest
    } else {
        trimmed
    }
}

fn normalize_pattern(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if let Some(tag) = lower.strip_prefix('#') {
        format!("#{}", strip_mc_namespace(tag))
    } else {
        strip_mc_namespace(&lower).to_owned()
    }
}

/// Matches common Minecraft block tags used by GSit (`#stairs`, `#slabs`, `#carpets`, `#wool_carpets`).
#[must_use]
pub fn matches_block_tag(tag: &str, block_id: &str) -> bool {
    let id = strip_mc_namespace(block_id);
    match tag {
        "stairs" => id.ends_with("_stairs"),
        "slabs" => id.ends_with("_slab"),
        "carpets" | "wool_carpets" => id.ends_with("_carpet") || id == "carpet",
        "beds" => id.ends_with("_bed"),
        "fences" => id.ends_with("_fence"),
        "walls" => id.ends_with("_wall"),
        "logs" => id.ends_with("_log") || id.ends_with("_wood") || id.ends_with("_stem"),
        "planks" => id.ends_with("_planks"),
        "pressure_plates" => id.ends_with("_pressure_plate"),
        "trapdoors" => id.ends_with("_trapdoor"),
        _ => false,
    }
}

/// Computed seat position relative to a clicked block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeatOffset {
    /// Horizontal X coordinate in world space.
    pub x: f64,
    /// Vertical Y coordinate in world space.
    pub y: f64,
    /// Horizontal Z coordinate in world space.
    pub z: f64,
}

/// Evaluates whether a clicked block allows sitting and computes the seat coordinate.
///
/// Respects `SitMaterials`, `MaterialBlacklist`, `bottom-part-only`, `center-block`,
/// and custom `;height_offset` values.
#[must_use]
pub fn match_seat_offset(
    cfg: &SitPoseConfig,
    block_id: &str,
    block_x: i32,
    block_y: i32,
    block_z: i32,
    props: &[(String, String)],
) -> Option<SeatOffset> {
    let lower_id = strip_mc_namespace(block_id).to_ascii_lowercase();
    if cfg.material_blacklist.contains(&lower_id) {
        return None;
    }
    let rule = cfg.sit.sit_materials.iter().find(|r| r.matches(&lower_id))?;

    let prop_val = |key: &str| -> Option<&str> {
        props
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    };

    let base_y = if lower_id.ends_with("_stairs") {
        let half = prop_val("half").unwrap_or("bottom");
        if cfg.sit.bottom_part_only && !half.eq_ignore_ascii_case("bottom") {
            return None;
        }
        if half.eq_ignore_ascii_case("top") {
            1.0
        } else {
            0.5
        }
    } else if lower_id.ends_with("_slab") {
        let slab_type = prop_val("type").unwrap_or("bottom");
        if cfg.sit.bottom_part_only && !slab_type.eq_ignore_ascii_case("bottom") {
            return None;
        }
        if slab_type.eq_ignore_ascii_case("double") || slab_type.eq_ignore_ascii_case("top") {
            1.0
        } else {
            0.5
        }
    } else if lower_id.ends_with("_carpet") || lower_id == "carpet" {
        0.0625
    } else if lower_id == "snow" {
        let layers = prop_val("layers")
            .and_then(|v| v.parse::<u8>().ok())
            .unwrap_or(1)
            .clamp(1, 8);
        f64::from(layers) / 8.0
    } else {
        1.0
    };

    let (x, z) = if cfg.center_block {
        (f64::from(block_x) + 0.5, f64::from(block_z) + 0.5)
    } else {
        (f64::from(block_x), f64::from(block_z))
    };

    Some(SeatOffset {
        x,
        y: f64::from(block_y) + base_y + rule.height_offset,
        z,
    })
}

impl SitPoseConfig {
    /// Returns `true` if features are allowed in `world_name`.
    #[must_use]
    pub fn is_world_allowed(&self, world_name: &str) -> bool {
        let lower = world_name.trim().to_ascii_lowercase();
        if self.world_blacklist.contains(&lower) {
            return false;
        }
        if !self.world_whitelist.is_empty() {
            return self.world_whitelist.contains(&lower);
        }
        true
    }

    /// Returns `true` if the command name (with or without leading `/`) is blocked while active.
    #[must_use]
    pub fn is_command_blocked(&self, command_line: &str) -> bool {
        let trimmed = command_line.trim().trim_start_matches('/');
        let base = trimmed
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let base_no_ns = base.rsplit_once(':').map(|(_, r)| r).unwrap_or(&base);
        self.command_blacklist.contains(&base) || self.command_blacklist.contains(base_no_ns)
    }
}

impl Default for SitPoseConfig {
    fn default() -> Self {
        let default_materials = [
            "#stairs",
            "#slabs",
            "#carpets",
            "#wool_carpets",
            "moss_carpet",
            "pale_moss_carpet",
            "snow",
        ]
        .into_iter()
        .filter_map(MaterialRule::parse)
        .collect();

        let mut command_blacklist = HashSet::new();
        command_blacklist.insert("skin".to_owned());
        command_blacklist.insert("nick".to_owned());

        Self {
            lang: "en_us".to_owned(),
            client_lang: true,
            get_up_damage: false,
            get_up_sneak: true,
            get_up_return: false,
            get_up_break: true,
            allow_unsafe: false,
            same_block_rest: false,
            center_block: true,
            custom_message: true,
            sit: SitOptions {
                sit_materials: default_materials,
                bottom_part_only: true,
                empty_hand_only: true,
                max_distance: 0.0,
                default_sit_mode: true,
            },
            player_sit: PlayerSitOptions {
                allow_sit: true,
                allow_sit_npc: true,
                max_stack: 0,
                sneak_ejects: true,
                bottom_return: false,
                empty_hand_only: true,
                max_distance: 0.0,
                default_sit_mode: true,
            },
            pose: PoseOptions {
                interact: false,
                lay_rest: true,
                lay_snoring_sounds: false,
                lay_snoring_night_only: true,
                lay_night_skip: true,
            },
            crawl: CrawlOptions {
                get_up_sneak: true,
                double_sneak: false,
                default_crawl_mode: true,
            },
            trusted_region_only: false,
            world_blacklist: HashSet::new(),
            world_whitelist: HashSet::new(),
            material_blacklist: HashSet::new(),
            command_blacklist,
            feature_flags: Vec::new(),
        }
    }
}

/// Loaded language messages compatible with GSit's `lang/*.yml`.
#[derive(Clone, Debug)]
pub struct LangBundle {
    /// Plugin prefix substituted for `[P]`.
    pub prefix: String,
    /// Raw message map keyed by YAML entry name under `Plugin` or `Messages`.
    pub messages: HashMap<String, String>,
}

impl Default for LangBundle {
    fn default() -> Self {
        let mut messages = HashMap::new();
        messages.insert(
            "plugin-reload".to_owned(),
            "[P]&a The plugin was successfully reloaded.".to_owned(),
        );
        messages.insert(
            "command-permission-error".to_owned(),
            "[P]&c You don't have permission to use this command!".to_owned(),
        );
        messages.insert(
            "command-sender-error".to_owned(),
            "[P]&c You can't run this command!".to_owned(),
        );
        messages.insert(
            "command-gsit-toggle-on".to_owned(),
            "[P]&a You have enabled&6 sit&a click-interactions.".to_owned(),
        );
        messages.insert(
            "command-gsit-toggle-off".to_owned(),
            "[P]&a You have disabled&6 sit&a click-interactions.".to_owned(),
        );
        messages.insert(
            "command-gsit-playertoggle-on".to_owned(),
            "[P]&a You have enabled&6 playersit&a click-interactions.".to_owned(),
        );
        messages.insert(
            "command-gsit-playertoggle-off".to_owned(),
            "[P]&a You have disabled&6 playersit&a click-interactions.".to_owned(),
        );
        messages.insert(
            "command-gcrawl-toggle-on".to_owned(),
            "[P]&a You have enabled&6 crawl&a double-sneak.".to_owned(),
        );
        messages.insert(
            "command-gcrawl-toggle-off".to_owned(),
            "[P]&a You have disabled&6 crawl&a double-sneak.".to_owned(),
        );
        messages.insert(
            "action-sit-world-error".to_owned(),
            "[P]&c You can't sit in this world!".to_owned(),
        );
        messages.insert(
            "action-sit-kick-error".to_owned(),
            "[P]&c Someone is already sitting here!".to_owned(),
        );
        messages.insert(
            "action-sit-location-error".to_owned(),
            "[P]&c You can't sit here!".to_owned(),
        );
        messages.insert(
            "action-pose-kick-error".to_owned(),
            "[P]&c Someone is already posing here!".to_owned(),
        );
        messages.insert(
            "action-sit-info".to_owned(),
            "&6Sneak&a to get up".to_owned(),
        );
        messages.insert(
            "action-playersit-info".to_owned(),
            "&6Sneak&a to get up".to_owned(),
        );
        messages.insert(
            "action-pose-world-error".to_owned(),
            "[P]&c You can't pose in this world!".to_owned(),
        );
        messages.insert(
            "action-pose-info".to_owned(),
            "&6Sneak&a to get up".to_owned(),
        );
        messages.insert(
            "action-crawl-world-error".to_owned(),
            "[P]&c You can't crawl in this world!".to_owned(),
        );
        messages.insert(
            "action-crawl-info".to_owned(),
            "&6Sneak&a to get up".to_owned(),
        );
        messages.insert(
            "action-blocked-error".to_owned(),
            "[P]&c You are not allowed to run this command right now!".to_owned(),
        );
        Self {
            prefix: "&7[&6GSit&7]".to_owned(),
            messages,
        }
    }
}

impl LangBundle {
    /// Renders a message key with `[P]` prefix expansion.
    #[must_use]
    pub fn get(&self, key: &str) -> String {
        let raw = self
            .messages
            .get(key)
            .map(String::as_str)
            .unwrap_or(key);
        raw.replace("[P]", &self.prefix)
            .replace("<lang:key.sneak>", "Sneak")
    }

    /// Renders a message key and replaces `%Placeholder%` pairs.
    #[must_use]
    pub fn format(&self, key: &str, vars: &[(&str, &str)]) -> String {
        let mut out = self.get(key);
        for (k, v) in vars {
            out = out.replace(&format!("%{k}%"), v);
        }
        out
    }
}

/// Result of loading configuration and language files from disk.
#[derive(Clone, Debug)]
pub struct LoadedConfig {
    /// Directory resolved as config root (`../GSit` when present, else `data_dir`).
    pub config_dir: PathBuf,
    /// Parsed config.
    pub config: SitPoseConfig,
    /// Parsed language messages.
    pub lang: LangBundle,
    /// Non-fatal load warnings.
    pub warnings: Vec<String>,
}

/// Resolves sibling `../GSit` if its `config.yml` exists, otherwise returns `data_dir`.
#[must_use]
pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
    if let Some(parent) = data_dir.parent() {
        let sibling = parent.join("GSit");
        if sibling.join("config.yml").is_file() {
            return sibling;
        }
    }
    data_dir.to_path_buf()
}

/// Resolves sibling `../GSit/data/data.db` if `../GSit` exists, otherwise `data_dir/data.db`.
#[must_use]
pub fn resolve_db_path(data_dir: &Path) -> PathBuf {
    if let Some(parent) = data_dir.parent() {
        let sibling = parent.join("GSit").join("data").join("data.db");
        if sibling.is_file() {
            return sibling;
        }
    }
    data_dir.join("data.db")
}

/// Loads config and language files preferring sibling `../GSit/`.
#[must_use]
pub fn load_from_disk(data_dir: &Path) -> LoadedConfig {
    let config_dir = resolve_config_dir(data_dir);
    load_from_dir(&config_dir)
}

/// Loads config and language files directly from `dir`.
#[must_use]
pub fn load_from_dir(dir: &Path) -> LoadedConfig {
    let mut warnings = Vec::new();
    let cfg_path = dir.join("config.yml");
    let config = if cfg_path.is_file() {
        match fs::read_to_string(&cfg_path) {
            Ok(content) => match parse_config_yaml(&content) {
                Ok(cfg) => cfg,
                Err(err) => {
                    warnings.push(format!("failed to parse {}: {err}", cfg_path.display()));
                    SitPoseConfig::default()
                }
            },
            Err(err) => {
                warnings.push(format!("failed to read {}: {err}", cfg_path.display()));
                SitPoseConfig::default()
            }
        }
    } else {
        SitPoseConfig::default()
    };

    let lang_path = dir.join("lang").join(format!("{}.yml", config.lang));
    let lang = if lang_path.is_file() {
        match fs::read_to_string(&lang_path) {
            Ok(content) => match parse_lang_yaml(&content) {
                Ok(bundle) => bundle,
                Err(err) => {
                    warnings.push(format!("failed to parse {}: {err}", lang_path.display()));
                    LangBundle::default()
                }
            },
            Err(err) => {
                warnings.push(format!("failed to read {}: {err}", lang_path.display()));
                LangBundle::default()
            }
        }
    } else {
        LangBundle::default()
    };

    LoadedConfig {
        config_dir: dir.to_path_buf(),
        config,
        lang,
        warnings,
    }
}

/// Parses a GSit `config.yml` string into [`SitPoseConfig`].
pub fn parse_config_yaml(yaml: &str) -> Result<SitPoseConfig, serde_yaml::Error> {
    let raw: RawConfig = serde_yaml::from_str(yaml)?;
    let mut cfg = SitPoseConfig::default();

    if let Some(lang) = raw.lang {
        if let Some(v) = lang.lang {
            cfg.lang = v;
        }
        if let Some(v) = lang.client_lang {
            cfg.client_lang = v;
        }
    }
    if let Some(opts) = raw.options {
        if let Some(v) = opts.get_up_damage {
            cfg.get_up_damage = v;
        }
        if let Some(v) = opts.get_up_sneak {
            cfg.get_up_sneak = v;
        }
        if let Some(v) = opts.get_up_return {
            cfg.get_up_return = v;
        }
        if let Some(v) = opts.get_up_break {
            cfg.get_up_break = v;
        }
        if let Some(v) = opts.allow_unsafe {
            cfg.allow_unsafe = v;
        }
        if let Some(v) = opts.same_block_rest {
            cfg.same_block_rest = v;
        }
        if let Some(v) = opts.center_block {
            cfg.center_block = v;
        }
        if let Some(v) = opts.custom_message {
            cfg.custom_message = v;
        }
        if let Some(v) = opts.trusted_region_only {
            cfg.trusted_region_only = v;
        }
        if let Some(list) = opts.world_blacklist {
            cfg.world_blacklist = list.into_iter().map(|s| s.to_ascii_lowercase()).collect();
        }
        if let Some(list) = opts.world_whitelist {
            cfg.world_whitelist = list.into_iter().map(|s| s.to_ascii_lowercase()).collect();
        }
        if let Some(list) = opts.material_blacklist {
            cfg.material_blacklist = list
                .into_iter()
                .map(|s| strip_mc_namespace(&s).to_ascii_lowercase())
                .collect();
        }
        if let Some(list) = opts.command_blacklist {
            cfg.command_blacklist = list
                .into_iter()
                .map(|s| s.trim_start_matches('/').to_ascii_lowercase())
                .collect();
        }
        if let Some(list) = opts.feature_flags {
            cfg.feature_flags = list;
        }
        if let Some(sit) = opts.sit {
            if let Some(mats) = sit.sit_materials {
                cfg.sit.sit_materials = mats
                    .iter()
                    .filter_map(|m| MaterialRule::parse(m))
                    .collect();
            }
            if let Some(v) = sit.bottom_part_only {
                cfg.sit.bottom_part_only = v;
            }
            if let Some(v) = sit.empty_hand_only {
                cfg.sit.empty_hand_only = v;
            }
            if let Some(v) = sit.max_distance {
                cfg.sit.max_distance = v;
            }
            if let Some(v) = sit.sit_message {
                cfg.custom_message = v;
            }
            if let Some(v) = sit.default_sit_mode {
                cfg.sit.default_sit_mode = v;
            }
        }
        if let Some(ps) = opts.player_sit {
            if let Some(v) = ps.allow_sit {
                cfg.player_sit.allow_sit = v;
            }
            if let Some(v) = ps.allow_sit_npc {
                cfg.player_sit.allow_sit_npc = v;
            }
            if let Some(v) = ps.max_stack {
                cfg.player_sit.max_stack = v;
            }
            if let Some(v) = ps.sneak_ejects {
                cfg.player_sit.sneak_ejects = v;
            }
            if let Some(v) = ps.bottom_return {
                cfg.player_sit.bottom_return = v;
            }
            if let Some(v) = ps.empty_hand_only {
                cfg.player_sit.empty_hand_only = v;
            }
            if let Some(v) = ps.max_distance {
                cfg.player_sit.max_distance = v;
            }
            if let Some(v) = ps.sit_message {
                cfg.custom_message = cfg.custom_message || v;
            }
            if let Some(v) = ps.default_sit_mode {
                cfg.player_sit.default_sit_mode = v;
            }
        }
        if let Some(pose) = opts.pose {
            if let Some(v) = pose.interact {
                cfg.pose.interact = v;
            }
            if let Some(v) = pose.lay_rest {
                cfg.pose.lay_rest = v;
            }
            if let Some(v) = pose.lay_snoring_sounds {
                cfg.pose.lay_snoring_sounds = v;
            }
            if let Some(v) = pose.lay_snoring_night_only {
                cfg.pose.lay_snoring_night_only = v;
            }
            if let Some(v) = pose.lay_night_skip {
                cfg.pose.lay_night_skip = v;
            }
        }
        if let Some(crawl) = opts.crawl {
            if let Some(v) = crawl.get_up_sneak {
                cfg.crawl.get_up_sneak = v;
            }
            if let Some(v) = crawl.double_sneak {
                cfg.crawl.double_sneak = v;
            }
            if let Some(v) = crawl.default_crawl_mode {
                cfg.crawl.default_crawl_mode = v;
            }
        }
    }

    Ok(cfg)
}

/// Parses a GSit `lang/*.yml` file into [`LangBundle`].
pub fn parse_lang_yaml(yaml: &str) -> Result<LangBundle, serde_yaml::Error> {
    let raw: RawLang = serde_yaml::from_str(yaml)?;
    let mut bundle = LangBundle::default();
    if let Some(plugin) = raw.plugin {
        for (k, v) in plugin {
            if k == "plugin-prefix" {
                bundle.prefix = v.clone();
            }
            bundle.messages.insert(k, v);
        }
    }
    if let Some(msgs) = raw.messages {
        for (k, v) in msgs {
            bundle.messages.insert(k, v);
        }
    }
    Ok(bundle)
}

#[derive(Deserialize)]
struct RawConfig {
    #[serde(rename = "Lang")]
    lang: Option<RawLangSection>,
    #[serde(rename = "Options")]
    options: Option<RawOptions>,
}

#[derive(Deserialize)]
struct RawLangSection {
    lang: Option<String>,
    #[serde(rename = "client-lang")]
    client_lang: Option<bool>,
}

#[derive(Deserialize)]
struct RawOptions {
    #[serde(rename = "get-up-damage")]
    get_up_damage: Option<bool>,
    #[serde(rename = "get-up-sneak")]
    get_up_sneak: Option<bool>,
    #[serde(rename = "get-up-return")]
    get_up_return: Option<bool>,
    #[serde(rename = "get-up-break")]
    get_up_break: Option<bool>,
    #[serde(rename = "allow-unsafe")]
    allow_unsafe: Option<bool>,
    #[serde(rename = "same-block-rest")]
    same_block_rest: Option<bool>,
    #[serde(rename = "center-block")]
    center_block: Option<bool>,
    #[serde(rename = "custom-message")]
    custom_message: Option<bool>,
    #[serde(rename = "Sit")]
    sit: Option<RawSit>,
    #[serde(rename = "PlayerSit")]
    player_sit: Option<RawPlayerSit>,
    #[serde(rename = "Pose")]
    pose: Option<RawPose>,
    #[serde(rename = "Crawl")]
    crawl: Option<RawCrawl>,
    #[serde(rename = "trusted-region-only")]
    trusted_region_only: Option<bool>,
    #[serde(rename = "WorldBlacklist")]
    world_blacklist: Option<Vec<String>>,
    #[serde(rename = "WorldWhitelist")]
    world_whitelist: Option<Vec<String>>,
    #[serde(rename = "MaterialBlacklist")]
    material_blacklist: Option<Vec<String>>,
    #[serde(rename = "CommandBlacklist")]
    command_blacklist: Option<Vec<String>>,
    #[serde(rename = "FeatureFlags")]
    feature_flags: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct RawSit {
    #[serde(rename = "SitMaterials")]
    sit_materials: Option<Vec<String>>,
    #[serde(rename = "bottom-part-only")]
    bottom_part_only: Option<bool>,
    #[serde(rename = "empty-hand-only")]
    empty_hand_only: Option<bool>,
    #[serde(rename = "max-distance")]
    max_distance: Option<f64>,
    #[serde(rename = "sit-message")]
    sit_message: Option<bool>,
    #[serde(rename = "default-sit-mode")]
    default_sit_mode: Option<bool>,
}

#[derive(Deserialize)]
struct RawPlayerSit {
    #[serde(rename = "allow-sit")]
    allow_sit: Option<bool>,
    #[serde(rename = "allow-sit-npc")]
    allow_sit_npc: Option<bool>,
    #[serde(rename = "max-stack")]
    max_stack: Option<u32>,
    #[serde(rename = "sneak-ejects")]
    sneak_ejects: Option<bool>,
    #[serde(rename = "bottom-return")]
    bottom_return: Option<bool>,
    #[serde(rename = "empty-hand-only")]
    empty_hand_only: Option<bool>,
    #[serde(rename = "max-distance")]
    max_distance: Option<f64>,
    #[serde(rename = "sit-message")]
    sit_message: Option<bool>,
    #[serde(rename = "default-sit-mode")]
    default_sit_mode: Option<bool>,
}

#[derive(Deserialize)]
struct RawPose {
    interact: Option<bool>,
    #[serde(rename = "lay-rest")]
    lay_rest: Option<bool>,
    #[serde(rename = "lay-snoring-sounds")]
    lay_snoring_sounds: Option<bool>,
    #[serde(rename = "lay-snoring-night-only")]
    lay_snoring_night_only: Option<bool>,
    #[serde(rename = "lay-night-skip")]
    lay_night_skip: Option<bool>,
}

#[derive(Deserialize)]
struct RawCrawl {
    #[serde(rename = "get-up-sneak")]
    get_up_sneak: Option<bool>,
    #[serde(rename = "double-sneak")]
    double_sneak: Option<bool>,
    #[serde(rename = "default-crawl-mode")]
    default_crawl_mode: Option<bool>,
}

#[derive(Deserialize)]
struct RawLang {
    #[serde(rename = "Plugin")]
    plugin: Option<HashMap<String, String>>,
    #[serde(rename = "Messages")]
    messages: Option<HashMap<String, String>>,
}
