//! Lossless YAML persistence for `playerdata.yml` and `userdata/<uuid>.yml`.
//!
//! Matches the exact key layout written by Java `RadarNavigator` so all existing player
//! files load and round-trip without data loss.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use uuid::Uuid as StdUuid;

/// Parsed world location serialized as `"world,x,y,z"`.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedLocation {
    /// World name (e.g. `world`, `world_nether`, `world_the_end`).
    pub world: String,
    /// X coordinate.
    pub x: f64,
    /// Y coordinate.
    pub y: f64,
    /// Z coordinate.
    pub z: f64,
}

impl SavedLocation {
    /// Creates a new saved location.
    #[must_use]
    pub fn new(world: impl Into<String>, x: f64, y: f64, z: f64) -> Self {
        Self {
            world: world.into(),
            x,
            y,
            z,
        }
    }

    /// Parses `"world,x,y,z"` (tolerating extra trailing fields like yaw/pitch).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let mut parts = raw.trim().split(',');
        let world = parts.next()?.trim();
        if world.is_empty() {
            return None;
        }
        let x = parts.next()?.trim().parse::<f64>().ok()?;
        let y = parts.next()?.trim().parse::<f64>().ok()?;
        let z = parts.next()?.trim().parse::<f64>().ok()?;
        if !x.is_finite() || !y.is_finite() || !z.is_finite() {
            return None;
        }
        Some(Self {
            world: world.to_owned(),
            x,
            y,
            z,
        })
    }

    /// Encodes as `"world,x,y,z"` with 2 decimal precision.
    #[must_use]
    pub fn encode(&self) -> String {
        format!("{},{:.2},{:.2},{:.2}", self.world, self.x, self.y, self.z)
    }

    /// Euclidean 3D distance to another point in the same world.
    #[must_use]
    pub fn distance_to(&self, x: f64, y: f64, z: f64) -> f64 {
        let dx = self.x - x;
        let dy = self.y - y;
        let dz = self.z - z;
        (dx * dx + dy * dy + dz * dz).sqrt()
    }
}

/// Single entry inside `playerdata.yml`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LegacyEnergyEntry {
    /// Stored energy in seconds.
    #[serde(default = "default_energy")]
    pub energy: f64,
}

impl Default for LegacyEnergyEntry {
    fn default() -> Self {
        Self {
            energy: default_energy(),
        }
    }
}

/// Top-level `playerdata.yml` store (`players: { <uuid>: { energy: 600.0 } }`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlayerDataStore {
    /// Map of UUID string -> energy entry.
    #[serde(default)]
    pub players: BTreeMap<String, LegacyEnergyEntry>,
}

impl PlayerDataStore {
    /// Loads `playerdata.yml` from `dir`, returning empty store if absent.
    #[must_use]
    pub fn load_from_dir(dir: &Path) -> Self {
        let path = dir.join("playerdata.yml");
        match fs::read_to_string(&path) {
            Ok(content) => serde_yaml::from_str(&content).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    /// Persists `playerdata.yml` to `dir` atomically via `.tmp` + rename.
    pub fn save_to_dir(&self, dir: &Path) -> std::io::Result<()> {
        fs::create_dir_all(dir)?;
        let path = dir.join("playerdata.yml");
        let yaml = serde_yaml::to_string(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let tmp = path.with_extension("yml.tmp");
        fs::write(&tmp, yaml)?;
        if path.exists() {
            let _ = fs::remove_file(&path);
        }
        fs::rename(&tmp, &path)
    }

    /// Gets stored energy for a UUID string, if present.
    #[must_use]
    pub fn get_energy(&self, uuid_str: &str) -> Option<f64> {
        self.players.get(uuid_str).map(|e| e.energy)
    }

    /// Updates stored energy for a UUID string.
    pub fn set_energy(&mut self, uuid_str: impl Into<String>, energy: f64) {
        self.players
            .insert(uuid_str.into(), LegacyEnergyEntry { energy });
    }
}

/// Per-player file `userdata/<uuid>.yml` matching exact Java field names (camelCase).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserData {
    /// Remaining radar energy in seconds.
    #[serde(default = "default_energy")]
    pub energy_seconds: f64,
    /// Whether battery is currently depleted (must recharge before reuse).
    #[serde(default)]
    pub depleted: bool,
    /// Enabled ore block IDs (without `minecraft:` prefix).
    #[serde(default)]
    pub active_ore_ids: Vec<String>,
    /// Selected trail particle name.
    #[serde(default = "default_particle")]
    pub trail_particle_type: String,
    /// Selected trail color name.
    #[serde(default = "default_color")]
    pub trail_color: String,
    /// Personal HUD display mode override (`BOSSBAR` / `ACTIONBAR` / `BOTH`).
    #[serde(default = "default_display_mode")]
    pub personal_display_mode: String,
    /// Whether audio feedback cues are enabled.
    #[serde(default = "default_true")]
    pub sound_enabled: bool,
    /// Whether anyone can track this player without approval.
    #[serde(default)]
    pub public_tracking_mode: bool,
    /// Hologram display style (`BOTH` / `TEXT` / `BLOCK_3D`).
    #[serde(default = "default_holo_style")]
    pub holo_display_style: String,
    /// Ore hologram vertical offset (`0.6` / `1.0` / `1.5` / `2.0`).
    #[serde(default = "default_y_offset")]
    pub ore_holo_y_offset: f64,
    /// Player hologram mode (`FLOATING` / `NEARBY_ONLY` / `OFF`).
    #[serde(default = "default_player_holo_mode")]
    pub player_holo_mode: String,
    /// Whether waypoint holograms are enabled.
    #[serde(default = "default_true")]
    pub waypoint_holo_enabled: bool,
    /// Tracked target player UUID strings.
    #[serde(default, rename = "targetPlayerUUIDs")]
    pub target_player_uuids: Vec<String>,
    /// Personal named waypoints (`name -> "world,x,y,z"`).
    #[serde(default)]
    pub personal_waypoints: BTreeMap<String, String>,
    /// Custom material icons for personal waypoints (`name -> MATERIAL`).
    #[serde(default)]
    pub waypoint_icons: BTreeMap<String, String>,
    /// Optional focused target key (ore ID or player UUID).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focused_target: Option<String>,
    /// Optional last death location (`"world,x,y,z"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_death_loc: Option<String>,
    /// Optional Unix epoch milliseconds of last death.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_death_time: Option<i64>,
    /// Preserve any unknown extra keys across round-trips.
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

impl Default for UserData {
    fn default() -> Self {
        Self {
            energy_seconds: default_energy(),
            depleted: false,
            active_ore_ids: Vec::new(),
            trail_particle_type: default_particle(),
            trail_color: default_color(),
            personal_display_mode: default_display_mode(),
            sound_enabled: true,
            public_tracking_mode: false,
            holo_display_style: default_holo_style(),
            ore_holo_y_offset: default_y_offset(),
            player_holo_mode: default_player_holo_mode(),
            waypoint_holo_enabled: true,
            target_player_uuids: Vec::new(),
            personal_waypoints: BTreeMap::new(),
            waypoint_icons: BTreeMap::new(),
            focused_target: None,
            last_death_loc: None,
            last_death_time: None,
            extra: BTreeMap::new(),
        }
    }
}

impl UserData {
    /// Loads `userdata/<uuid>.yml` from `dir`, returning `None` if the file does not exist.
    #[must_use]
    pub fn load_from_dir(dir: &Path, uuid_str: &str) -> Option<Self> {
        let path = dir.join("userdata").join(format!("{uuid_str}.yml"));
        let content = fs::read_to_string(&path).ok()?;
        serde_yaml::from_str(&content).ok()
    }

    /// Loads `userdata/<uuid>.yml` from a direct file path.
    pub fn load_from_path(path: &Path) -> Result<Self, String> {
        let content = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        serde_yaml::from_str(&content).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Saves `userdata/<uuid>.yml` inside `dir` atomically via `.tmp` + rename.
    pub fn save_to_dir(&self, dir: &Path, uuid_str: &str) -> std::io::Result<()> {
        let folder = dir.join("userdata");
        fs::create_dir_all(&folder)?;
        let path = folder.join(format!("{uuid_str}.yml"));
        let yaml = serde_yaml::to_string(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let tmp = path.with_extension("yml.tmp");
        fs::write(&tmp, yaml)?;
        if path.exists() {
            let _ = fs::remove_file(&path);
        }
        fs::rename(&tmp, &path)
    }

    /// Parses the saved last death location, if valid.
    #[must_use]
    pub fn parsed_death_loc(&self) -> Option<SavedLocation> {
        self.last_death_loc.as_deref().and_then(SavedLocation::parse)
    }

    /// Lists all `userdata/*.yml` files in `dir`.
    #[must_use]
    pub fn list_files(dir: &Path) -> Vec<std::path::PathBuf> {
        let folder = dir.join("userdata");
        let Ok(read_dir) = fs::read_dir(folder) else {
            return Vec::new();
        };
        let mut files: Vec<std::path::PathBuf> = read_dir
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|ext| ext == "yml"))
            .collect();
        files.sort();
        files
    }
}

/// Converts a Soulshale ABI UUID into a hyphenated lowercase UUID string.
#[must_use]
pub fn abi_uuid_string(u: soulshale_plugin::Uuid) -> String {
    StdUuid::from_u128(u.to_u128()).hyphenated().to_string()
}

fn default_energy() -> f64 {
    600.0
}

fn default_particle() -> String {
    "END_ROD".to_owned()
}

fn default_color() -> String {
    "WHITE".to_owned()
}

fn default_display_mode() -> String {
    "BOSSBAR".to_owned()
}

fn default_holo_style() -> String {
    "BOTH".to_owned()
}

fn default_y_offset() -> f64 {
    0.6
}

fn default_player_holo_mode() -> String {
    "FLOATING".to_owned()
}

fn default_true() -> bool {
    true
}
