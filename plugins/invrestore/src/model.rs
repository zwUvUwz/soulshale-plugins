//! Snapshot data model and JSON/YAML serialization for H2 migration & restore.

use serde::{Deserialize, Serialize};

/// A single serialized item slot inside a backup snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedItem {
    /// Logical slot index within its section (0..35 contents, 0..3 armor, 0 offhand, 0..26 ender).
    pub slot: u32,
    /// Namespaced Minecraft item ID (e.g. `"minecraft:diamond_sword"`).
    pub item_id: String,
    /// Stack size (1..=99).
    pub count: u32,
    /// Optional full SNBT representation preserving enchants, custom name, lore, and components.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snbt: Option<String>,
}

impl SavedItem {
    /// Returns a compact human-readable label (e.g. `"diamond_sword x1"`).
    pub fn display_label(&self) -> String {
        let short = self
            .item_id
            .strip_prefix("minecraft:")
            .unwrap_or(&self.item_id);
        if self.count > 1 {
            format!("{short} x{}", self.count)
        } else {
            short.to_owned()
        }
    }
}

/// Complete inventory snapshot stored in `ir_backups`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BackupSnapshot {
    /// Auto-increment database id (`0` before insert).
    pub id: i64,
    /// Player UUID (hyphenated lowercase).
    pub player_uuid: String,
    /// Player display name at snapshot time.
    pub player_name: String,
    /// Uppercase reason (`DEATH`, `JOIN`, `QUIT`, `WORLD_CHANGE`, `MANUAL`, etc.).
    pub reason: String,
    /// World name or dimension key.
    pub world: String,
    /// Player X coordinate.
    pub x: f64,
    /// Player Y coordinate.
    pub y: f64,
    /// Player Z coordinate.
    pub z: f64,
    /// Experience level.
    pub level: i32,
    /// Experience progress (`0.0..=1.0`).
    pub xp: f64,
    /// Main inventory & hotbar slots (0..35).
    pub contents: Vec<SavedItem>,
    /// Armor slots (feet=0, legs=1, chest=2, head=3 — corresponding to player slots 36..39).
    pub armor: Vec<SavedItem>,
    /// Offhand slot (0 — corresponding to player slot 40).
    pub offhand: Vec<SavedItem>,
    /// Ender chest slots (0..26).
    pub ender: Vec<SavedItem>,
    /// Unix epoch timestamp in seconds.
    pub created_at: i64,
}

impl BackupSnapshot {
    /// Total number of non-empty items in main contents + armor + offhand.
    pub fn item_count(&self) -> usize {
        self.contents.len() + self.armor.len() + self.offhand.len()
    }

    /// Total number of non-empty items in the ender chest snapshot.
    pub fn ender_count(&self) -> usize {
        self.ender.len()
    }

    /// Number of shulker boxes required to export all main/armor/offhand items (27 slots each).
    pub fn shulker_slots_needed(&self) -> usize {
        let total = self.item_count();
        if total == 0 {
            1
        } else {
            total.div_ceil(27)
        }
    }

    /// Formats the snapshot location as `"world (x, y, z)"`.
    pub fn location_label(&self) -> String {
        format!(
            "{} ({:.1}, {:.1}, {:.1})",
            self.world, self.x, self.y, self.z
        )
    }

    /// Formats `created_at` using the given `chrono` strftime pattern.
    pub fn format_time(&self, chrono_fmt: &str) -> String {
        chrono::DateTime::from_timestamp(self.created_at, 0)
            .map(|dt| dt.format(chrono_fmt).to_string())
            .unwrap_or_else(|| self.created_at.to_string())
    }
}

/// Lightweight summary row returned for paginated GUI lists.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BackupSummary {
    /// Database id.
    pub id: i64,
    /// Player UUID.
    pub player_uuid: String,
    /// Player name.
    pub player_name: String,
    /// Reason string.
    pub reason: String,
    /// World name.
    pub world: String,
    /// X coordinate.
    pub x: f64,
    /// Y coordinate.
    pub y: f64,
    /// Z coordinate.
    pub z: f64,
    /// XP level.
    pub level: i32,
    /// Unix epoch timestamp in seconds.
    pub created_at: i64,
}

/// Input payload for inserting a new backup row.
#[derive(Clone, Debug, Serialize)]
pub struct NewBackup<'a> {
    /// Player UUID string.
    pub player_uuid: &'a str,
    /// Player name.
    pub player_name: &'a str,
    /// Canonical uppercase reason.
    pub reason: &'a str,
    /// World name.
    pub world: &'a str,
    /// X coordinate.
    pub x: f64,
    /// Y coordinate.
    pub y: f64,
    /// Z coordinate.
    pub z: f64,
    /// Experience level.
    pub level: i32,
    /// Experience progress (`0.0..=1.0`).
    pub xp: f64,
    /// Main contents (slots 0..35).
    pub contents: &'a [SavedItem],
    /// Armor slots (0..3).
    pub armor: &'a [SavedItem],
    /// Offhand slot (0).
    pub offhand: &'a [SavedItem],
    /// Ender chest slots (0..26).
    pub ender: &'a [SavedItem],
    /// Unix epoch seconds.
    pub created_at: i64,
}

/// Portable export envelope for migrating AxInventoryRestore H2 dumps to SQLite WAL.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BackupExportEnvelope {
    /// Format version (`1`).
    pub version: u32,
    /// Source database tag (e.g. `"AxInventoryRestore-H2"` or `"InvRestore-SQLite"`).
    pub source: String,
    /// Export timestamp (epoch seconds).
    pub exported_at: i64,
    /// Serialized backup snapshots.
    pub backups: Vec<BackupSnapshot>,
}
