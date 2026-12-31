//! UnlimitedNameTags schema v1..v7 `settings.yml` parser and configuration model.
//!
//! Directly reads `../UnlimitedNameTags/settings.yml` (falling back to `data_dir()/settings.yml`)
//! while preserving YAML declaration order of `nameTags` and supporting every schema version from
//! v1 (flat NameTag) through v7 (distance refresh culling).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_yaml::{Mapping, Value};

/// Current supported schema version matching `UnlimitedNameTags 2.0.1`.
pub const CURRENT_SCHEMA_VERSION: u32 = 7;

/// Default vertical offset matching UnlimitedNameTags v7.
pub const DEFAULT_GLOBAL_Y_OFFSET: f32 = 0.3;

/// Default view distance in UnlimitedNameTags (divided by 160.0 -> 0.375 view_range ≈ 24 blocks).
pub const DEFAULT_VIEW_DISTANCE: f32 = 60.0;

/// Display entity billboard constraint.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Billboard {
    /// Fixed orientation (protocol byte 0).
    Fixed,
    /// Rotates around vertical Y axis only (protocol byte 1).
    Vertical,
    /// Rotates around horizontal X axis only (protocol byte 2).
    Horizontal,
    /// Always faces camera on both axes (protocol byte 3).
    #[default]
    Center,
}

impl Billboard {
    /// Parses a case-insensitive billboard name.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "FIXED" => Some(Self::Fixed),
            "VERTICAL" => Some(Self::Vertical),
            "HORIZONTAL" => Some(Self::Horizontal),
            "CENTER" | "CENTRE" => Some(Self::Center),
            _ => None,
        }
    }

    /// Minecraft protocol byte for `Display` entity metadata index 15.
    #[must_use]
    pub const fn to_protocol_byte(self) -> u8 {
        match self {
            Self::Fixed => 0,
            Self::Vertical => 1,
            Self::Horizontal => 2,
            Self::Center => 3,
        }
    }

    /// Display name for debug/info output.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fixed => "FIXED",
            Self::Vertical => "VERTICAL",
            Self::Horizontal => "HORIZONTAL",
            Self::Center => "CENTER",
        }
    }
}

/// Text alignment inside a `minecraft:text_display`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextAlignment {
    /// Centered text (no alignment flag bit).
    #[default]
    Center,
    /// Left-aligned text (flag bit `0x08`).
    Left,
    /// Right-aligned text (flag bit `0x10`).
    Right,
}

impl TextAlignment {
    /// Parses a case-insensitive alignment name.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "CENTER" | "CENTRE" => Some(Self::Center),
            "LEFT" => Some(Self::Left),
            "RIGHT" => Some(Self::Right),
            _ => None,
        }
    }
}

/// Text formatting mode matching UnlimitedNameTags `behavior.format`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextFormat {
    /// Adventure MiniMessage only (`<red>`, `<gradient:...>`, `<color:#rrggbb>`).
    #[default]
    MiniMessage,
    /// Legacy `&` / `§` / `&#rrggbb` / `&x&r&r&g&g&b&b` / `{#hex}`.
    Legacy,
    /// MineDown-style `&#rrggbb&` + legacy codes.
    MineDown,
    /// Combined MiniMessage + legacy + hex + `corelib-api` tokens.
    Universal,
}

impl TextFormat {
    /// Parses a case-insensitive format name.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "MINIMESSAGE" | "MINI" => Some(Self::MiniMessage),
            "LEGACY" => Some(Self::Legacy),
            "MINEDOWN" => Some(Self::MineDown),
            "UNIVERSAL" | "ALL" => Some(Self::Universal),
            _ => None,
        }
    }

    /// Canonical name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MiniMessage => "MINIMESSAGE",
            Self::Legacy => "LEGACY",
            Self::MineDown => "MINEDOWN",
            Self::Universal => "UNIVERSAL",
        }
    }
}

/// Through-wall visibility policy (`visibility.throughWallMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ThroughWallMode {
    /// Fully visible through blocks (vanilla behavior).
    #[default]
    SeeThrough,
    /// Visible through blocks with dimmed opacity (`throughWallSettings.opacity`).
    Obscured,
    /// Hidden / despawned when line of sight is blocked (anti-wallhack).
    Hide,
}

impl ThroughWallMode {
    /// Parses a case-insensitive through-wall mode.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "SEE_THROUGH" | "SEETHROUGH" | "THROUGH" => Some(Self::SeeThrough),
            "OBSCURED" | "DIMMED" | "DIM" => Some(Self::Obscured),
            "HIDE" | "HIDDEN" | "NONE" => Some(Self::Hide),
            _ => None,
        }
    }

    /// Canonical name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SeeThrough => "SEE_THROUGH",
            Self::Obscured => "OBSCURED",
            Self::Hide => "HIDE",
        }
    }
}

/// Background & text flag settings for a display group (schema v4 unified `background`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackgroundConfig {
    /// When `false`, background ARGB is `0` (fully transparent).
    pub enabled: bool,
    /// RGB color `(r, g, b)` used when `enabled == true`.
    pub color: (u8, u8, u8),
    /// Alpha channel `0..=255` used when `enabled == true`.
    pub opacity: u8,
    /// Render text drop shadow (`display_text_flags` bit 0).
    pub shadowed: bool,
    /// Render text through blocks (`display_text_flags` bit 1).
    pub see_through: bool,
    /// Use Vanilla's default translucent black background (`display_text_flags` bit 2).
    pub default_background: bool,
}

impl Default for BackgroundConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            color: (0, 0, 0),
            opacity: 255,
            shadowed: false,
            see_through: false,
            default_background: false,
        }
    }
}

impl BackgroundConfig {
    /// Computes the packed ARGB `i32` for `TextDisplay` metadata index 25.
    #[must_use]
    pub const fn to_argb(self) -> i32 {
        if !self.enabled {
            return 0;
        }
        let u = ((self.opacity as u32) << 24)
            | ((self.color.0 as u32) << 16)
            | ((self.color.1 as u32) << 8)
            | (self.color.2 as u32);
        u.cast_signed()
    }
}

/// Reusable glow animation preset (`glowAnimations.<id>`).
#[derive(Clone, Debug, PartialEq)]
pub struct GlowAnimationSpec {
    /// Animation kind (`rainbow`, `gradient`, `custom`).
    pub kind: GlowKind,
    /// Whether the animation is active.
    pub enabled: bool,
    /// Speed multiplier (default `1.0`).
    pub speed: f32,
    /// Optional explicit custom handler ID (e.g. `default_gold_pulse`).
    pub custom_id: Option<String>,
    /// Gradient stop colors (`#RRGGBB`) for `gradient` presets.
    pub colors: Vec<String>,
    /// Refresh interval in ticks for stepped animations (default `1`).
    pub refresh_interval: u64,
    /// Arbitrary extra custom properties.
    pub custom_properties: HashMap<String, String>,
}

/// Kind of glow animation preset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GlowKind {
    #[default]
    Rainbow,
    Gradient,
    Custom,
}

/// Glow reference attached to a display group or individual line.
#[derive(Clone, Debug, PartialEq)]
pub struct GlowBinding {
    /// Reference to a preset in `glowAnimations`.
    pub reference: Option<String>,
    /// Optional inline animation when `type != reference`.
    pub inline: Option<GlowAnimationSpec>,
}

/// One structured line inside a `DisplayGroup`.
#[derive(Clone, Debug, PartialEq)]
pub struct TagLine {
    /// Template text (may contain `%placeholders%`, MiniMessage, legacy codes).
    pub text: String,
    /// Optional per-line condition expression (`when`).
    pub when: Option<String>,
    /// Optional per-row glow binding (schema v6+).
    pub glow: Option<GlowBinding>,
}

/// A single `minecraft:text_display` layer attached to a player's nametag.
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayGroup {
    /// Lines rendered into this display entity.
    pub lines: Vec<TagLine>,
    /// Background color, opacity, shadow, and see-through flags.
    pub background: BackgroundConfig,
    /// 3D scale `[x, y, z]` (uniform `[s, s, s]` when configured as a scalar).
    pub scale: [f32; 3],
    /// Local translation `[x, y, z]` (added to `[0.0, y_offset + global_y_offset, 0.0]`).
    pub translation: [f32; 3],
    /// Vertical offset in blocks for this group.
    pub y_offset: f32,
    /// Optional per-group billboard override.
    pub billboard: Option<Billboard>,
    /// Optional per-group view range override (already in Minecraft `view_range` units).
    pub view_range: Option<f32>,
    /// Optional condition expression controlling whether this group renders.
    pub when: Option<String>,
    /// Whether `when` or placeholders depend on the viewing player.
    pub relational_conditions: bool,
    /// Optional group-level glow animation.
    pub glow: Option<GlowBinding>,
    /// Optional per-group animation tick cadence.
    pub animation_interval: Option<u64>,
    /// Text opacity signed byte (`-1` = 255 fully opaque).
    pub text_opacity: i8,
    /// Maximum line width in pixels before wrapping (default `200`).
    pub line_width: i32,
    /// Text alignment (`CENTER`, `LEFT`, `RIGHT`).
    pub alignment: TextAlignment,
    /// Optional graphic nameplate background ID served by `nieko.nameplates.v1`
    /// (`backgroundImage:` / `background-image:`; degrades cleanly when `nieko` is absent).
    pub background_image: Option<String>,
}

impl Default for DisplayGroup {
    fn default() -> Self {
        Self {
            lines: Vec::new(),
            background: BackgroundConfig::default(),
            scale: [1.0, 1.0, 1.0],
            translation: [0.0, 0.0, 0.0],
            y_offset: 0.0,
            billboard: None,
            view_range: None,
            when: None,
            relational_conditions: false,
            glow: None,
            animation_interval: None,
            text_opacity: -1,
            line_width: 200,
            alignment: TextAlignment::Center,
            background_image: None,
        }
    }
}

/// One named profile under `nameTags:` (e.g. `staffer`, `default`).
#[derive(Clone, Debug, PartialEq)]
pub struct NameTagProfile {
    /// Profile key in `settings.yml`.
    pub id: String,
    /// Permission node required to use this profile (`None` or empty means unrestricted).
    pub permission: Option<String>,
    /// Optional explicit priority (higher wins; ties preserve YAML declaration order).
    pub priority: Option<i32>,
    /// Ordered list of `DisplayGroup` layers rendered for this profile.
    pub display_groups: Vec<DisplayGroup>,
}

/// General nametag behavior settings (`behavior:`).
#[derive(Clone, Debug, PartialEq)]
pub struct BehaviorConfig {
    /// Ticks between placeholder refreshes (minimum 1).
    pub task_interval: u64,
    /// Ticks between glow/display animation updates (`0` means match `task_interval`).
    pub display_animation_interval: u64,
    /// Global vertical offset in blocks added to every display group.
    pub y_offset: f32,
    /// View distance parameter (`view_range = view_distance / 160.0`).
    pub view_distance: f32,
    /// Optional direct `viewRange` override (used if specified directly in config).
    pub view_range: Option<f32>,
    /// Compact vertical stack layout skipping empty/inactive groups.
    pub compact_display_group_stack: bool,
    /// Line height in blocks used for compact vertical stacking.
    pub display_group_line_height_blocks: f32,
    /// Hide vanilla player nameplates via scoreboard team `nametag_visibility = never`.
    pub disable_default_nametag: bool,
    /// Force `nametag_visibility = never` even on pre-existing player teams.
    pub force_disable_default_nametag: bool,
    /// Default billboard mode for groups without an explicit billboard.
    pub default_billboard: Billboard,
    /// Text formatter mode.
    pub format: TextFormat,
    /// Omit empty resolved lines.
    pub remove_empty_lines: bool,
    /// Worlds (names or dimension keys, case-insensitive) where nametags are disabled.
    pub disabled_worlds: Vec<String>,
}

impl Default for BehaviorConfig {
    fn default() -> Self {
        Self {
            task_interval: 20,
            display_animation_interval: 1,
            y_offset: DEFAULT_GLOBAL_Y_OFFSET,
            view_distance: DEFAULT_VIEW_DISTANCE,
            view_range: None,
            compact_display_group_stack: false,
            display_group_line_height_blocks: 0.25,
            disable_default_nametag: true,
            force_disable_default_nametag: false,
            default_billboard: Billboard::Center,
            format: TextFormat::MiniMessage,
            remove_empty_lines: true,
            disabled_worlds: Vec::new(),
        }
    }
}

impl BehaviorConfig {
    /// Effective display entity `view_range` float (`view_range` override or `viewDistance / 160.0`).
    #[must_use]
    pub fn effective_view_range(&self) -> f32 {
        self.view_range
            .unwrap_or(self.view_distance / 160.0)
            .max(0.0)
    }

    /// Effective animation tick cadence.
    #[must_use]
    pub fn effective_animation_interval(&self) -> u64 {
        if self.display_animation_interval == 0 {
            self.task_interval.max(1)
        } else {
            self.display_animation_interval
        }
    }

    /// Returns `true` if `world_name` or `dimension` is listed in `disabled_worlds`.
    #[must_use]
    pub fn is_world_disabled(&self, world_name: &str, dimension: &str) -> bool {
        if self.disabled_worlds.is_empty() {
            return false;
        }
        let dim_short = dimension.strip_prefix("minecraft:").unwrap_or(dimension);
        self.disabled_worlds.iter().any(|w| {
            w.eq_ignore_ascii_case(world_name)
                || w.eq_ignore_ascii_case(dimension)
                || w.eq_ignore_ascii_case(dim_short)
        })
    }
}

/// Through-wall occlusion settings (`visibility.throughWallSettings:`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThroughWallSettings {
    /// Text opacity when obscured behind blocks (`-128..=127`, default `55`).
    pub opacity: i8,
    /// Maximum distance in blocks to perform line-of-sight raytraces.
    pub max_distance: f64,
    /// Ticks between line-of-sight re-checks.
    pub check_interval: u64,
}

impl Default for ThroughWallSettings {
    fn default() -> Self {
        Self {
            opacity: 55,
            max_distance: 48.0,
            check_interval: 5,
        }
    }
}

/// Visibility and opacity settings (`visibility:`).
#[derive(Clone, Debug, PartialEq)]
pub struct VisibilityConfig {
    /// Text opacity when sneaking (`-128..=127`, `-1` = opaque, default `70`).
    pub sneak_opacity: i8,
    /// Only show another player's nametag while pointing at them.
    pub show_while_looking: bool,
    /// Show your own nametag globally.
    pub show_own_nametag: bool,
    /// Allow per-player `/unt toggleown` even when `show_own_nametag` is `false`.
    pub allow_per_player_show_own_when_global_disabled: bool,
    /// Occlusion policy through blocks.
    pub through_wall_mode: ThroughWallMode,
    /// Parameters for `Obscured` / `Hide` modes.
    pub through_wall_settings: ThroughWallSettings,
    /// Hide this player's custom nametag when `morphdisguise.v1` reports them disguised.
    pub hide_when_disguised: bool,
    /// Keep showing the real nametag to viewers holding `disguise_seethrough_permission`.
    pub allow_disguised_seethrough: bool,
    /// Permission node granting see-through access to disguised players' nametags.
    pub disguise_seethrough_permission: String,
}

impl Default for VisibilityConfig {
    fn default() -> Self {
        Self {
            sneak_opacity: 70,
            show_while_looking: false,
            show_own_nametag: false,
            allow_per_player_show_own_when_global_disabled: false,
            through_wall_mode: ThroughWallMode::SeeThrough,
            through_wall_settings: ThroughWallSettings::default(),
            hide_when_disguised: true,
            allow_disguised_seethrough: true,
            disguise_seethrough_permission: "morphdisguise.seethrough".to_owned(),
        }
    }
}

/// Distance-aware refresh culling configuration (`performance.distanceRefreshCulling:`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DistanceRefreshCullingConfig {
    /// Enable distance-based refresh throttling.
    pub enabled: bool,
    /// Distance in blocks up to which `behavior.taskInterval` is used.
    pub near_distance: f64,
    /// Distance in blocks at or beyond which `max_interval` is used.
    pub max_distance: f64,
    /// Slowest refresh interval in ticks for far-away or viewerless players.
    pub max_interval: u64,
    /// Curve exponent (`1.0` linear, `2.0` quadratic).
    pub curve: f64,
}

impl Default for DistanceRefreshCullingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            near_distance: 24.0,
            max_distance: 96.0,
            max_interval: 100,
            curve: 2.0,
        }
    }
}

/// Performance & caching configuration (`performance:`).
#[derive(Clone, Debug, PartialEq)]
pub struct PerformanceConfig {
    /// Cache formatted components.
    pub component_caching: bool,
    /// Default placeholder cache duration in ticks.
    pub placeholder_cache_time: u64,
    /// Enable per-viewer relational placeholder evaluation.
    pub enable_relational_placeholders: bool,
    /// Per-placeholder custom refresh intervals in ticks.
    pub placeholder_update_rates: HashMap<String, u64>,
    /// Distance-based refresh throttling settings.
    pub distance_refresh_culling: DistanceRefreshCullingConfig,
}

impl Default for PerformanceConfig {
    fn default() -> Self {
        Self {
            component_caching: false,
            placeholder_cache_time: 1,
            enable_relational_placeholders: false,
            placeholder_update_rates: HashMap::new(),
            distance_refresh_culling: DistanceRefreshCullingConfig::default(),
        }
    }
}

/// A single output replacement rule under `placeholdersReplacements:`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaceholderReplacement {
    /// Exact resolved value to match (e.g. `"Yes"`, `"No"`, `"true"`).
    pub placeholder: String,
    /// Replacement string substituted when matched.
    pub replacement: String,
}

/// Complete parsed `UnlimitedNameTags` configuration.
#[derive(Clone, Debug, PartialEq)]
pub struct NameTagSettings {
    /// Schema version (1..=7).
    pub config_version: u32,
    /// Ordered nametag profiles (evaluated in order / priority).
    pub name_tags: Vec<NameTagProfile>,
    /// Reusable glow animation presets.
    pub glow_animations: HashMap<String, GlowAnimationSpec>,
    /// General behavior settings.
    pub behavior: BehaviorConfig,
    /// Visibility & occlusion settings.
    pub visibility: VisibilityConfig,
    /// Performance & refresh culling settings.
    pub performance: PerformanceConfig,
    /// Placeholder output replacement rules keyed by raw placeholder string.
    pub placeholder_replacements: HashMap<String, Vec<PlaceholderReplacement>>,
    /// Optional floating Chat Bubbles settings (`chatBubbles:` section; default disabled).
    pub chat_bubbles: super::nameplates::ChatBubbleConfig,
    /// Source file path from which this config was loaded (if any).
    pub source_path: Option<PathBuf>,
    /// Non-fatal parse warnings collected during load.
    pub warnings: Vec<String>,
}

impl Default for NameTagSettings {
    fn default() -> Self {
        let mut default_group = DisplayGroup {
            lines: vec![TagLine {
                text: "%luckperms_prefix% %player_name% %luckperms_suffix%".to_owned(),
                when: None,
                glow: None,
            }],
            y_offset: 0.2,
            ..DisplayGroup::default()
        };
        default_group.background.shadowed = true;

        Self {
            config_version: CURRENT_SCHEMA_VERSION,
            name_tags: vec![NameTagProfile {
                id: "default".to_owned(),
                permission: Some("nametag.default".to_owned()),
                priority: None,
                display_groups: vec![default_group],
            }],
            glow_animations: HashMap::new(),
            behavior: BehaviorConfig::default(),
            visibility: VisibilityConfig::default(),
            performance: PerformanceConfig::default(),
            placeholder_replacements: HashMap::new(),
            chat_bubbles: super::nameplates::ChatBubbleConfig::default(),
            source_path: None,
            warnings: Vec::new(),
        }
    }
}

impl NameTagSettings {
    /// Resolves and loads nametag settings from `data_dir/nametags.yml` first, then
    /// `../UnlimitedNameTags/settings.yml`, then `data_dir/settings.yml`, and finally defaults.
    #[must_use]
    pub fn load_from_disk(data_dir: &Path) -> Self {
        let named_local = data_dir.join("nametags.yml");
        let unt_candidate = data_dir
            .parent()
            .map(|p| p.join("UnlimitedNameTags").join("settings.yml"));
        let local_candidate = data_dir.join("settings.yml");

        let chosen = named_local
            .is_file()
            .then_some(named_local)
            .or_else(|| unt_candidate.filter(|p| p.is_file()))
            .or_else(|| local_candidate.is_file().then_some(local_candidate));

        let Some(path) = chosen else {
            let mut def = Self::default();
            def.warnings.push(format!(
                "No nametags.yml/settings.yml found in {} or ../UnlimitedNameTags/; using built-in v{} defaults",
                data_dir.display(),
                CURRENT_SCHEMA_VERSION
            ));
            return def;
        };

        match Self::from_file(&path) {
            Ok(cfg) => cfg,
            Err(err) => {
                let mut def = Self {
                    source_path: Some(path.clone()),
                    ..Self::default()
                };
                def.warnings.push(format!(
                    "Failed to parse {}: {err}; falling back to defaults",
                    path.display()
                ));
                def
            }
        }
    }

    /// Reads and parses an UnlimitedNameTags `settings.yml` file (schema v1..v7).
    pub fn from_file(path: &Path) -> Result<Self, String> {
        let content = std::fs::read_to_string(path)
            .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
        let mut settings = Self::from_yaml_str(&content)?;
        settings.source_path = Some(path.to_path_buf());
        Ok(settings)
    }

    /// Parses UnlimitedNameTags `settings.yml` content (schema v1..v7).
    pub fn from_yaml_str(yaml: &str) -> Result<Self, String> {
        let root: Value =
            serde_yaml::from_str(yaml).map_err(|e| format!("invalid YAML syntax: {e}"))?;
        let Some(map) = root.as_mapping() else {
            return Err("settings.yml root must be a YAML mapping".to_owned());
        };

        let mut warnings = Vec::new();
        let config_version = get_u64(map, &["configVersion", "config-version", "version"])
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(1);

        let behavior = parse_behavior(map, &mut warnings);
        let visibility = parse_visibility(map, &mut warnings);
        let performance = parse_performance(map, &mut warnings);
        let glow_animations = parse_glow_animations(map);
        let placeholder_replacements = parse_placeholder_replacements(map);
        let chat_bubbles = parse_chat_bubbles(map);
        let name_tags = parse_name_tags(map, &behavior, &mut warnings);

        Ok(Self {
            config_version,
            name_tags,
            glow_animations,
            behavior,
            visibility,
            performance,
            placeholder_replacements,
            chat_bubbles,
            source_path: None,
            warnings,
        })
    }
}

fn map_get<'a>(map: &'a Mapping, keys: &[&str]) -> Option<&'a Value> {
    for key in keys {
        let k = Value::String((*key).to_owned());
        if let Some(v) = map.get(&k) {
            return Some(v);
        }
    }
    None
}

fn value_as_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(if *b { "true" } else { "false" }.to_owned()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn get_str<'a>(map: &'a Mapping, keys: &[&str]) -> Option<&'a str> {
    map_get(map, keys).and_then(Value::as_str)
}

fn get_bool(map: &Mapping, keys: &[&str]) -> Option<bool> {
    let v = map_get(map, keys)?;
    match v {
        Value::Bool(b) => Some(*b),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "on" | "1" => Some(true),
            "false" | "no" | "off" | "0" => Some(false),
            _ => None,
        },
        Value::Number(n) => n.as_i64().map(|i| i != 0),
        _ => None,
    }
}

fn get_u64(map: &Mapping, keys: &[&str]) -> Option<u64> {
    let v = map_get(map, keys)?;
    match v {
        Value::Number(n) => n
            .as_u64()
            .or_else(|| n.as_i64().and_then(|i| u64::try_from(i).ok()))
            .or_else(|| n.as_f64().filter(|f| *f >= 0.0).map(|f| f.round() as u64)),
        Value::String(s) => s.trim().parse::<u64>().ok(),
        _ => None,
    }
}

fn get_i64(map: &Mapping, keys: &[&str]) -> Option<i64> {
    let v = map_get(map, keys)?;
    match v {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f.round() as i64)),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn get_f64(map: &Mapping, keys: &[&str]) -> Option<f64> {
    let v = map_get(map, keys)?;
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn get_i8(map: &Mapping, keys: &[&str]) -> Option<i8> {
    let v = get_i64(map, keys)?;
    if (i64::from(i8::MIN)..=i64::from(i8::MAX)).contains(&v) {
        Some(v as i8)
    } else if (0..=255).contains(&v) {
        Some((v as u8).cast_signed())
    } else {
        None
    }
}

fn get_u8(map: &Mapping, keys: &[&str]) -> Option<u8> {
    let v = get_i64(map, keys)?;
    if (0..=255).contains(&v) {
        Some(v as u8)
    } else if (i64::from(i8::MIN)..0).contains(&v) {
        Some((v as i8).cast_unsigned())
    } else {
        None
    }
}

fn get_string_list(map: &Mapping, keys: &[&str]) -> Vec<String> {
    let Some(Value::Sequence(seq)) = map_get(map, keys) else {
        return Vec::new();
    };
    seq.iter().filter_map(value_as_string).collect()
}

/// Parses an RGB color from `"255,0,0"`, `"#ff0000"`, `"ff0000"`, or packed integer `0xRRGGBB`.
#[must_use]
pub fn parse_rgb_color(val: &Value) -> Option<(u8, u8, u8)> {
    match val {
        Value::Number(n) => {
            let raw = n.as_i64()? as u32;
            Some((((raw >> 16) & 0xFF) as u8, ((raw >> 8) & 0xFF) as u8, (raw & 0xFF) as u8))
        }
        Value::String(s) => parse_rgb_str(s),
        Value::Sequence(seq) if seq.len() >= 3 => {
            let r = seq[0].as_u64()? as u8;
            let g = seq[1].as_u64()? as u8;
            let b = seq[2].as_u64()? as u8;
            Some((r, g, b))
        }
        Value::Mapping(m) => {
            let r = get_u8(m, &["r", "red"])?;
            let g = get_u8(m, &["g", "green"])?;
            let b = get_u8(m, &["b", "blue"])?;
            Some((r, g, b))
        }
        _ => None,
    }
}

/// Parses `"r,g,b"` or `"#rrggbb"` or named color via `corelib_api::color::parse_hex_or_named`.
#[must_use]
pub fn parse_rgb_str(raw: &str) -> Option<(u8, u8, u8)> {
    let trimmed = raw.trim();
    if trimmed.contains(',') {
        let parts: Vec<&str> = trimmed.split(',').collect();
        if parts.len() >= 3 {
            let r = parts[0].trim().parse::<u8>().ok()?;
            let g = parts[1].trim().parse::<u8>().ok()?;
            let b = parts[2].trim().parse::<u8>().ok()?;
            return Some((r, g, b));
        }
    }
    corelib_api::color::parse_hex_or_named(trimmed).map(|rgb| (rgb.r, rgb.g, rgb.b))
}

fn parse_scale(val: Option<&Value>) -> [f32; 3] {
    let Some(v) = val else {
        return [1.0, 1.0, 1.0];
    };
    match v {
        Value::Number(n) => {
            let s = n.as_f64().unwrap_or(1.0) as f32;
            [s, s, s]
        }
        Value::Sequence(seq) if seq.len() >= 3 => [
            seq[0].as_f64().unwrap_or(1.0) as f32,
            seq[1].as_f64().unwrap_or(1.0) as f32,
            seq[2].as_f64().unwrap_or(1.0) as f32,
        ],
        Value::Mapping(m) => [
            get_f64(m, &["x"]).unwrap_or(1.0) as f32,
            get_f64(m, &["y"]).unwrap_or(1.0) as f32,
            get_f64(m, &["z"]).unwrap_or(1.0) as f32,
        ],
        _ => [1.0, 1.0, 1.0],
    }
}

fn parse_vec3(val: Option<&Value>) -> [f32; 3] {
    let Some(v) = val else {
        return [0.0, 0.0, 0.0];
    };
    match v {
        Value::Sequence(seq) if seq.len() >= 3 => [
            seq[0].as_f64().unwrap_or(0.0) as f32,
            seq[1].as_f64().unwrap_or(0.0) as f32,
            seq[2].as_f64().unwrap_or(0.0) as f32,
        ],
        Value::Mapping(m) => [
            get_f64(m, &["x"]).unwrap_or(0.0) as f32,
            get_f64(m, &["y"]).unwrap_or(0.0) as f32,
            get_f64(m, &["z"]).unwrap_or(0.0) as f32,
        ],
        _ => [0.0, 0.0, 0.0],
    }
}

fn parse_behavior(root: &Mapping, warnings: &mut Vec<String>) -> BehaviorConfig {
    let mut cfg = BehaviorConfig::default();
    let sec = map_get(root, &["behavior"]).and_then(Value::as_mapping);
    let pick_u64 = |keys: &[&str]| sec.and_then(|m| get_u64(m, keys)).or_else(|| get_u64(root, keys));
    let pick_f64 = |keys: &[&str]| sec.and_then(|m| get_f64(m, keys)).or_else(|| get_f64(root, keys));
    let pick_bool =
        |keys: &[&str]| sec.and_then(|m| get_bool(m, keys)).or_else(|| get_bool(root, keys));
    let pick_str = |keys: &[&str]| {
        sec.and_then(|m| get_str(m, keys))
            .or_else(|| get_str(root, keys))
    };

    if let Some(interval) = pick_u64(&["taskInterval", "task-interval"]) {
        cfg.task_interval = interval.max(1);
    } else if let Some(ms) = pick_u64(&["refreshMillis", "refresh-millis", "refreshIntervalMillis"])
    {
        cfg.task_interval = ms.div_ceil(50).max(1);
    }

    if let Some(anim) = pick_u64(&["displayAnimationInterval", "display-animation-interval"]) {
        cfg.display_animation_interval = anim;
    }
    if let Some(y) = pick_f64(&["yOffset", "y-offset"]) {
        cfg.y_offset = y as f32;
    }
    if let Some(vd) = pick_f64(&["viewDistance", "view-distance"]) {
        cfg.view_distance = vd as f32;
    }
    if let Some(vr) = pick_f64(&["viewRange", "view-range"]) {
        cfg.view_range = Some(vr as f32);
    }
    if let Some(compact) = pick_bool(&["compactDisplayGroupStack", "compact-display-group-stack"]) {
        cfg.compact_display_group_stack = compact;
    }
    if let Some(lh) =
        pick_f64(&["displayGroupLineHeightBlocks", "display-group-line-height-blocks"])
    {
        cfg.display_group_line_height_blocks = lh as f32;
    }
    if let Some(dis) = pick_bool(&["disableDefaultNameTag", "disable-default-name-tag"]) {
        cfg.disable_default_nametag = dis;
    }
    if let Some(force) =
        pick_bool(&["forceDisableDefaultNameTag", "force-disable-default-name-tag"])
    {
        cfg.force_disable_default_nametag = force;
    }
    if let Some(raw_bb) = pick_str(&["defaultBillboard", "default-billboard", "billboard"]) {
        match Billboard::parse(raw_bb) {
            Some(bb) => cfg.default_billboard = bb,
            None => warnings.push(format!("unknown defaultBillboard '{raw_bb}', using CENTER")),
        }
    }
    if let Some(raw_fmt) = pick_str(&["format", "textFormat"]) {
        match TextFormat::parse(raw_fmt) {
            Some(fmt) => cfg.format = fmt,
            None => warnings.push(format!("unknown format '{raw_fmt}', using MINIMESSAGE")),
        }
    }
    if let Some(rem) = pick_bool(&["removeEmptyLines", "remove-empty-lines"]) {
        cfg.remove_empty_lines = rem;
    }

    let mut disabled = sec
        .map(|m| get_string_list(m, &["disabledWorlds", "disabled-worlds"]))
        .unwrap_or_default();
    if disabled.is_empty() {
        disabled = get_string_list(root, &["disabledWorlds", "disabled-worlds"]);
    }
    cfg.disabled_worlds = disabled;

    cfg
}

fn parse_visibility(root: &Mapping, warnings: &mut Vec<String>) -> VisibilityConfig {
    let mut cfg = VisibilityConfig::default();
    let sec = map_get(root, &["visibility"]).and_then(Value::as_mapping);
    let pick_i8 = |keys: &[&str]| sec.and_then(|m| get_i8(m, keys)).or_else(|| get_i8(root, keys));
    let pick_bool =
        |keys: &[&str]| sec.and_then(|m| get_bool(m, keys)).or_else(|| get_bool(root, keys));
    let pick_str = |keys: &[&str]| {
        sec.and_then(|m| get_str(m, keys))
            .or_else(|| get_str(root, keys))
    };

    if let Some(op) = pick_i8(&["sneakOpacity", "sneak-opacity"]) {
        cfg.sneak_opacity = op;
    }
    if let Some(looking) = pick_bool(&["showWhileLooking", "show-while-looking"]) {
        cfg.show_while_looking = looking;
    }
    if let Some(own) = pick_bool(&[
        "showCurrentNameTag",
        "showOwnNameTag",
        "show-current-name-tag",
        "show-own-name-tag",
    ]) {
        cfg.show_own_nametag = own;
    }
    if let Some(allow) = pick_bool(&[
        "allowPerPlayerShowOwnWhenGlobalDisabled",
        "allow-per-player-show-own-when-global-disabled",
    ]) {
        cfg.allow_per_player_show_own_when_global_disabled = allow;
    }
    if let Some(raw_mode) = pick_str(&["throughWallMode", "through-wall-mode"]) {
        match ThroughWallMode::parse(raw_mode) {
            Some(mode) => cfg.through_wall_mode = mode,
            None => warnings.push(format!(
                "unknown throughWallMode '{raw_mode}', using SEE_THROUGH"
            )),
        }
    }

    if let Some(tw) = sec
        .and_then(|m| map_get(m, &["throughWallSettings", "through-wall-settings"]))
        .or_else(|| map_get(root, &["throughWallSettings", "through-wall-settings"]))
        .and_then(Value::as_mapping)
    {
        if let Some(op) = get_i8(tw, &["opacity"]) {
            cfg.through_wall_settings.opacity = op;
        }
        if let Some(dist) = get_f64(tw, &["maxDistance", "max-distance"]) {
            cfg.through_wall_settings.max_distance = dist.max(0.0);
        }
        if let Some(ci) = get_u64(tw, &["checkInterval", "check-interval"]) {
            cfg.through_wall_settings.check_interval = ci.max(1);
        }
    }

    if let Some(hwd) = pick_bool(&["hideWhenDisguised", "hide-when-disguised"]) {
        cfg.hide_when_disguised = hwd;
    }
    if let Some(allow_st) = pick_bool(&["allowDisguisedSeethrough", "allow-disguised-seethrough"]) {
        cfg.allow_disguised_seethrough = allow_st;
    }
    if let Some(perm) = pick_str(&[
        "disguiseSeethroughPermission",
        "disguise-seethrough-permission",
    ]) && !perm.trim().is_empty()
    {
        cfg.disguise_seethrough_permission = perm.trim().to_owned();
    }

    cfg
}

fn parse_performance(root: &Mapping, _warnings: &mut Vec<String>) -> PerformanceConfig {
    let mut cfg = PerformanceConfig::default();
    let sec = map_get(root, &["performance"]).and_then(Value::as_mapping);
    let pick_bool =
        |keys: &[&str]| sec.and_then(|m| get_bool(m, keys)).or_else(|| get_bool(root, keys));
    let pick_u64 = |keys: &[&str]| sec.and_then(|m| get_u64(m, keys)).or_else(|| get_u64(root, keys));

    if let Some(cc) = pick_bool(&["componentCaching", "component-caching"]) {
        cfg.component_caching = cc;
    }
    if let Some(pct) = pick_u64(&["placeholderCacheTime", "placeholder-cache-time"]) {
        cfg.placeholder_cache_time = pct;
    }
    if let Some(rel) = pick_bool(&[
        "enableRelationalPlaceholders",
        "enable-relational-placeholders",
    ]) {
        cfg.enable_relational_placeholders = rel;
    }

    if let Some(rates) = sec
        .and_then(|m| map_get(m, &["placeholderUpdateRates", "placeholder-update-rates"]))
        .or_else(|| map_get(root, &["placeholderUpdateRates", "placeholder-update-rates"]))
        .and_then(Value::as_mapping)
    {
        for (k, v) in rates {
            if let Some(key_str) = value_as_string(k)
                && let Some(ticks) = v.as_u64()
            {
                cfg.placeholder_update_rates.insert(key_str, ticks);
            }
        }
    }

    if let Some(cull) = sec
        .and_then(|m| map_get(m, &["distanceRefreshCulling", "distance-refresh-culling"]))
        .or_else(|| map_get(root, &["distanceRefreshCulling", "distance-refresh-culling"]))
        .and_then(Value::as_mapping)
    {
        if let Some(en) = get_bool(cull, &["enabled"]) {
            cfg.distance_refresh_culling.enabled = en;
        }
        if let Some(near) = get_f64(cull, &["nearDistance", "near-distance"]) {
            cfg.distance_refresh_culling.near_distance = near.max(0.0);
        }
        if let Some(max_d) = get_f64(cull, &["maxDistance", "max-distance"]) {
            cfg.distance_refresh_culling.max_distance = max_d.max(0.0);
        }
        if let Some(max_i) = get_u64(cull, &["maxInterval", "max-interval"]) {
            cfg.distance_refresh_culling.max_interval = max_i.max(1);
        }
        if let Some(curve) = get_f64(cull, &["curve"]) {
            cfg.distance_refresh_culling.curve = curve.max(0.01);
        }
    }

    cfg
}

fn parse_glow_animations(root: &Mapping) -> HashMap<String, GlowAnimationSpec> {
    let mut out = HashMap::new();
    let Some(Value::Mapping(glows)) = map_get(root, &["glowAnimations", "glow-animations"]) else {
        return out;
    };
    for (k, v) in glows {
        let Some(id) = value_as_string(k) else {
            continue;
        };
        let Some(m) = v.as_mapping() else {
            continue;
        };
        out.insert(id, parse_glow_spec(m));
    }
    out
}

fn parse_glow_spec(m: &Mapping) -> GlowAnimationSpec {
    let kind = match get_str(m, &["type"])
        .unwrap_or("rainbow")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "gradient" => GlowKind::Gradient,
        "custom" => GlowKind::Custom,
        _ => GlowKind::Rainbow,
    };
    let enabled = get_bool(m, &["enabled"]).unwrap_or(true);
    let speed = get_f64(m, &["speed"]).unwrap_or(1.0) as f32;
    let custom_id = get_str(m, &["id"]).map(str::to_owned);
    let colors = get_string_list(m, &["colors"]);
    let refresh_interval = get_u64(m, &["refreshInterval", "refresh-interval"])
        .unwrap_or(1)
        .max(1);
    let mut custom_properties = HashMap::new();
    if let Some(Value::Mapping(props)) = map_get(m, &["customProperties", "custom-properties"]) {
        for (pk, pv) in props {
            if let (Some(ks), Some(vs)) = (value_as_string(pk), value_as_string(pv)) {
                custom_properties.insert(ks, vs);
            }
        }
    }
    GlowAnimationSpec {
        kind,
        enabled,
        speed,
        custom_id,
        colors,
        refresh_interval,
        custom_properties,
    }
}

fn parse_glow_binding(val: Option<&Value>) -> Option<GlowBinding> {
    let v = val?;
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(GlowBinding {
            reference: Some(s.trim().to_owned()),
            inline: None,
        }),
        Value::Mapping(m) => {
            let kind = get_str(m, &["type"]).unwrap_or("reference");
            if kind.eq_ignore_ascii_case("reference") {
                let reference = get_str(m, &["id", "ref", "reference", "name"])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                reference.map(|r| GlowBinding {
                    reference: Some(r),
                    inline: None,
                })
            } else {
                Some(GlowBinding {
                    reference: None,
                    inline: Some(parse_glow_spec(m)),
                })
            }
        }
        _ => None,
    }
}

fn parse_placeholder_replacements(
    root: &Mapping,
) -> HashMap<String, Vec<PlaceholderReplacement>> {
    let mut out = HashMap::new();
    let Some(Value::Mapping(map)) =
        map_get(root, &["placeholdersReplacements", "placeholderReplacements"])
    else {
        return out;
    };
    for (k, v) in map {
        let Some(key_str) = value_as_string(k) else {
            continue;
        };
        let Some(seq) = v.as_sequence() else {
            continue;
        };
        let mut rules = Vec::new();
        for item in seq {
            let Some(rm) = item.as_mapping() else {
                continue;
            };
            let Some(ph) = map_get(rm, &["placeholder", "match"]).and_then(value_as_string) else {
                continue;
            };
            let rep = map_get(rm, &["replacement", "replace"])
                .and_then(value_as_string)
                .unwrap_or_default();
            rules.push(PlaceholderReplacement {
                placeholder: ph,
                replacement: rep,
            });
        }
        if !rules.is_empty() {
            out.insert(key_str, rules);
        }
    }
    out
}

fn parse_background(group_map: &Mapping) -> BackgroundConfig {
    let mut bg = BackgroundConfig::default();

    if let Some(Value::Mapping(bm)) = map_get(group_map, &["background"]) {
        if let Some(en) = get_bool(bm, &["enabled"]) {
            bg.enabled = en;
        }
        if let Some(c) = map_get(bm, &["color"]).and_then(parse_rgb_color) {
            bg.color = c;
        }
        if let Some(op) = get_u8(bm, &["opacity", "alpha"]) {
            bg.opacity = op;
        }
        if let Some(sh) = get_bool(bm, &["shadowed", "shadow"]) {
            bg.shadowed = sh;
        }
        if let Some(st) = get_bool(bm, &["seeThrough", "see-through"]) {
            bg.see_through = st;
        }
        if let Some(db) = get_bool(bm, &["defaultBackground", "default-background"]) {
            bg.default_background = db;
        }
        // Schema v1..v3 `type: TRANSPARENT | DEFAULT | COLOR`
        if let Some(ty) = get_str(bm, &["type"]) {
            match ty.trim().to_ascii_uppercase().as_str() {
                "TRANSPARENT" | "NONE" => {
                    bg.enabled = false;
                    bg.default_background = false;
                }
                "DEFAULT" => {
                    bg.enabled = false;
                    bg.default_background = true;
                }
                "COLOR" | "CUSTOM" => {
                    bg.enabled = true;
                }
                _ => {}
            }
        }
    } else if let Some(color_val) = map_get(group_map, &["background"]) {
        // Legacy flat `background: "#ff0000"` or `"TRANSPARENT"`
        if let Some(s) = color_val.as_str() {
            if s.eq_ignore_ascii_case("transparent") || s.eq_ignore_ascii_case("none") {
                bg.enabled = false;
            } else if s.eq_ignore_ascii_case("default") {
                bg.default_background = true;
            } else if let Some(rgb) = parse_rgb_str(s) {
                bg.enabled = true;
                bg.color = rgb;
            }
        }
    }

    // Group-level overrides (v1..v3 flat keys or explicit overrides)
    if let Some(sh) = get_bool(group_map, &["shadowed", "shadow"]) {
        bg.shadowed = sh;
    }
    if let Some(st) = get_bool(group_map, &["seeThrough", "see-through"]) {
        bg.see_through = st;
    }
    if let Some(db) = get_bool(group_map, &["defaultBackground", "default-background"]) {
        bg.default_background = db;
    }
    if let Some(op) = get_u8(group_map, &["backgroundOpacity", "background-opacity"]) {
        bg.opacity = op;
    }
    if let Some(c) =
        map_get(group_map, &["backgroundColor", "background-color"]).and_then(parse_rgb_color)
    {
        bg.color = c;
        bg.enabled = true;
    }

    bg
}

fn parse_lines(val: Option<&Value>) -> Vec<TagLine> {
    let Some(Value::Sequence(seq)) = val else {
        return Vec::new();
    };
    let mut lines = Vec::with_capacity(seq.len());
    for item in seq {
        match item {
            Value::String(s) => lines.push(TagLine {
                text: s.clone(),
                when: None,
                glow: None,
            }),
            Value::Mapping(m) => {
                let text = map_get(m, &["text", "line", "value"])
                    .and_then(value_as_string)
                    .unwrap_or_default();
                let when = get_str(m, &["when", "condition"]).map(str::to_owned);
                let glow = parse_glow_binding(map_get(m, &["glow"]));
                lines.push(TagLine { text, when, glow });
            }
            other => {
                if let Some(s) = value_as_string(other) {
                    lines.push(TagLine {
                        text: s,
                        when: None,
                        glow: None,
                    });
                }
            }
        }
    }
    lines
}

fn parse_display_group(m: &Mapping, behavior: &BehaviorConfig) -> DisplayGroup {
    let lines = parse_lines(map_get(m, &["lines"]));
    let background = parse_background(m);
    let scale = parse_scale(map_get(m, &["scale"]));
    let translation = parse_vec3(map_get(m, &["translation"]));
    let y_offset = get_f64(m, &["yOffset", "y-offset"]).unwrap_or(0.0) as f32;
    let billboard = get_str(m, &["billboard"]).and_then(Billboard::parse);
    let view_range = get_f64(m, &["viewRange", "view-range"])
        .map(|v| v as f32)
        .or_else(|| get_f64(m, &["viewDistance", "view-distance"]).map(|vd| (vd / 160.0) as f32));
    let when = get_str(m, &["when", "condition"]).map(str::to_owned);
    let relational_conditions =
        get_bool(m, &["relationalConditions", "relational-conditions"]).unwrap_or(false);
    let glow = parse_glow_binding(map_get(m, &["glow"]));
    let animation_interval = get_u64(
        m,
        &[
            "animationInterval",
            "animation_interval",
            "animation-interval",
        ],
    );
    let text_opacity = get_i8(m, &["textOpacity", "text-opacity", "opacity"]).unwrap_or(-1);
    let line_width = get_i64(m, &["lineWidth", "line-width"])
        .and_then(|v| i32::try_from(v).ok())
        .unwrap_or(200);
    let alignment = get_str(m, &["alignment"])
        .and_then(TextAlignment::parse)
        .unwrap_or(TextAlignment::Center);
    let background_image = get_str(m, &["backgroundImage", "background-image"])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let _ = behavior;
    DisplayGroup {
        lines,
        background,
        scale,
        translation,
        y_offset,
        billboard,
        view_range,
        when,
        relational_conditions,
        glow,
        animation_interval,
        text_opacity,
        line_width,
        alignment,
        background_image,
    }
}

fn parse_chat_bubbles(root: &Mapping) -> super::nameplates::ChatBubbleConfig {
    let mut cfg = super::nameplates::ChatBubbleConfig::default();
    let Some(Value::Mapping(m)) = map_get(root, &["chatBubbles", "chat-bubbles", "chat_bubbles"])
    else {
        return cfg;
    };
    if let Some(b) = get_bool(m, &["enabled"]) {
        cfg.enabled = b;
    }
    if let Some(bg) = get_str(m, &["background", "backgroundImage", "background-image"]) {
        cfg.background = bg.trim().to_owned();
    }
    if let Some(y) = get_f64(m, &["yOffset", "y-offset", "y_offset"]) {
        cfg.y_offset = y as f32;
    }
    if let Some(t) = get_u64(m, &["stayTicks", "stay-ticks", "stay_ticks"]) {
        cfg.stay_ticks = t.max(10);
    }
    if let Some(t) = get_u64(m, &["ticksPerChar", "ticks-per-char", "ticks_per_char"]) {
        cfg.ticks_per_char = t;
    }
    if let Some(t) = get_u64(m, &["maxStayTicks", "max-stay-ticks", "max_stay_ticks"]) {
        cfg.max_stay_ticks = t.max(cfg.stay_ticks);
    }
    if let Some(n) = get_u64(m, &["maxChars", "max-chars", "max_chars"]) {
        cfg.max_chars = (n as usize).clamp(8, 256);
    }
    if let Some(d) = get_f64(m, &["maxDistance", "max-distance", "max_distance"]) {
        cfg.max_distance = d.clamp(4.0, 96.0);
    }
    cfg
}

fn parse_name_tags(
    root: &Mapping,
    behavior: &BehaviorConfig,
    warnings: &mut Vec<String>,
) -> Vec<NameTagProfile> {
    let Some(Value::Mapping(tags)) = map_get(root, &["nameTags", "nametags", "name-tags"]) else {
        warnings.push("settings.yml missing 'nameTags' section; using default profile".to_owned());
        return NameTagSettings::default().name_tags;
    };

    let mut profiles = Vec::with_capacity(tags.len());
    for (k, v) in tags {
        let Some(id) = value_as_string(k) else {
            continue;
        };
        let Some(m) = v.as_mapping() else {
            continue;
        };
        let permission = get_str(m, &["permission", "perm"])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let priority = get_i64(m, &["priority"]).and_then(|p| i32::try_from(p).ok());

        let display_groups =
            if let Some(Value::Sequence(groups)) = map_get(m, &["displayGroups", "display-groups"])
            {
                groups
                    .iter()
                    .filter_map(Value::as_mapping)
                    .map(|gm| parse_display_group(gm, behavior))
                    .collect()
            } else {
                // Schema v1 flat NameTag -> single DisplayGroup
                vec![parse_display_group(m, behavior)]
            };

        profiles.push(NameTagProfile {
            id,
            permission,
            priority,
            display_groups,
        });
    }

    if profiles.is_empty() {
        return NameTagSettings::default().name_tags;
    }

    // If any profile specifies an explicit priority, sort stably (higher priority first),
    // keeping YAML declaration order for ties or profiles without explicit priority.
    if profiles.iter().any(|p| p.priority.is_some()) {
        profiles.sort_by(|a, b| {
            let pa = a.priority.unwrap_or(0);
            let pb = b.priority.unwrap_or(0);
            pb.cmp(&pa)
        });
    }

    profiles
}
