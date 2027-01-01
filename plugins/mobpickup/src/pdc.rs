//! PDC payload serialization/deserialization for captured mobs.

use serde::{Deserialize, Serialize};

/// PDC key stored on captured mob items (string JSON payload).
pub const PDC_KEY_MOB_DATA: &str = "mobpickup:mob_data";
/// Optional entity PDC key storing a soft owner UUID (32-char lowercase hex).
pub const PDC_KEY_OWNER_UUID: &str = "mobpickup:owner_uuid";

/// Current schema version for [`CapturedMobData`].
pub const MOB_DATA_VERSION: u32 = 1;

/// Serialized entity state embedded inside a picked-up mob item's PDC.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CapturedMobData {
    /// Schema version.
    pub version: u32,
    /// Full entity type key (e.g. `minecraft:cow`).
    pub entity_type: String,
    /// Optional custom name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_name: Option<String>,
    /// Whether the custom name should be visible.
    #[serde(default)]
    pub custom_name_visible: bool,
    /// Captured health if readable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<f64>,
    /// Captured animal/villager age (`< 0` means baby).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age: Option<i64>,
    /// Whether the mob was silent.
    #[serde(default)]
    pub silent: bool,
    /// Whether the mob was tamed.
    #[serde(default)]
    pub tamed: bool,
    /// Optional MythicMobs mob definition ID for wild, ownerless MythicMobs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mythic_mob_id: Option<String>,
    /// Optional MythicMobs spawn level (defaults to `1.0` when not readable from service v1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mythic_level: Option<f64>,
    /// Captured `minecraft:max_health` attribute base if readable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_health: Option<f64>,
    /// Captured `minecraft:scale` attribute base if readable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f64>,
    /// Whether the mob was marked persistent (skip despawn).
    #[serde(default)]
    pub persistent: bool,
    /// Whether the mob base entity was invisible (e.g. `ApplyInvisibility` MythicMobs).
    #[serde(default)]
    pub invisible: bool,
    /// Whether the mob was invulnerable.
    #[serde(default)]
    pub invulnerable: bool,
    /// Optional owner UUID (32-char lowercase hex) for vanilla tamed or soft-owned mobs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_uuid: Option<String>,
}

impl CapturedMobData {
    /// Encodes the payload to UTF-8 JSON bytes for `ItemStack::set_data`.
    pub fn to_bytes(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }

    /// Decodes a UTF-8 JSON payload read via `ItemStack::data`.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(bytes)
    }

    /// Returns `true` if the captured mob is a baby (`age < 0`).
    #[must_use]
    pub fn is_baby(&self) -> bool {
        self.age.is_some_and(|a| a < 0)
    }

    /// Returns `true` if this item carries a captured wild MythicMob.
    #[must_use]
    pub fn is_mythic(&self) -> bool {
        self.mythic_mob_id.as_deref().is_some_and(|s| !s.is_empty())
    }
}

/// Parses a vanilla `Owner` field from entity SNBT, supporting both modern
/// `Owner:[I;a,b,c,d]` int arrays and legacy dashed UUID strings.
#[must_use]
pub fn extract_snbt_owner_u128(snbt: &str) -> Option<u128> {
    let idx = snbt.find("Owner:")?;
    let rest = snbt[idx + "Owner:".len()..].trim_start();
    if let Some(after) = rest.strip_prefix("[I;") {
        let end = after.find(']')?;
        let parts: Vec<i32> = after[..end]
            .split(',')
            .filter_map(|p| p.trim().parse::<i32>().ok())
            .collect();
        if parts.len() != 4 {
            return None;
        }
        let mut out = 0u128;
        for part in parts {
            out = (out << 32) | u128::from(part as u32);
        }
        return (out != 0).then_some(out);
    }
    if let Some(after) = rest.strip_prefix('"') {
        let end = after.find('"')?;
        return parse_owner_hex(&after[..end]);
    }
    None
}

/// Parses either a 32-char hex string or a dashed UUID string into `u128`.
#[must_use]
pub fn parse_owner_hex(raw: &str) -> Option<u128> {
    let clean: String = raw.trim().chars().filter(|c| *c != '-').collect();
    if clean.len() != 32 {
        return None;
    }
    u128::from_str_radix(&clean, 16).ok().filter(|&v| v != 0)
}

/// Formats an owner UUID as lowercase 32-char hex.
#[must_use]
pub fn format_owner_hex(owner: u128) -> String {
    format!("{owner:032x}")
}

/// Formats an owner UUID as a vanilla SNBT `Owner:[I;a,b,c,d]` tag.
#[must_use]
pub fn format_snbt_owner_int_array(owner: u128) -> String {
    let a = ((owner >> 96) as u32) as i32;
    let b = ((owner >> 64) as u32) as i32;
    let c = ((owner >> 32) as u32) as i32;
    let d = (owner as u32) as i32;
    format!("Owner:[I;{a},{b},{c},{d}]")
}

/// Builds a minimal SNBT compound string for `WorldMut::spawn` restoring preserved metadata.
#[must_use]
pub fn build_spawn_snbt(data: &CapturedMobData) -> String {
    let mut parts = Vec::new();
    if let Some(health) = data.health
        && health.is_finite()
        && health > 0.0
    {
        parts.push(format!("Health:{health:.2}f"));
    }
    if let Some(age) = data.age {
        parts.push(format!("Age:{age}"));
    }
    if data.silent {
        parts.push("Silent:1b".to_owned());
    }
    if data.custom_name_visible {
        parts.push("CustomNameVisible:1b".to_owned());
    }
    if let Some(owner) = data.owner_uuid.as_deref().and_then(parse_owner_hex) {
        parts.push(format_snbt_owner_int_array(owner));
    }
    if parts.is_empty() {
        "{}".to_owned()
    } else {
        format!("{{{}}}", parts.join(","))
    }
}
