//! Flag registry and 6-tier precedence evaluator:
//! `Subclaim > Claim > ClaimGroup > Default(ClaimType) > World > Server`.

pub mod defs;
pub mod runtime;

use serde::{Deserialize, Serialize};

use crate::model::index::ClaimWorldIndex;
use crate::model::{Claim, ClaimType};

/// Logical category tab shown inside the Flag GUI Studio.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlagCategory {
    Protection,
    Combat,
    MobsPets,
    FarmingNieko,
    Movement,
    Advanced,
}

impl FlagCategory {
    pub fn label(self, lang: &str) -> &'static str {
        match (self, lang) {
            (Self::Protection, "en") => "Protection & Blocks",
            (Self::Protection, _) => "Bảo vệ & Khối",
            (Self::Combat, "en") => "PvP & Combat",
            (Self::Combat, _) => "PvP & Sát thương",
            (Self::MobsPets, "en") => "Mobs & Pets",
            (Self::MobsPets, _) => "Mobs & Pets",
            (Self::FarmingNieko, "en") => "Farming & Nieko",
            (Self::FarmingNieko, _) => "Nông trại & Nieko",
            (Self::Movement, "en") => "Movement & Messages",
            (Self::Movement, _) => "Di chuyển & Thông báo",
            (Self::Advanced, "en") => "Advanced / Phase 3",
            (Self::Advanced, _) => "Nâng cao / Phase 3",
        }
    }
}

/// Parameter editor type used by the Flag GUI Studio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlagParamKind {
    Bool,
    Number,
    Text,
    List,
    Biome,
}

/// Static descriptor for a registered flag.
#[derive(Clone, Copy, Debug)]
pub struct FlagDef {
    pub id: &'static str,
    pub category: FlagCategory,
    pub icon: &'static str,
    pub name_vi: &'static str,
    pub desc_en: &'static str,
    pub param_kind: FlagParamKind,
    pub default_value: &'static str,
    pub phase3: bool,
}

/// Scope level targeted by Flag GUI Studio or `/claim flag`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FlagScope {
    Claim(i64),
    Group(String),
    ClaimTypeDefault(ClaimType),
    World(String),
    Server,
}

impl FlagScope {
    pub fn label(&self) -> String {
        match self {
            Self::Claim(id) => format!("Claim #{id}"),
            Self::Group(g) => format!("Group:{g}"),
            Self::ClaimTypeDefault(t) => format!("Default:{}", t.as_str()),
            Self::World(w) => format!("World:{w}"),
            Self::Server => "Server".to_owned(),
        }
    }
}

/// Where a resolved flag value originated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlagSource {
    Subclaim,
    Claim,
    ClaimGroup,
    TypeDefault,
    World,
    Server,
    BuiltinDefault,
}

impl FlagSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Subclaim => "subclaim",
            Self::Claim => "claim",
            Self::ClaimGroup => "group",
            Self::TypeDefault => "type_default",
            Self::World => "world",
            Self::Server => "server",
            Self::BuiltinDefault => "default",
        }
    }
}

/// Evaluated flag result with provenance for GUI lore and placeholders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedFlag {
    pub value: String,
    pub source: FlagSource,
}

impl ResolvedFlag {
    pub fn as_bool(&self) -> bool {
        parse_bool_str(&self.value).unwrap_or(false)
    }

    pub fn is_allowed(&self) -> bool {
        self.as_bool()
    }
}

/// Parses a boolean / tristate string (`allow`/`true`/`on`/`yes` vs `deny`/`false`/`off`/`no`).
pub fn parse_bool_str(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "allow" | "true" | "on" | "yes" | "1" => Some(true),
        "deny" | "false" | "off" | "no" | "0" => Some(false),
        _ => None,
    }
}

/// Cycles tristate flag value `None (inherit) -> Some("allow") -> Some("deny") -> None`.
pub fn cycle_tristate(current: Option<&str>) -> Option<&'static str> {
    match current.and_then(parse_bool_str) {
        None => Some("allow"),
        Some(true) => Some("deny"),
        Some(false) => None,
    }
}

/// Resolves `flag` using strict 6-tier precedence:
/// `Subclaim > Parent/Claim > ClaimGroup > Default(ClaimType) > World > Server > BuiltinDefault`.
pub fn resolve_flag(
    index: &ClaimWorldIndex,
    claim: Option<&Claim>,
    world: &str,
    flag_id: &str,
) -> ResolvedFlag {
    let key = flag_id.to_ascii_lowercase();
    let world_key = world.to_ascii_lowercase();

    if let Some(c) = claim {
        // 1. Subclaim or direct claim local override
        if let Some(val) = c.flags.get(&key) {
            let src = if c.parent_id.is_some() {
                FlagSource::Subclaim
            } else {
                FlagSource::Claim
            };
            return ResolvedFlag {
                value: val.clone(),
                source: src,
            };
        }
        // 2. Parent claim override (if inherit_parent is true)
        if c.inherit_parent
            && let Some(pid) = c.parent_id
            && let Some(parent) = index.claims.get(&pid)
        {
            if let Some(val) = parent.flags.get(&key) {
                return ResolvedFlag {
                    value: val.clone(),
                    source: FlagSource::Claim,
                };
            }
            if let Some(ref gid) = parent.group_id
                && let Some(gmap) = index.group_flags.get(gid)
                && let Some(val) = gmap.get(&key)
            {
                return ResolvedFlag {
                    value: val.clone(),
                    source: FlagSource::ClaimGroup,
                };
            }
        }
        // 3. ClaimGroup override
        if let Some(ref gid) = c.group_id
            && let Some(gmap) = index.group_flags.get(gid)
            && let Some(val) = gmap.get(&key)
        {
            return ResolvedFlag {
                value: val.clone(),
                source: FlagSource::ClaimGroup,
            };
        }
        // 4. Default per ClaimType
        if let Some(tmap) = index.type_flags.get(c.claim_type.as_str())
            && let Some(val) = tmap.get(&key)
        {
            return ResolvedFlag {
                value: val.clone(),
                source: FlagSource::TypeDefault,
            };
        }
    } else if let Some(tmap) = index.type_flags.get(ClaimType::Wilderness.as_str())
        && let Some(val) = tmap.get(&key)
    {
        return ResolvedFlag {
            value: val.clone(),
            source: FlagSource::TypeDefault,
        };
    }

    // 5. World override
    if let Some(wmap) = index.world_flags.get(&world_key)
        && let Some(val) = wmap.get(&key)
    {
        return ResolvedFlag {
            value: val.clone(),
            source: FlagSource::World,
        };
    }

    // 6. Server global override
    if let Some(val) = index.server_flags.get(&key) {
        return ResolvedFlag {
            value: val.clone(),
            source: FlagSource::Server,
        };
    }

    // Fallback to static catalog default
    let fallback = defs::find_flag(&key).map_or("deny", |d| d.default_value);
    ResolvedFlag {
        value: fallback.to_owned(),
        source: FlagSource::BuiltinDefault,
    }
}

/// Checks whether a comma-separated list flag contains `item` (case-insensitive).
pub fn list_contains(csv: &str, item: &str) -> bool {
    let target = item.trim().trim_start_matches('/').to_ascii_lowercase();
    if target.is_empty() {
        return false;
    }
    csv.split(',')
        .map(|s| s.trim().trim_start_matches('/').to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .any(|entry| entry == target || entry == "*")
}

/// Checks whether a command is permitted given optional blacklist and whitelist CSV flags.
pub fn is_command_allowed(cmd_line: &str, blacklist_csv: &str, whitelist_csv: &str) -> bool {
    let base = cmd_line
        .trim()
        .trim_start_matches('/')
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if base.is_empty() {
        return true;
    }
    let wl = whitelist_csv.trim();
    if !wl.is_empty() {
        return list_contains(wl, &base);
    }
    if !blacklist_csv.trim().is_empty() && list_contains(blacklist_csv, &base) {
        return false;
    }
    true
}
