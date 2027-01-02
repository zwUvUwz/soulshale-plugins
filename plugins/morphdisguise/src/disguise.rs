//! Core Disguise data model, mob/misc/player catalog (1.21 / 26.4), flag/option parser,
//! and thread-safe [`DisguiseRegistry`] — ZERO `packetevents` dependency.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use dashmap::DashMap;
use parking_lot::RwLock;
use soulshale_abi::Uuid;

/// Hash/map key wrapper around `soulshale_abi::Uuid` (`u128`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UuidKey(pub u128);

impl From<Uuid> for UuidKey {
    #[inline]
    fn from(value: Uuid) -> Self {
        Self(value.to_u128())
    }
}

impl From<UuidKey> for Uuid {
    #[inline]
    fn from(value: UuidKey) -> Self {
        Uuid::from_u128(value.0)
    }
}

/// High-level disguise category matching LibsDisguises (`MobDisguise`, `PlayerDisguise`, `MiscDisguise`)
/// plus optional 3D custom mob rigs (`Custom`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DisguiseCategory {
    /// Living non-player mob entity.
    Mob,
    /// Player profile disguise (name + optional skin/texture payload).
    Player,
    /// Non-living / misc entity (falling block, item, armor stand, boat, minecart, etc.).
    Misc,
    /// Custom 3D ModelEngine / MythicMobs disguise riding the invisible host entity.
    Custom,
}

impl DisguiseCategory {
    /// Canonical lowercase category name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mob => "mob",
            Self::Player => "player",
            Self::Misc => "misc",
            Self::Custom => "custom",
        }
    }
}

/// Disguise visual & metadata options parsed from `/disguise <type> [flags...]`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DisguiseOptions {
    /// Baby/adult toggle for ageable mobs (`setBaby` / `baby` / `adult`).
    pub baby: Option<bool>,
    /// Entity color (sheep wool, wolf/cat collar, tropical fish, shulker, etc.).
    pub color: Option<String>,
    /// Generic variant string (fox type, villager profession, horse style, frog/wolf variant, etc.).
    pub variant: Option<String>,
    /// Invisible flag (entity data byte bit `0x20`).
    pub invisible: bool,
    /// Glowing outline flag (entity data byte bit `0x40`).
    pub glowing: bool,
    /// On-fire / burning flag (entity data byte bit `0x01`).
    pub burning: bool,
    /// Sneaking / crouching flag (entity data byte bit `0x02`).
    pub sneaking: bool,
    /// Sprinting flag (entity data byte bit `0x08`).
    pub sprinting: bool,
    /// Silent flag (entity data index 4).
    pub silent: bool,
    /// No-gravity flag (entity data index 5).
    pub no_gravity: bool,
    /// Optional custom nameplate text.
    pub custom_name: Option<String>,
    /// Always show custom nameplate (entity data index 3).
    pub custom_name_visible: bool,
    /// Per-disguise override for hiding the player's overhead nametag (`setHideName`/`hideName`/`showName`).
    pub hide_name: Option<bool>,
    /// Optional skin reference (name, URL, or raw GameProfile JSON) for `PlayerDisguise`.
    pub skin: Option<String>,
    /// Optional block state for `falling_block` / `block_display`.
    pub block_state: Option<String>,
    /// Resolved numeric block state ID (populated dynamically via host API for `falling_block`).
    pub block_state_id: Option<i32>,
    /// Optional item id for `item` / `item_display` / `thrown_item`.
    pub item_type: Option<String>,
    /// Optional main-hand item (`setItemInMainHand`).
    pub main_hand: Option<String>,
    /// Optional off-hand item (`setItemInOffHand`).
    pub off_hand: Option<String>,
    /// Optional armor list (`boots,leggings,chestplate,helmet`).
    pub armor: [Option<String>; 4],
    /// Optional sound group override (`setSoundGroup`).
    pub sound_group: Option<String>,
    /// Optional scale factor (`setScale`).
    pub scale: Option<f64>,
    /// Optional size (slime / magma cube / phantom).
    pub size: Option<i32>,
    /// Optional expiration duration (`setExpires`).
    pub expires_after: Option<Duration>,
    /// Arbitrary extra LibsDisguises flags preserved verbatim for parity / inspection.
    pub extra: BTreeMap<String, String>,
}

impl DisguiseOptions {
    /// Encodes entity base flags byte (index 0) matching vanilla Minecraft protocol.
    #[must_use]
    pub const fn entity_flags_byte(&self) -> u8 {
        let mut flags = 0u8;
        if self.burning {
            flags |= 0x01;
        }
        if self.sneaking {
            flags |= 0x02;
        }
        if self.sprinting {
            flags |= 0x08;
        }
        if self.invisible {
            flags |= 0x20;
        }
        if self.glowing {
            flags |= 0x40;
        }
        flags
    }
}

/// Complete disguise specification applied to an entity.
#[derive(Clone, Debug)]
pub struct DisguiseSpec {
    /// High-level category (`Mob`, `Player`, `Misc`).
    pub category: DisguiseCategory,
    /// Canonical Minecraft entity type key (e.g. `minecraft:zombie`, `minecraft:player`, `minecraft:falling_block`).
    pub entity_type: String,
    /// Short normalized type id (e.g. `zombie`, `player`, `falling_block`).
    pub short_name: String,
    /// Target player name for `PlayerDisguise`.
    pub player_name: Option<String>,
    /// Optional synthetic UUID assigned to the disguise (for `RandomUUIDs` / `UniquePlayerUUID`).
    pub disguise_uuid: Uuid,
    /// Optional ModelEngine blueprint spec (e.g. `"lr_owlbear@0.8"`) for `Custom` disguises.
    pub custom_model: Option<String>,
    /// Optional source tag (`"model"` or `"mythic"`) for permission/label routing.
    pub custom_source: Option<String>,
    /// Visual & metadata options.
    pub options: DisguiseOptions,
    /// Instant when this disguise was applied (used for expiry checks).
    pub applied_at: Instant,
}

impl PartialEq for DisguiseSpec {
    fn eq(&self, other: &Self) -> bool {
        self.category == other.category
            && self.entity_type == other.entity_type
            && self.player_name == other.player_name
            && self.disguise_uuid.to_u128() == other.disguise_uuid.to_u128()
            && self.custom_model == other.custom_model
            && self.custom_source == other.custom_source
            && self.options == other.options
    }
}

impl DisguiseSpec {
    /// Returns a compact human-readable label (e.g. `zombie`, `player:Notch`, `model:fox`, `mythic:dracula`).
    pub fn display_label(&self) -> String {
        if self.category == DisguiseCategory::Player
            && let Some(name) = &self.player_name
        {
            return format!("player:{name}");
        }
        if let Some(src) = &self.custom_source {
            return format!("{src}:{}", self.short_name);
        }
        self.short_name.clone()
    }

    /// Returns `true` if `setExpires` has elapsed relative to `now`.
    pub fn is_expired(&self, now: Instant) -> bool {
        self.options
            .expires_after
            .is_some_and(|dur| now.saturating_duration_since(self.applied_at) >= dur)
    }

    /// Returns a permission suffix matching LibsDisguises (`zombie`, `player`, `model.<id>`, `mythic.<id>`).
    pub fn permission_node(&self) -> String {
        if let Some(src) = &self.custom_source {
            return format!("morphdisguise.disguise.{src}.{}", self.short_name);
        }
        format!("morphdisguise.disguise.{}", self.short_name)
    }
}

/// Canonical mob types supported in Minecraft 1.21 / 26.4.
pub const MOB_TYPES: &[&str] = &[
    "allay",
    "armadillo",
    "axolotl",
    "bat",
    "bee",
    "blaze",
    "bogged",
    "breeze",
    "camel",
    "camel_husk",
    "cat",
    "cave_spider",
    "chicken",
    "cod",
    "copper_golem",
    "cow",
    "creaking",
    "creaking_transient",
    "creeper",
    "dolphin",
    "donkey",
    "drowned",
    "elder_guardian",
    "ender_dragon",
    "enderman",
    "endermite",
    "evoker",
    "fox",
    "frog",
    "ghast",
    "giant",
    "glow_squid",
    "goat",
    "guardian",
    "happy_ghast",
    "hoglin",
    "horse",
    "husk",
    "illusioner",
    "iron_golem",
    "llama",
    "magma_cube",
    "mooshroom",
    "mule",
    "ocelot",
    "panda",
    "parrot",
    "phantom",
    "pig",
    "piglin",
    "piglin_brute",
    "pillager",
    "polar_bear",
    "pufferfish",
    "rabbit",
    "ravager",
    "salmon",
    "sheep",
    "shulker",
    "silverfish",
    "skeleton",
    "skeleton_horse",
    "slime",
    "sniffer",
    "snow_golem",
    "spider",
    "squid",
    "stray",
    "strider",
    "tadpole",
    "trader_llama",
    "tropical_fish",
    "turtle",
    "vex",
    "villager",
    "vindicator",
    "wandering_trader",
    "warden",
    "witch",
    "wither",
    "wither_skeleton",
    "wolf",
    "zoglin",
    "zombie",
    "zombie_horse",
    "zombie_villager",
    "zombified_piglin",
];

/// Canonical misc / non-living entity types supported in Minecraft 1.21 / 26.4.
pub const MISC_TYPES: &[&str] = &[
    "area_effect_cloud",
    "armor_stand",
    "arrow",
    "block_display",
    "boat",
    "acacia_boat",
    "acacia_chest_boat",
    "birch_boat",
    "birch_chest_boat",
    "cherry_boat",
    "cherry_chest_boat",
    "dark_oak_boat",
    "dark_oak_chest_boat",
    "jungle_boat",
    "jungle_chest_boat",
    "mangrove_boat",
    "mangrove_chest_boat",
    "oak_boat",
    "oak_chest_boat",
    "pale_oak_boat",
    "pale_oak_chest_boat",
    "spruce_boat",
    "spruce_chest_boat",
    "bamboo_raft",
    "bamboo_chest_raft",
    "breeze_wind_charge",
    "chest_boat",
    "chest_minecart",
    "command_block_minecart",
    "dragon_fireball",
    "egg",
    "end_crystal",
    "ender_pearl",
    "evoker_fangs",
    "experience_bottle",
    "experience_orb",
    "eye_of_ender",
    "falling_block",
    "fireball",
    "firework_rocket",
    "fishing_bobber",
    "furnace_minecart",
    "glow_item_frame",
    "hopper_minecart",
    "interaction",
    "item",
    "item_display",
    "item_frame",
    "leash_knot",
    "lightning_bolt",
    "llama_spit",
    "marker",
    "minecart",
    "painting",
    "shulker_bullet",
    "small_fireball",
    "snowball",
    "spawner_minecart",
    "spectral_arrow",
    "splash_potion",
    "lingering_potion",
    "text_display",
    "tnt",
    "tnt_minecart",
    "trident",
    "wind_charge",
    "wither_skull",
];

/// Resolves an entity type alias into `(DisguiseCategory, short_name)`.
pub fn classify_entity_type(raw: &str) -> Option<(DisguiseCategory, String)> {
    let stripped = raw
        .trim()
        .to_ascii_lowercase()
        .strip_prefix("minecraft:")
        .map(str::to_owned)
        .unwrap_or_else(|| raw.trim().to_ascii_lowercase());
    let norm = stripped.replace('-', "_");
    let aliased = match norm.as_str() {
        "p" | "player" => return Some((DisguiseCategory::Player, "player".to_owned())),
        "pigman" | "zombie_pigman" | "zpiglin" => "zombified_piglin",
        "mushroom_cow" => "mooshroom",
        "snowman" => "snow_golem",
        "villagergolem" | "iron_golem" => "iron_golem",
        "wither_boss" => "wither",
        "enderdragon" => "ender_dragon",
        "cavespider" => "cave_spider",
        "witherskeleton" => "wither_skeleton",
        "elderguardian" => "elder_guardian",
        "polarbear" => "polar_bear",
        "armorstand" => "armor_stand",
        "fallingblock" | "dropped_block" => "falling_block",
        "dropped_item" => "item",
        "endercrystal" => "end_crystal",
        "primed_tnt" | "tnt_primed" => "tnt",
        "xp_orb" => "experience_orb",
        "xp_bottle" => "experience_bottle",
        other => other,
    };

    if MOB_TYPES.contains(&aliased) {
        return Some((DisguiseCategory::Mob, aliased.to_owned()));
    }
    if MISC_TYPES.contains(&aliased) {
        return Some((DisguiseCategory::Misc, aliased.to_owned()));
    }
    None
}

/// Tokenizes a disguise command line preserving `"quoted strings"`.
pub fn tokenize_disguise_args(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut escape = false;

    for ch in input.chars() {
        if escape {
            current.push(ch);
            escape = false;
            continue;
        }
        match ch {
            '\\' if in_quotes => escape = true,
            '"' => in_quotes = !in_quotes,
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Error returned by [`parse_disguise_spec`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseError {
    /// No disguise type was supplied.
    Empty,
    /// Unknown entity type or preset name.
    UnknownType(String),
    /// Missing required player name for `player` disguise.
    MissingPlayerName,
    /// Invalid option value (e.g. non-numeric scale).
    InvalidOption { flag: String, value: String },
    /// `setInvisible` disabled by `commands.yml`.
    InvisibilityDisabled,
    /// Scale outside configured `[min_scale, max_scale]`.
    ScaleOutOfRange { value: String, min: String, max: String },
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => f.write_str("missing disguise type"),
            Self::UnknownType(t) => write!(f, "unknown disguise type: {t}"),
            Self::MissingPlayerName => f.write_str("player disguise requires a player name"),
            Self::InvalidOption { flag, value } => {
                write!(f, "invalid value '{value}' for option '{flag}'")
            }
            Self::InvisibilityDisabled => {
                f.write_str("setInvisible is disabled by commands.yml")
            }
            Self::ScaleOutOfRange { value, min, max } => {
                write!(f, "scale {value} is outside allowed range [{min}, {max}]")
            }
        }
    }
}

/// Validation bounds extracted from `commands.yml` when parsing user commands.
#[derive(Clone, Copy, Debug)]
pub struct ParseBounds {
    /// Disallow `setInvisible` when `true`.
    pub disable_invisibility: bool,
    /// Minimum allowed scale.
    pub min_scale: f64,
    /// Maximum allowed scale.
    pub max_scale: f64,
}

impl Default for ParseBounds {
    fn default() -> Self {
        Self {
            disable_invisibility: false,
            min_scale: 0.0,
            max_scale: 50.0,
        }
    }
}

/// Parses a disguise string (e.g. `"zombie setBaby setGlowing setCustomName \"Bob\""`)
/// resolving presets first, then category + flags.
pub fn parse_disguise_spec(
    raw_input: &str,
    presets: &BTreeMap<String, String>,
    bounds: ParseBounds,
    random_uuid: bool,
    fallback_uuid: Uuid,
) -> Result<DisguiseSpec, ParseError> {
    let initial_tokens = tokenize_disguise_args(raw_input);
    let Some(first) = initial_tokens.first() else {
        return Err(ParseError::Empty);
    };

    // Expand preset if the first token matches a saved disguise in disguises.yml.
    let expanded_tokens: Vec<String> =
        if let Some(preset_cmd) = presets.get(&first.to_ascii_lowercase()) {
            let mut toks = tokenize_disguise_args(preset_cmd);
            toks.extend_from_slice(&initial_tokens[1..]);
            toks
        } else {
            initial_tokens
        };

    parse_disguise_tokens(&expanded_tokens, bounds, random_uuid, fallback_uuid)
}

/// Parses already-tokenized disguise arguments.
pub fn parse_disguise_tokens(
    tokens: &[String],
    bounds: ParseBounds,
    random_uuid: bool,
    fallback_uuid: Uuid,
) -> Result<DisguiseSpec, ParseError> {
    let Some(type_tok) = tokens.first() else {
        return Err(ParseError::Empty);
    };

    let Some((category, short_name)) = classify_entity_type(type_tok) else {
        return Err(ParseError::UnknownType(type_tok.clone()));
    };

    let mut idx = 1usize;
    let mut player_name: Option<String> = None;
    let mut options = DisguiseOptions::default();

    if category == DisguiseCategory::Player {
        let Some(name) = tokens.get(idx) else {
            return Err(ParseError::MissingPlayerName);
        };
        player_name = Some(name.clone());
        idx += 1;
    } else if short_name == "falling_block"
        && let Some(next) = tokens.get(idx)
        && !looks_like_option_flag(next)
    {
        options.block_state = Some(normalize_mc_key(next));
        idx += 1;
    } else if short_name == "item"
        && let Some(next) = tokens.get(idx)
        && !looks_like_option_flag(next)
    {
        options.item_type = Some(normalize_mc_key(next));
        idx += 1;
    }

    apply_disguise_flags(&tokens[idx..], bounds, &mut options)?;

    let disguise_uuid = if random_uuid {
        Uuid::from_u128(uuid::Uuid::new_v4().as_u128())
    } else {
        fallback_uuid
    };

    Ok(DisguiseSpec {
        category,
        entity_type: format!("minecraft:{short_name}"),
        short_name,
        player_name,
        disguise_uuid,
        custom_model: None,
        custom_source: None,
        options,
        applied_at: Instant::now(),
    })
}

/// Parses trailing LibsDisguises option flags into an existing [`DisguiseOptions`] struct.
pub fn apply_disguise_flags(
    tokens: &[String],
    bounds: ParseBounds,
    options: &mut DisguiseOptions,
) -> Result<(), ParseError> {
    let mut idx = 0usize;
    while idx < tokens.len() {
        let tok = &tokens[idx];
        let low = tok.to_ascii_lowercase();
        idx += 1;

        match low.as_str() {
            "setbaby" | "baby" => {
                if let Some(val) = consume_optional_bool(tokens, &mut idx) {
                    options.baby = Some(val);
                } else {
                    options.baby = Some(true);
                }
            }
            "setadult" | "adult" => {
                options.baby = Some(false);
            }
            "setinvisible" | "invisible" | "invis" => {
                let val = consume_optional_bool(tokens, &mut idx).unwrap_or(true);
                if val && bounds.disable_invisibility {
                    return Err(ParseError::InvisibilityDisabled);
                }
                options.invisible = val;
            }
            "setglowing" | "glowing" | "glow" => {
                options.glowing = consume_optional_bool(tokens, &mut idx).unwrap_or(true);
            }
            "setburning" | "burning" | "setonfire" | "fire" => {
                options.burning = consume_optional_bool(tokens, &mut idx).unwrap_or(true);
            }
            "setsneaking" | "sneaking" | "crouching" => {
                options.sneaking = consume_optional_bool(tokens, &mut idx).unwrap_or(true);
            }
            "setsprinting" | "sprinting" => {
                options.sprinting = consume_optional_bool(tokens, &mut idx).unwrap_or(true);
            }
            "setsilent" | "silent" => {
                options.silent = consume_optional_bool(tokens, &mut idx).unwrap_or(true);
            }
            "setnogravity" | "nogravity" => {
                options.no_gravity = consume_optional_bool(tokens, &mut idx).unwrap_or(true);
            }
            "setcustomnamevisible" | "customnamevisible" => {
                options.custom_name_visible =
                    consume_optional_bool(tokens, &mut idx).unwrap_or(true);
            }
            "sethidename" | "hidename" => {
                options.hide_name = Some(consume_optional_bool(tokens, &mut idx).unwrap_or(true));
            }
            "showname" | "setshowname" => {
                options.hide_name = Some(false);
            }
            "setcustomname" | "customname" | "name" => {
                let val = consume_required(tokens, &mut idx, tok)?;
                options.custom_name = Some(val);
                options.custom_name_visible = true;
            }
            "setcolor" | "color" | "setcollarcolor" | "setwoolcolor" => {
                options.color = Some(consume_required(tokens, &mut idx, tok)?.to_ascii_lowercase());
            }
            "setvariant" | "variant" | "settype" | "setprofession" | "setfoxtype"
            | "setcattype" | "setwolftype" | "setfrogvariant" | "setstyle" => {
                options.variant =
                    Some(consume_required(tokens, &mut idx, tok)?.to_ascii_lowercase());
            }
            "setskin" | "skin" => {
                options.skin = Some(consume_required(tokens, &mut idx, tok)?);
            }
            "setblock" | "block" | "setblockstate" => {
                options.block_state = Some(normalize_mc_key(&consume_required(
                    tokens, &mut idx, tok,
                )?));
            }
            "setitem" | "item" => {
                options.item_type = Some(normalize_mc_key(&consume_required(
                    tokens, &mut idx, tok,
                )?));
            }
            "setiteminmainhand" | "mainhand" | "hand" => {
                options.main_hand = Some(consume_required(tokens, &mut idx, tok)?);
            }
            "setiteminoffhand" | "offhand" => {
                options.off_hand = Some(consume_required(tokens, &mut idx, tok)?);
            }
            "setarmor" | "armor" => {
                let csv = consume_required(tokens, &mut idx, tok)?;
                for (slot_idx, part) in csv.split(',').take(4).enumerate() {
                    let trimmed = part.trim();
                    if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("air") {
                        options.armor[slot_idx] = Some(trimmed.to_owned());
                    }
                }
            }
            "setsoundgroup" | "soundgroup" => {
                options.sound_group =
                    Some(consume_required(tokens, &mut idx, tok)?.to_ascii_uppercase());
            }
            "setsize" | "size" => {
                let raw = consume_required(tokens, &mut idx, tok)?;
                let size = raw.parse::<i32>().map_err(|_| ParseError::InvalidOption {
                    flag: tok.clone(),
                    value: raw,
                })?;
                options.size = Some(size.clamp(1, 64));
            }
            "setscale" | "scale" => {
                let raw = consume_required(tokens, &mut idx, tok)?;
                let val = raw.parse::<f64>().map_err(|_| ParseError::InvalidOption {
                    flag: tok.clone(),
                    value: raw.clone(),
                })?;
                if !val.is_finite() || val < bounds.min_scale || val > bounds.max_scale {
                    return Err(ParseError::ScaleOutOfRange {
                        value: raw,
                        min: bounds.min_scale.to_string(),
                        max: bounds.max_scale.to_string(),
                    });
                }
                options.scale = Some(val);
            }
            "setexpires" | "expires" => {
                let raw = consume_required(tokens, &mut idx, tok)?;
                let secs = parse_duration_secs(&raw).ok_or_else(|| ParseError::InvalidOption {
                    flag: tok.clone(),
                    value: raw,
                })?;
                options.expires_after = Some(Duration::from_secs(secs));
            }
            _ => {
                if let Some(next) = tokens.get(idx)
                    && !looks_like_option_flag(next)
                {
                    options.extra.insert(low, next.clone());
                    idx += 1;
                } else {
                    options.extra.insert(low, "true".to_owned());
                }
            }
        }
    }
    Ok(())
}

fn looks_like_option_flag(tok: &str) -> bool {
    let low = tok.to_ascii_lowercase();
    low.starts_with("set")
        || matches!(
            low.as_str(),
            "baby" | "adult" | "invisible" | "invis" | "glowing" | "glow" | "burning" | "sneaking"
                | "sprinting" | "silent" | "nogravity" | "hidename" | "showname"
        )
}

fn consume_optional_bool(tokens: &[String], idx: &mut usize) -> Option<bool> {
    let tok = tokens.get(*idx)?;
    match tok.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => {
            *idx += 1;
            Some(true)
        }
        "false" | "no" | "off" | "0" => {
            *idx += 1;
            Some(false)
        }
        _ => None,
    }
}

fn consume_required(tokens: &[String], idx: &mut usize, flag: &str) -> Result<String, ParseError> {
    let Some(val) = tokens.get(*idx) else {
        return Err(ParseError::InvalidOption {
            flag: flag.to_owned(),
            value: String::new(),
        });
    };
    *idx += 1;
    Ok(val.clone())
}

fn normalize_mc_key(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.contains(':') {
        lower
    } else {
        format!("minecraft:{lower}")
    }
}

fn parse_duration_secs(raw: &str) -> Option<u64> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if let Some(s) = trimmed.strip_suffix('s') {
        s.parse::<u64>().ok()
    } else if let Some(m) = trimmed.strip_suffix('m') {
        m.parse::<u64>().ok().map(|v| v.saturating_mul(60))
    } else if let Some(h) = trimmed.strip_suffix('h') {
        h.parse::<u64>().ok().map(|v| v.saturating_mul(3600))
    } else {
        trimmed.parse::<u64>().ok()
    }
}

/// Thread-safe registry tracking active disguises, entity IDs, self-disguise toggles,
/// seethrough overrides, and custom presets.
#[derive(Debug)]
pub struct DisguiseRegistry {
    enabled: AtomicBool,
    default_view_self: AtomicBool,
    /// Active disguise keyed by target entity UUID.
    disguises: DashMap<UuidKey, DisguiseSpec>,
    /// Mapping `network_entity_id -> entity UUID` for zero-lock network-thread packet rewriting.
    entity_ids: DashMap<i32, UuidKey>,
    /// Reverse mapping `entity UUID -> network_entity_id`.
    uuid_to_entity_id: DashMap<UuidKey, i32>,
    /// Online player name index (`lowercase name -> UUID`).
    names_to_uuid: DashMap<String, UuidKey>,
    /// Reverse player name index (`UUID -> canonical name`).
    uuid_to_name: DashMap<UuidKey, String>,
    /// Players who have `libsdisguises.seethrough` (cached for lock-free network thread reads).
    seethrough_players: DashMap<UuidKey, bool>,
    /// Players who inverted `default_view_self` (persisted to `internal/preferences.json`).
    self_view_toggled: RwLock<HashSet<String>>,
    /// Players who toggled disguise notify bar.
    notify_bar_toggled: RwLock<HashSet<String>>,
    /// Custom disguise presets loaded from `configs/disguises.yml`.
    presets: RwLock<BTreeMap<String, String>>,
    /// Display names for presets.
    preset_names: RwLock<BTreeMap<String, String>>,
    /// Bounded `entity_id -> entity_type` cache observed on outbound `add_entity` packets
    /// for filtering overhead nameplate passengers (`text_display`, `armor_stand`, etc.).
    entity_types: DashMap<i32, String>,
    /// Bounded `team_name -> member names` cache observed on outbound `set_player_team` packets.
    team_members: DashMap<String, HashSet<String>>,
    /// Tracks entities currently wearing a ModelEngine rig attached by `morphdisguise`.
    attached_models: DashMap<UuidKey, String>,
}

impl Default for DisguiseRegistry {
    fn default() -> Self {
        Self::new(true)
    }
}

impl DisguiseRegistry {
    /// Creates an empty [`DisguiseRegistry`].
    pub fn new(default_view_self: bool) -> Self {
        Self {
            enabled: AtomicBool::new(true),
            default_view_self: AtomicBool::new(default_view_self),
            disguises: DashMap::new(),
            entity_ids: DashMap::new(),
            uuid_to_entity_id: DashMap::new(),
            names_to_uuid: DashMap::new(),
            uuid_to_name: DashMap::new(),
            seethrough_players: DashMap::new(),
            self_view_toggled: RwLock::new(HashSet::new()),
            notify_bar_toggled: RwLock::new(HashSet::new()),
            presets: RwLock::new(BTreeMap::new()),
            preset_names: RwLock::new(BTreeMap::new()),
            entity_types: DashMap::new(),
            team_members: DashMap::new(),
            attached_models: DashMap::new(),
        }
    }

    /// Records that `morphdisguise` attached a ModelEngine rig to `target`.
    pub fn set_attached_model(&self, target: Uuid, model_spec: String) -> Option<String> {
        self.attached_models.insert(UuidKey::from(target), model_spec)
    }

    /// Clears and returns the tracked ModelEngine rig for `target`, if any.
    pub fn take_attached_model(&self, target: Uuid) -> Option<String> {
        self.attached_models
            .remove(&UuidKey::from(target))
            .map(|(_, v)| v)
    }

    /// Drains all tracked ModelEngine rig UUIDs (used on plugin disable).
    pub fn take_all_attached_models(&self) -> Vec<Uuid> {
        let keys: Vec<UuidKey> = self.attached_models.iter().map(|e| *e.key()).collect();
        keys.into_iter()
            .filter_map(|k| self.attached_models.remove(&k).map(|_| Uuid::from(k)))
            .collect()
    }

    /// Global active toggle for packet rewriting.
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// Sets global active toggle.
    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
    }

    /// Updates default self-disguise view setting from `self_disguise.yml`.
    pub fn set_default_view_self(&self, val: bool) {
        self.default_view_self.store(val, Ordering::Relaxed);
    }

    /// Returns default self-disguise view setting.
    pub fn default_view_self(&self) -> bool {
        self.default_view_self.load(Ordering::Relaxed)
    }

    /// Loads custom disguise presets from config.
    pub fn load_presets(
        &self,
        presets: BTreeMap<String, String>,
        names: BTreeMap<String, String>,
    ) {
        *self.presets.write() = presets;
        *self.preset_names.write() = names;
    }

    /// Returns a cloned snapshot of custom presets.
    pub fn presets(&self) -> BTreeMap<String, String> {
        self.presets.read().clone()
    }

    /// Returns sorted display names of loaded presets.
    pub fn preset_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.preset_names.read().values().cloned().collect();
        names.sort();
        names
    }

    /// Loads persisted preference toggles (`internal/preferences.json`).
    pub fn load_preferences(&self, self_disguise: &[String], notify_bar: &[String]) {
        *self.self_view_toggled.write() = self_disguise
            .iter()
            .map(|s| s.to_ascii_lowercase())
            .collect();
        *self.notify_bar_toggled.write() =
            notify_bar.iter().map(|s| s.to_ascii_lowercase()).collect();
    }

    /// Exports preference toggles back to JSON-ready sorted vectors.
    pub fn export_preferences(&self) -> (Vec<String>, Vec<String>) {
        let mut sd: Vec<String> = self.self_view_toggled.read().iter().cloned().collect();
        sd.sort();
        let mut nb: Vec<String> = self.notify_bar_toggled.read().iter().cloned().collect();
        nb.sort();
        (sd, nb)
    }

    /// Registers an online player's identity, network ID, and cached `seethrough` permission.
    pub fn register_player(
        &self,
        uuid: Uuid,
        name: &str,
        entity_id: Option<i32>,
        seethrough: bool,
    ) {
        let key = UuidKey::from(uuid);
        self.names_to_uuid.insert(name.to_ascii_lowercase(), key);
        self.uuid_to_name.insert(key, name.to_owned());
        self.seethrough_players.insert(key, seethrough);
        if let Some(eid) = entity_id {
            self.update_entity_id(uuid, eid);
        }
    }

    /// Updates or associates a network entity ID with an entity UUID.
    pub fn update_entity_id(&self, uuid: Uuid, entity_id: i32) {
        let key = UuidKey::from(uuid);
        if let Some((_, old_eid)) = self.uuid_to_entity_id.remove(&key) {
            self.entity_ids.remove(&old_eid);
        }
        self.uuid_to_entity_id.insert(key, entity_id);
        self.entity_ids.insert(entity_id, key);
    }

    /// Updates cached `seethrough` flag for a viewer.
    pub fn set_seethrough(&self, uuid: Uuid, seethrough: bool) {
        self.seethrough_players
            .insert(UuidKey::from(uuid), seethrough);
    }

    /// Returns whether `viewer` can see through disguises.
    pub fn can_seethrough(&self, viewer: Uuid) -> bool {
        self.seethrough_players
            .get(&UuidKey::from(viewer))
            .is_some_and(|r| *r.value())
    }

    /// Removes a disconnecting player's transient indices and active disguise.
    pub fn unregister_player(&self, uuid: Uuid) -> Option<DisguiseSpec> {
        let key = UuidKey::from(uuid);
        if let Some((_, name)) = self.uuid_to_name.remove(&key) {
            self.names_to_uuid.remove(&name.to_ascii_lowercase());
        }
        if let Some((_, eid)) = self.uuid_to_entity_id.remove(&key) {
            self.entity_ids.remove(&eid);
        }
        self.seethrough_players.remove(&key);
        self.disguises.remove(&key).map(|(_, d)| d)
    }

    /// Applies (or replaces) a disguise on `target`. Returns the previous disguise if any.
    pub fn set_disguise(
        &self,
        target: Uuid,
        entity_id: Option<i32>,
        spec: DisguiseSpec,
    ) -> Option<DisguiseSpec> {
        let key = UuidKey::from(target);
        if let Some(eid) = entity_id {
            self.update_entity_id(target, eid);
        }
        self.disguises.insert(key, spec)
    }

    /// Removes any active disguise on `target`.
    pub fn remove_disguise(&self, target: Uuid) -> Option<DisguiseSpec> {
        self.disguises
            .remove(&UuidKey::from(target))
            .map(|(_, spec)| spec)
    }

    /// Returns `true` if `target` currently has a non-expired disguise.
    pub fn is_disguised(&self, target: Uuid) -> bool {
        let key = UuidKey::from(target);
        if let Some(entry) = self.disguises.get(&key) {
            return !entry.value().is_expired(Instant::now());
        }
        false
    }

    /// Returns a cloned snapshot of `target`'s active disguise, if any.
    pub fn get_disguise(&self, target: Uuid) -> Option<DisguiseSpec> {
        let key = UuidKey::from(target);
        let spec = self.disguises.get(&key).map(|r| r.value().clone())?;
        if spec.is_expired(Instant::now()) {
            self.disguises.remove(&key);
            return None;
        }
        Some(spec)
    }

    /// Looks up the active disguise and target UUID for a network `entity_id`.
    pub fn get_by_entity_id(&self, entity_id: i32) -> Option<(Uuid, DisguiseSpec)> {
        let key = *self.entity_ids.get(&entity_id)?.value();
        let target = Uuid::from(key);
        let spec = self.get_disguise(target)?;
        Some((target, spec))
    }

    /// Resolves a player's UUID by case-insensitive name.
    pub fn uuid_for_name(&self, name: &str) -> Option<Uuid> {
        self.names_to_uuid
            .get(&name.to_ascii_lowercase())
            .map(|r| Uuid::from(*r.value()))
    }

    /// Resolves a player's canonical name by UUID.
    pub fn name_for_uuid(&self, uuid: Uuid) -> Option<String> {
        self.uuid_to_name
            .get(&UuidKey::from(uuid))
            .map(|r| r.value().clone())
    }

    /// Resolves the network entity ID for a UUID, if known.
    pub fn entity_id_for_uuid(&self, uuid: Uuid) -> Option<i32> {
        self.uuid_to_entity_id
            .get(&UuidKey::from(uuid))
            .map(|r| *r.value())
    }

    /// Lists all active disguises as `(target_uuid, optional_name, spec)`.
    pub fn list_active(&self) -> Vec<(Uuid, Option<String>, DisguiseSpec)> {
        let now = Instant::now();
        let mut out = Vec::new();
        let mut expired = Vec::new();
        for entry in &self.disguises {
            let key = *entry.key();
            if entry.value().is_expired(now) {
                expired.push(key);
                continue;
            }
            let uuid = Uuid::from(key);
            let name = self.uuid_to_name.get(&key).map(|r| r.value().clone());
            out.push((uuid, name, entry.value().clone()));
        }
        for key in expired {
            self.disguises.remove(&key);
        }
        out
    }

    /// Lists online players as `(uuid, name)`.
    pub fn online_players(&self) -> Vec<(Uuid, String)> {
        self.uuid_to_name
            .iter()
            .map(|e| (Uuid::from(*e.key()), e.value().clone()))
            .collect()
    }

    /// Purges expired disguises and returns the UUIDs removed.
    pub fn purge_expired(&self, now: Instant) -> Vec<Uuid> {
        let mut removed = Vec::new();
        for entry in &self.disguises {
            if entry.value().is_expired(now) {
                removed.push(*entry.key());
            }
        }
        let mut uuids = Vec::with_capacity(removed.len());
        for key in removed {
            if self.disguises.remove(&key).is_some() {
                uuids.push(Uuid::from(key));
            }
        }
        uuids
    }

    /// Returns whether `player` currently wants to see their own disguise.
    pub fn is_view_self(&self, player: Uuid) -> bool {
        let key = format_uuid_hyphenated(player);
        let toggled = self.self_view_toggled.read().contains(&key);
        if toggled {
            !self.default_view_self()
        } else {
            self.default_view_self()
        }
    }

    /// Toggles `player`'s self-disguise preference and returns the new effective boolean.
    pub fn toggle_view_self(&self, player: Uuid) -> bool {
        let key = format_uuid_hyphenated(player);
        let mut set = self.self_view_toggled.write();
        if !set.remove(&key) {
            set.insert(key);
        }
        let toggled = set.contains(&format_uuid_hyphenated(player));
        if toggled {
            !self.default_view_self()
        } else {
            self.default_view_self()
        }
    }

    /// Sets `player`'s self-disguise preference explicitly.
    pub fn set_view_self(&self, player: Uuid, enabled: bool) {
        let key = format_uuid_hyphenated(player);
        let default = self.default_view_self();
        let mut set = self.self_view_toggled.write();
        if enabled == default {
            set.remove(&key);
        } else {
            set.insert(key);
        }
    }

    /// Returns total count of active disguises.
    pub fn active_count(&self) -> usize {
        self.disguises.len()
    }

    /// Returns a map of `(entity_type -> count)` for `/ld status`.
    pub fn type_breakdown(&self) -> HashMap<String, usize> {
        let mut counts = HashMap::new();
        for entry in &self.disguises {
            *counts.entry(entry.value().short_name.clone()).or_insert(0) += 1;
        }
        counts
    }

    /// Removes disguise and cached entity-id mappings for a dead/removed non-player entity.
    pub fn remove_entity(&self, entity: Uuid) {
        let key = UuidKey::from(entity);
        self.disguises.remove(&key);
        if let Some((_, eid)) = self.uuid_to_entity_id.remove(&key) {
            self.entity_ids.remove(&eid);
        }
    }

    /// Records an outbound entity's type string (bounded cache for passenger nametag stripping).
    pub fn record_entity_type(&self, entity_id: i32, entity_type: &str, max_entries: usize) {
        if max_entries == 0 {
            return;
        }
        if self.entity_types.len() >= max_entries && !self.entity_types.contains_key(&entity_id) {
            self.entity_types.clear();
        }
        self.entity_types
            .insert(entity_id, entity_type.to_ascii_lowercase());
    }

    /// Returns the cached entity type string for `entity_id`, if observed.
    pub fn cached_entity_type(&self, entity_id: i32) -> Option<String> {
        self.entity_types.get(&entity_id).map(|r| r.value().clone())
    }

    /// Tracks members of a scoreboard team (`set_player_team` Add/Join/Leave/Remove).
    pub fn record_team_set(&self, team: &str, members: &[String], max_entries: usize) {
        if max_entries == 0 {
            return;
        }
        if self.team_members.len() >= max_entries && !self.team_members.contains_key(team) {
            self.team_members.clear();
        }
        let set: HashSet<String> = members.iter().map(|m| m.to_ascii_lowercase()).collect();
        self.team_members.insert(team.to_owned(), set);
    }

    /// Adds members to a cached scoreboard team.
    pub fn record_team_join(&self, team: &str, members: &[String], max_entries: usize) {
        if max_entries == 0 {
            return;
        }
        if self.team_members.len() >= max_entries && !self.team_members.contains_key(team) {
            self.team_members.clear();
        }
        let mut entry = self.team_members.entry(team.to_owned()).or_default();
        for m in members {
            entry.insert(m.to_ascii_lowercase());
        }
    }

    /// Removes members from a cached scoreboard team.
    pub fn record_team_leave(&self, team: &str, members: &[String]) {
        if let Some(mut entry) = self.team_members.get_mut(team) {
            for m in members {
                entry.remove(&m.to_ascii_lowercase());
            }
        }
    }

    /// Removes a cached scoreboard team entry.
    pub fn record_team_remove(&self, team: &str) {
        self.team_members.remove(team);
    }

    /// Returns `true` if any member of `team` (or `inline_members`) is disguised AND wants nametag hidden.
    pub fn team_has_hidden_nametag_disguise(
        &self,
        team: &str,
        inline_members: Option<&[String]>,
        default_hide: bool,
    ) -> bool {
        let wants_hide = |member: &str| {
            self.uuid_for_name(member)
                .and_then(|uuid| self.get_disguise(uuid))
                .is_some_and(|spec| spec.options.hide_name.unwrap_or(default_hide))
        };
        if let Some(members) = inline_members {
            return members.iter().any(|m| wants_hide(m));
        }
        self.team_members
            .get(team)
            .is_some_and(|entry| entry.iter().any(|m| wants_hide(m)))
    }

    /// Clears all active disguises and cached lookup maps (used on plugin disable).
    pub fn clear_all(&self) {
        self.disguises.clear();
        self.entity_ids.clear();
        self.uuid_to_entity_id.clear();
        self.names_to_uuid.clear();
        self.uuid_to_name.clear();
        self.seethrough_players.clear();
        self.entity_types.clear();
        self.team_members.clear();
    }
}

/// Formats a `soulshale_abi::Uuid` as lowercase hyphenated RFC-4122 string.
pub fn format_uuid_hyphenated(id: Uuid) -> String {
    uuid::Uuid::from_u128(id.to_u128()).hyphenated().to_string()
}
