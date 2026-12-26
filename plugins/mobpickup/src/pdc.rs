//! PDC payload serialization/deserialization for captured mobs.

use serde::{Deserialize, Serialize};

/// PDC key stored on captured mob items (string JSON payload).
pub const PDC_KEY_MOB_DATA: &str = "mobpickup:mob_data";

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
    if parts.is_empty() {
        "{}".to_owned()
    } else {
        format!("{{{}}}", parts.join(","))
    }
}
