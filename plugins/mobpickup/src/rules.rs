//! Mob/tag predicate rules and hand-item blacklist matching (ClickMobs tag grammar).
//!
//! Supports:
//! - Plain entity names (`cow`, `minecraft:creeper`, `ender_dragon`)
//! - Tags: `?all`, `?hostile`, `?baby`, `?tamed`, `?nametagged`, `?nametagged(Foo)`,
//!  `?silent`, `?mob(creeper, zombie)`
//! - Negation: `not ?hostile`
//! - Conjunction: `?tamed ?nametagged`, `?mob(creeper, zombie) ?nametagged(Friendly!)`
//! - Whitelist takes precedence over blacklist (matching ClickMobs).

use crate::config::{ClickMobsConfig, normalize_id};

/// Snapshot of entity attributes evaluated against whitelist/blacklist rules.
#[derive(Debug, Clone, Default)]
pub struct MobSnapshot {
    /// Entity type id (e.g. `minecraft:cow` or `cow`).
    pub entity_type: String,
    /// Optional custom name (plain text).
    pub custom_name: Option<String>,
    /// Whether the entity is a baby (`age < 0`).
    pub is_baby: bool,
    /// Whether the entity is tamed.
    pub is_tamed: bool,
    /// Whether the entity is silent.
    pub is_silent: bool,
}

/// Explicit allowlist of simple living mobs whose core state can be safely picked up
/// and released without losing inventories (donkey/mule/llama), trades (villager/wandering_trader),
/// ownership/equipment, or allowing crafted PDC items to spawn TNT/end_crystal/bosses.
#[must_use]
pub fn is_safe_pickup_mob(entity_type: &str) -> bool {
    let bare = normalize_id(entity_type);
    matches!(
        bare.as_str(),
        "allay"
            | "armadillo"
            | "axolotl"
            | "bat"
            | "bee"
            | "blaze"
            | "bogged"
            | "breeze"
            | "camel"
            | "cat"
            | "cave_spider"
            | "chicken"
            | "cod"
            | "cow"
            | "creaking"
            | "creeper"
            | "dolphin"
            | "drowned"
            | "enderman"
            | "endermite"
            | "fox"
            | "frog"
            | "ghast"
            | "glow_squid"
            | "goat"
            | "guardian"
            | "hoglin"
            | "husk"
            | "iron_golem"
            | "magma_cube"
            | "mooshroom"
            | "ocelot"
            | "panda"
            | "parrot"
            | "phantom"
            | "pig"
            | "piglin"
            | "piglin_brute"
            | "pillager"
            | "polar_bear"
            | "pufferfish"
            | "rabbit"
            | "ravager"
            | "salmon"
            | "sheep"
            | "shulker"
            | "silverfish"
            | "skeleton"
            | "slime"
            | "sniffer"
            | "snow_golem"
            | "spider"
            | "squid"
            | "stray"
            | "strider"
            | "tadpole"
            | "tropical_fish"
            | "turtle"
            | "vex"
            | "vindicator"
            | "witch"
            | "wither_skeleton"
            | "wolf"
            | "zoglin"
            | "zombie"
            | "zombie_villager"
            | "zombified_piglin"
    )
}

/// Returns `true` if `entity_type` is classified as a vanilla hostile mob.
#[must_use]
pub fn is_hostile_mob(entity_type: &str) -> bool {
    let bare = normalize_id(entity_type);
    matches!(
        bare.as_str(),
        "blaze"
            | "bogged"
            | "breeze"
            | "creeper"
            | "drowned"
            | "elder_guardian"
            | "ender_dragon"
            | "enderman"
            | "endermite"
            | "evoker"
            | "ghast"
            | "giant"
            | "guardian"
            | "hoglin"
            | "husk"
            | "illusioner"
            | "magma_cube"
            | "phantom"
            | "piglin_brute"
            | "pillager"
            | "ravager"
            | "shulker"
            | "silverfish"
            | "skeleton"
            | "slime"
            | "stray"
            | "vex"
            | "vindicator"
            | "warden"
            | "witch"
            | "wither"
            | "wither_skeleton"
            | "zoglin"
            | "zombie"
            | "zombie_villager"
    )
}

/// Evaluates whether a single ClickMobs rule matches `mob`.
///
/// Rules are space-separated clauses that must all hold (logical AND), each optionally
/// prefixed by `not`.
#[must_use]
pub fn rule_matches_mob(rule: &str, mob: &MobSnapshot) -> bool {
    let clauses = tokenize_rule(rule);
    if clauses.is_empty() {
        return false;
    }
    let mob_id = normalize_id(&mob.entity_type);
    let mut i = 0;
    while i < clauses.len() {
        let mut negate = false;
        let token = if clauses[i].eq_ignore_ascii_case("not") && i + 1 < clauses.len() {
            negate = true;
            i += 1;
            clauses[i].as_str()
        } else {
            clauses[i].as_str()
        };
        let matched = eval_atom(token, &mob_id, mob);
        if matched == negate {
            return false;
        }
        i += 1;
    }
    true
}

fn tokenize_rule(rule: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut paren_depth: u32 = 0;
    for ch in rule.chars() {
        match ch {
            '(' => {
                paren_depth = paren_depth.saturating_add(1);
                current.push(ch);
            }
            ')' => {
                paren_depth = paren_depth.saturating_sub(1);
                current.push(ch);
            }
            c if c.is_whitespace() && paren_depth == 0 => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn eval_atom(token: &str, mob_id: &str, mob: &MobSnapshot) -> bool {
    if !token.starts_with('?') {
        return normalize_id(token) == mob_id;
    }
    let (tag, arg) = match token.find('(') {
        Some(idx) if token.ends_with(')') => (&token[..idx], Some(&token[idx + 1..token.len() - 1])),
        _ => (token, None),
    };
    match tag.to_ascii_lowercase().as_str() {
        "?all" => true,
        "?hostile" => is_hostile_mob(mob_id),
        "?baby" => mob.is_baby,
        "?tamed" => mob.is_tamed,
        "?silent" => mob.is_silent,
        "?nametagged" => match (arg.map(str::trim), mob.custom_name.as_deref()) {
            (None, Some(name)) => !name.is_empty(),
            (Some(""), Some(name)) => !name.is_empty(),
            (Some(expected), Some(name)) => name.eq_ignore_ascii_case(expected),
            (_, None) => false,
        },
        "?mob" => arg.is_some_and(|list| {
            list.split(',')
                .any(|entry| normalize_id(entry) == mob_id)
        }),
        _ => false,
    }
}

/// Evaluates whether a mob is allowed to be picked up according to whitelist/blacklist rules.
///
/// Whitelist takes precedence over blacklist (exact ClickMobs semantics).
/// Returns `(allowed, whitelisted)`.
#[must_use]
pub fn evaluate_mob_access(cfg: &ClickMobsConfig, mob: &MobSnapshot) -> (bool, bool) {
    let whitelisted = cfg
        .whitelisted_mobs
        .iter()
        .any(|rule| rule_matches_mob(rule, mob));
    if whitelisted {
        return (true, true);
    }
    let blacklisted = cfg
        .blacklisted_mobs
        .iter()
        .any(|rule| rule_matches_mob(rule, mob));
    (!blacklisted, false)
}

/// Returns `true` when a MythicMob ID matches any configured `blocked_mythic_prefixes`
/// (case-insensitive) such as `boss_`, `pet`, `mfpet_`, `mount_`, or `wheelchair`.
#[must_use]
pub fn is_mythic_id_blocked(cfg: &ClickMobsConfig, mythic_mob_id: &str) -> bool {
    let lower = mythic_mob_id.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return true;
    }
    cfg.blocked_mythic_prefixes.iter().any(|pref| {
        let p = pref.trim().to_ascii_lowercase();
        !p.is_empty() && lower.starts_with(&p)
    })
}

/// Evaluates whether a wild, ownerless MythicMob is allowed to be picked up.
///
/// Checks `allow_wild_mythicmobs`, `blocked_mythic_prefixes`, exact `mythic_mob_id`
/// whitelist/blacklist, and finally base vanilla `entity_type` blacklist (unless whitelisted).
#[must_use]
pub fn evaluate_wild_mythic_access(
    cfg: &ClickMobsConfig,
    mythic_mob_id: &str,
    base_mob: &MobSnapshot,
) -> (bool, bool) {
    if !cfg.allow_wild_mythicmobs || is_mythic_id_blocked(cfg, mythic_mob_id) {
        return (false, false);
    }
    let mythic_snap = MobSnapshot {
        entity_type: mythic_mob_id.to_owned(),
        custom_name: base_mob.custom_name.clone(),
        is_baby: base_mob.is_baby,
        is_tamed: base_mob.is_tamed,
        is_silent: base_mob.is_silent,
    };
    let explicit_wl = cfg
        .whitelisted_mobs
        .iter()
        .any(|r| rule_matches_mob(r, &mythic_snap));
    if explicit_wl {
        return (true, true);
    }
    let explicit_bl = cfg
        .blacklisted_mobs
        .iter()
        .any(|r| rule_matches_mob(r, &mythic_snap));
    if explicit_bl {
        return (false, false);
    }
    evaluate_mob_access(cfg, base_mob)
}

/// Returns `true` if `item_id` (empty string means empty hand) blocks picking up a mob.
///
/// Harnesses (`*_harness`) are always blocked for Happy Ghast compatibility, matching ClickMobs.
#[must_use]
pub fn is_item_blocked(cfg: &ClickMobsConfig, item_id: Option<&str>) -> bool {
    let Some(raw) = item_id else {
        return false;
    };
    let bare = normalize_id(raw);
    if bare.is_empty() || bare == "air" {
        return false;
    }
    if bare.ends_with("_harness") || bare == "harness" {
        return true;
    }
    cfg.blacklisted_items_in_hand.iter().any(|entry| {
        let e = entry.trim();
        e.eq_ignore_ascii_case("?all") || normalize_id(e) == bare
    })
}

/// Formats a mob id like `minecraft:zombie_villager` as `Zombie Villager`.
#[must_use]
pub fn prettify_mob_name(entity_type: &str) -> String {
    normalize_id(entity_type)
        .split('_')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Maps a bare mob id to its vanilla spawn egg item key when known, falling back to `paper`.
#[must_use]
pub fn spawn_egg_item_for(entity_type: &str) -> String {
    let bare = normalize_id(entity_type);
    if matches!(
        bare.as_str(),
        "allay"
            | "armadillo"
            | "axolotl"
            | "bat"
            | "bee"
            | "blaze"
            | "bogged"
            | "breeze"
            | "camel"
            | "cat"
            | "cave_spider"
            | "chicken"
            | "cod"
            | "cow"
            | "creaking"
            | "creeper"
            | "dolphin"
            | "donkey"
            | "drowned"
            | "elder_guardian"
            | "ender_dragon"
            | "enderman"
            | "endermite"
            | "evoker"
            | "fox"
            | "frog"
            | "ghast"
            | "glow_squid"
            | "goat"
            | "guardian"
            | "happy_ghast"
            | "hoglin"
            | "horse"
            | "husk"
            | "iron_golem"
            | "llama"
            | "magma_cube"
            | "mooshroom"
            | "mule"
            | "ocelot"
            | "panda"
            | "parrot"
            | "phantom"
            | "pig"
            | "piglin"
            | "piglin_brute"
            | "pillager"
            | "polar_bear"
            | "pufferfish"
            | "rabbit"
            | "ravager"
            | "salmon"
            | "sheep"
            | "shulker"
            | "silverfish"
            | "skeleton"
            | "skeleton_horse"
            | "slime"
            | "sniffer"
            | "snow_golem"
            | "spider"
            | "squid"
            | "stray"
            | "strider"
            | "tadpole"
            | "trader_llama"
            | "tropical_fish"
            | "turtle"
            | "vex"
            | "villager"
            | "vindicator"
            | "wandering_trader"
            | "warden"
            | "witch"
            | "wither"
            | "wither_skeleton"
            | "wolf"
            | "zoglin"
            | "zombie"
            | "zombie_horse"
            | "zombie_villager"
            | "zombified_piglin"
    ) {
        format!("minecraft:{bare}_spawn_egg")
    } else {
        "minecraft:paper".to_owned()
    }
}
