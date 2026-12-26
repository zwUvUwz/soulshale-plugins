//! Shared concurrent runtime state for `worldmgr`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use abi_support::ffi::uuid_to_bytes;
use abi_support::{OpenMenuTracker, PlayerKey};
use parking_lot::RwLock;
use soulshale_abi::worlds::world_flag;
use soulshale_plugin::abi::{Location, Uuid, Vec3, WorldHandle};
use soulshale_plugin::scheduler::TaskId;
use soulshale_plugin::{Key, Player, World};

use crate::config::{
    GuiConfig, LastPositionsFile, MainConfig, MessagesConfig, SavedLocation, WorldConfig,
    WorldEnvironment, WorldsFile, resolve_config_dir,
};
use crate::gui::GuiSession;
use crate::portals::{PortalEntry, PortalRegistry};

/// Snapshot of a loaded world's handle & metadata from the host.
#[derive(Clone, Debug)]
pub struct LoadedWorldInfo {
    /// Canonical world name (e.g. `world`, `world_nether`, `test_ice`).
    pub name: String,
    /// Host world handle.
    pub handle: WorldHandle,
    /// Dimension key (e.g. `minecraft:overworld`).
    pub dimension: String,
    /// World folder name.
    pub folder: String,
    /// Environment enum.
    pub environment: WorldEnvironment,
    /// Whether this is an extra world (non-default dimension).
    pub is_extra: bool,
    /// World seed.
    pub seed: i64,
}

/// Resolved destination coordinates for a teleport or portal jump.
#[derive(Clone, Debug, PartialEq)]
pub struct Destination {
    /// Target world name.
    pub world: String,
    /// X coordinate.
    pub x: f64,
    /// Y coordinate.
    pub y: f64,
    /// Z coordinate.
    pub z: f64,
    /// Yaw in degrees.
    pub yaw: f32,
    /// Pitch in degrees.
    pub pitch: f32,
    /// Human-readable target label (world or portal name).
    pub label: String,
}

impl Destination {
    /// Converts to a Soulshale ABI [`Location`] for a loaded `world` handle.
    #[must_use]
    pub fn to_location(&self, world: WorldHandle) -> Location {
        Location {
            world,
            pos: Vec3 {
                x: self.x,
                y: self.y,
                z: self.z,
            },
            yaw: self.yaw,
            pitch: self.pitch,
        }
    }
}

/// Thread-safe plugin state shared across commands, event handlers, GUI, scheduler, and C-ABI service.
#[derive(Debug)]
pub struct WorldState {
    /// Resolved config/data directory (`../MyWorldsStandalone` if present, else `data_dir`).
    pub config_dir: PathBuf,
    /// `config.yml`.
    pub config: RwLock<MainConfig>,
    /// `worlds.yml`.
    pub worlds: RwLock<WorldsFile>,
    /// `portals.txt`.
    pub portals: RwLock<PortalRegistry>,
    /// `gui.yml`.
    pub gui: RwLock<GuiConfig>,
    /// `messages.yml`.
    pub messages: RwLock<MessagesConfig>,
    /// `last_positions.yml`.
    pub last_positions: RwLock<LastPositionsFile>,
    /// Active per-player open GUI sessions.
    pub gui_menus: OpenMenuTracker<GuiSession>,
    /// Per-player teleport cooldown timestamps.
    pub teleport_cooldowns: RwLock<HashMap<PlayerKey, Instant>>,
    /// Per-player portal trigger cooldown timestamps.
    pub portal_cooldowns: RwLock<HashMap<PlayerKey, Instant>>,
    /// Live handle map: lowercase world name -> [`LoadedWorldInfo`].
    pub loaded_by_name: RwLock<HashMap<String, LoadedWorldInfo>>,
    /// Reverse live handle map: `(index, generation)` -> canonical world name.
    pub name_by_handle: RwLock<HashMap<(u32, u32), String>>,
    /// Cached `Key` for `minecraft:player` (resolved during `load`).
    pub player_entity_key: RwLock<Key>,
    /// Background / repeating scheduled tasks to cancel on disable.
    pub tasks: RwLock<Vec<TaskId>>,
    /// Non-fatal startup/reload warnings.
    pub warnings: RwLock<Vec<String>>,
}

impl WorldState {
    /// Loads all configuration files from the resolved `MyWorldsStandalone` or plugin `data_dir`.
    #[must_use]
    pub fn load_from_data_dir(data_dir: &Path) -> Arc<Self> {
        let config_dir = resolve_config_dir(data_dir);
        Self::load_from_exact_dir(&config_dir)
    }

    /// Loads all configuration files directly from `config_dir`.
    #[must_use]
    pub fn load_from_exact_dir(config_dir: &Path) -> Arc<Self> {
        let mut warnings = Vec::new();
        let config = MainConfig::load_from_dir(config_dir).unwrap_or_else(|e| {
            warnings.push(e);
            MainConfig::default()
        });
        let worlds = WorldsFile::load_from_dir(config_dir).unwrap_or_else(|e| {
            warnings.push(e);
            WorldsFile::default()
        });
        let portals = PortalRegistry::load_from_dir(config_dir).unwrap_or_else(|e| {
            warnings.push(e);
            PortalRegistry::default()
        });
        let gui = GuiConfig::load_from_dir(config_dir).unwrap_or_else(|e| {
            warnings.push(e);
            GuiConfig::default()
        });
        let messages = MessagesConfig::load_from_dir(config_dir).unwrap_or_else(|e| {
            warnings.push(e);
            MessagesConfig::default()
        });
        let last_positions = LastPositionsFile::load_from_dir(config_dir).unwrap_or_else(|e| {
            warnings.push(e);
            LastPositionsFile::default()
        });

        Arc::new(Self {
            config_dir: config_dir.to_path_buf(),
            config: RwLock::new(config),
            worlds: RwLock::new(worlds),
            portals: RwLock::new(portals),
            gui: RwLock::new(gui),
            messages: RwLock::new(messages),
            last_positions: RwLock::new(last_positions),
            gui_menus: OpenMenuTracker::new(),
            teleport_cooldowns: RwLock::new(HashMap::new()),
            portal_cooldowns: RwLock::new(HashMap::new()),
            loaded_by_name: RwLock::new(HashMap::new()),
            name_by_handle: RwLock::new(HashMap::new()),
            player_entity_key: RwLock::new(Key::NONE),
            tasks: RwLock::new(Vec::new()),
            warnings: RwLock::new(warnings),
        })
    }

    /// Reloads all YAML/text config files from disk in place.
    pub fn reload(&self) -> Result<(), String> {
        let config = MainConfig::load_from_dir(&self.config_dir)?;
        let worlds = WorldsFile::load_from_dir(&self.config_dir)?;
        let portals = PortalRegistry::load_from_dir(&self.config_dir)?;
        let gui = GuiConfig::load_from_dir(&self.config_dir)?;
        let messages = MessagesConfig::load_from_dir(&self.config_dir)?;
        let last_positions = LastPositionsFile::load_from_dir(&self.config_dir)?;

        *self.config.write() = config;
        *self.worlds.write() = worlds;
        *self.portals.write() = portals;
        *self.gui.write() = gui;
        *self.messages.write() = messages;
        *self.last_positions.write() = last_positions;
        Ok(())
    }

    /// Synchronizes live loaded worlds from the Soulshale host into the handle cache and ensures
    /// every loaded world has an entry in `worlds.yml`.
    pub fn sync_loaded_worlds(&self) {
        let Ok(live_worlds) = World::all() else {
            return;
        };
        let mut by_name = HashMap::new();
        let mut by_handle = HashMap::new();
        let mut discovered = Vec::new();

        for w in live_worlds {
            let mut snapshot: Option<LoadedWorldInfo> = None;
            let _ = w.info(|info| {
                let loaded = (info.flags & world_flag::LOADED) != 0;
                if !loaded {
                    return;
                }
                let folder = read_abi_str(info.folder);
                let dimension = read_abi_str(info.dimension);
                let is_extra = (info.flags & world_flag::EXTRA) != 0;
                let environment = WorldEnvironment::from_abi(info.environment);
                let name = derive_canonical_world_name(&folder, &dimension, is_extra);
                snapshot = Some(LoadedWorldInfo {
                    name,
                    handle: info.world,
                    dimension,
                    folder,
                    environment,
                    is_extra,
                    seed: info.seed,
                });
            });
            if let Some(item) = snapshot {
                by_handle.insert((item.handle.index, item.handle.generation), item.name.clone());
                by_name.insert(item.name.to_ascii_lowercase(), item.clone());
                discovered.push(item);
            }
        }

        *self.loaded_by_name.write() = by_name;
        *self.name_by_handle.write() = by_handle;

        let mut worlds = self.worlds.write();
        for item in &discovered {
            let entry = worlds.worlds.entry(item.name.clone()).or_insert_with(|| {
                WorldConfig {
                    loaded: true,
                    environment: item.environment,
                    ..WorldConfig::default()
                }
            });
            entry.loaded = true;
            entry.environment = item.environment;
        }
    }

    /// Registers a single loaded world handle into the cache (e.g. from `WORLD_LOAD`).
    pub fn register_loaded_world(&self, handle: WorldHandle, folder: &str, dimension: &str) {
        let mut is_extra = false;
        let mut env = WorldEnvironment::Normal;
        let mut seed = 0i64;
        let _ = World(handle).info(|info| {
            is_extra = (info.flags & world_flag::EXTRA) != 0;
            env = WorldEnvironment::from_abi(info.environment);
            seed = info.seed;
        });
        let name = derive_canonical_world_name(folder, dimension, is_extra);
        let item = LoadedWorldInfo {
            name: name.clone(),
            handle,
            dimension: dimension.to_owned(),
            folder: folder.to_owned(),
            environment: env,
            is_extra,
            seed,
        };
        self.name_by_handle
            .write()
            .insert((handle.index, handle.generation), name.clone());
        self.loaded_by_name
            .write()
            .insert(name.to_ascii_lowercase(), item);

        let mut worlds = self.worlds.write();
        let cfg = worlds.worlds.entry(name).or_insert_with(|| WorldConfig {
            loaded: true,
            environment: env,
            ..WorldConfig::default()
        });
        cfg.loaded = true;
        cfg.environment = env;
    }

    /// Marks a world handle as unloaded in the cache.
    pub fn unregister_loaded_world(&self, handle: WorldHandle) {
        if let Some(name) = self
            .name_by_handle
            .write()
            .remove(&(handle.index, handle.generation))
        {
            self.loaded_by_name
                .write()
                .remove(&name.to_ascii_lowercase());
            if let Some(cfg) = self.worlds.write().worlds.get_mut(&name) {
                cfg.loaded = false;
            }
        }
    }

    /// Resolves a world's canonical name from its live [`WorldHandle`].
    #[must_use]
    pub fn world_name_for_handle(&self, handle: WorldHandle) -> Option<String> {
        if let Some(name) = self
            .name_by_handle
            .read()
            .get(&(handle.index, handle.generation))
            .cloned()
        {
            return Some(name);
        }
        // Fallback live query if handle was created before sync.
        let mut resolved = None;
        let _ = World(handle).info(|info| {
            let folder = read_abi_str(info.folder);
            let dimension = read_abi_str(info.dimension);
            let is_extra = (info.flags & world_flag::EXTRA) != 0;
            resolved = Some(derive_canonical_world_name(&folder, &dimension, is_extra));
        });
        if let Some(ref name) = resolved {
            self.name_by_handle
                .write()
                .insert((handle.index, handle.generation), name.clone());
        }
        resolved
    }

    /// Finds the live [`WorldHandle`] for a configured or loaded world name (case-insensitive).
    #[must_use]
    pub fn find_loaded_handle(&self, name: &str) -> Option<WorldHandle> {
        let lower = name.to_ascii_lowercase();
        if let Some(info) = self.loaded_by_name.read().get(&lower) {
            return Some(info.handle);
        }
        // Try host direct lookup by exact name or Vanilla dimension key.
        if let Ok(w) = World::find(name) {
            return Some(w.0);
        }
        let dim_fallback = if lower.ends_with("_nether") {
            Some("minecraft:the_nether")
        } else if lower.ends_with("_the_end") {
            Some("minecraft:the_end")
        } else if lower == "world" {
            Some("minecraft:overworld")
        } else {
            None
        };
        if let Some(dim) = dim_fallback
            && let Ok(w) = World::find(dim)
        {
            return Some(w.0);
        }
        None
    }

    /// Returns whether `name` is currently loaded.
    #[must_use]
    pub fn is_world_loaded(&self, name: &str) -> bool {
        self.find_loaded_handle(name).is_some()
    }

    /// Returns the default main world name (configured `mainWorld`, else first loaded `NORMAL`
    /// world, else `"world"`).
    #[must_use]
    pub fn main_world_name(&self) -> String {
        let configured = self.config.read().main_world.trim().to_owned();
        if !configured.is_empty() {
            return configured;
        }
        let loaded = self.loaded_by_name.read();
        let mut normals: Vec<&str> = loaded
            .values()
            .filter(|w| w.environment == WorldEnvironment::Normal && !w.is_extra)
            .map(|w| w.name.as_str())
            .collect();
        normals.sort_unstable();
        if let Some(first) = normals.first() {
            return (*first).to_owned();
        }
        if let Some(any_normal) = loaded
            .values()
            .find(|w| w.environment == WorldEnvironment::Normal)
        {
            return any_normal.name.clone();
        }
        "world".to_owned()
    }

    /// Returns sorted list of all known world names (union of `worlds.yml` and currently loaded).
    #[must_use]
    pub fn all_world_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.worlds.read().worlds.keys().cloned().collect();
        for info in self.loaded_by_name.read().values() {
            if !names.iter().any(|n| n.eq_ignore_ascii_case(&info.name)) {
                names.push(info.name.clone());
            }
        }
        names.sort();
        names
    }

    /// Returns a clone of the world's config if known (case-insensitive).
    #[must_use]
    pub fn get_world_config(&self, name: &str) -> Option<(String, WorldConfig)> {
        let worlds = self.worlds.read();
        worlds
            .find_ci(name)
            .map(|(k, v)| (k.to_owned(), v.clone()))
    }

    /// Counts online players currently located in each world handle.
    #[must_use]
    pub fn online_counts_by_world(&self) -> HashMap<String, usize> {
        let mut counts = HashMap::new();
        if let Ok(positions) = Player::positions() {
            for pos in positions {
                if let Some(wname) = self.world_name_for_handle(pos.world) {
                    *counts.entry(wname.to_ascii_lowercase()).or_insert(0) += 1;
                }
            }
        }
        counts
    }

    /// Counts online players in a specific world name.
    #[must_use]
    pub fn online_count_in_world(&self, world_name: &str) -> usize {
        self.online_counts_by_world()
            .get(&world_name.to_ascii_lowercase())
            .copied()
            .unwrap_or(0)
    }

    /// Persists `worlds.yml` to disk.
    pub fn save_worlds(&self) -> Result<(), String> {
        self.worlds.read().save_to_dir(&self.config_dir)
    }

    /// Persists `portals.txt` to disk.
    pub fn save_portals(&self) -> Result<(), String> {
        self.portals.read().save_to_dir(&self.config_dir)
    }

    /// Persists `last_positions.yml` to disk.
    pub fn save_last_positions(&self) -> Result<(), String> {
        self.last_positions.read().save_to_dir(&self.config_dir)
    }

    /// Records a player's last location in `world_name` and persists `last_positions.yml`.
    pub fn record_last_position(&self, player: Uuid, world_name: &str, loc: SavedLocation) {
        let uuid_str = format_uuid(player);
        self.last_positions.write().set(&uuid_str, world_name, loc);
        let _ = self.save_last_positions();
    }

    /// Retrieves a player's last saved position in `world_name`.
    #[must_use]
    pub fn get_last_position(&self, player: Uuid, world_name: &str) -> Option<SavedLocation> {
        let uuid_str = format_uuid(player);
        self.last_positions
            .read()
            .get(&uuid_str, world_name)
            .cloned()
    }

    /// Checks and updates teleport cooldown for `player`. Returns `Err(remaining_secs)` if cooling down.
    pub fn check_and_touch_teleport_cooldown(&self, player: Uuid) -> Result<(), f64> {
        let interval_ms = self.config.read().teleport_interval;
        if interval_ms == 0 {
            return Ok(());
        }
        let key = PlayerKey::from(player);
        let now = Instant::now();
        let interval = Duration::from_millis(interval_ms);
        let mut map = self.teleport_cooldowns.write();
        if let Some(&last) = map.get(&key) {
            let elapsed = now.saturating_duration_since(last);
            if elapsed < interval {
                let remaining = (interval - elapsed).as_secs_f64();
                return Err(remaining);
            }
        }
        map.insert(key, now);
        Ok(())
    }

    /// Short anti-bounce portal cooldown (1.5s). Returns `true` if allowed to trigger now.
    pub fn allow_portal_trigger(&self, player: Uuid) -> bool {
        let key = PlayerKey::from(player);
        let now = Instant::now();
        let mut map = self.portal_cooldowns.write();
        if let Some(&last) = map.get(&key)
            && now.saturating_duration_since(last) < Duration::from_millis(1500)
        {
            return false;
        }
        map.insert(key, now);
        true
    }

    /// Resolves a world's configured spawn coordinates from `worlds.yml` (if explicitly stored).
    #[must_use]
    pub fn configured_world_spawn(&self, world_name: &str) -> Option<SavedLocation> {
        let worlds = self.worlds.read();
        let (_, cfg) = worlds.find_ci(world_name)?;
        cfg.spawn.clone()
    }

    /// Resolves a portal name (following optional `target` chain up to 4 hops) or world name into
    /// a [`Destination`].
    #[must_use]
    pub fn resolve_destination(&self, target_name: &str) -> Option<Destination> {
        // 1. Check named portal first (following target indirection safely).
        let portals = self.portals.read();
        if let Some(entry) = portals.get(target_name).cloned() {
            let mut current = entry;
            for _ in 0..4 {
                if let Some(ref next_name) = current.target {
                    if let Some(next_portal) = portals.get(next_name).cloned() {
                        current = next_portal;
                        continue;
                    }
                    // Target refers to a world name instead of another portal.
                    drop(portals);
                    return self.resolve_world_destination(next_name);
                }
                break;
            }
            return Some(Destination {
                world: current.world,
                x: current.x,
                y: current.y,
                z: current.z,
                yaw: current.yaw,
                pitch: current.pitch,
                label: current.name,
            });
        }
        drop(portals);

        // 2. Fallback to world name.
        self.resolve_world_destination(target_name)
    }

    /// Resolves a world name to its spawn [`Destination`].
    #[must_use]
    pub fn resolve_world_destination(&self, world_name: &str) -> Option<Destination> {
        let (canonical, cfg) = self.get_world_config(world_name)?;
        let loc = cfg
            .spawn
            .unwrap_or_else(|| SavedLocation::new(Some(canonical.clone()), 0.5, 64.0, 0.5, 0.0, 0.0));
        Some(Destination {
            world: canonical.clone(),
            x: loc.x,
            y: loc.y,
            z: loc.z,
            yaw: loc.yaw,
            pitch: loc.pitch,
            label: canonical,
        })
    }

    /// Returns a snapshot of all worlds for deterministic rendering/export.
    #[must_use]
    pub fn worlds_snapshot(&self) -> BTreeMap<String, WorldConfig> {
        self.worlds.read().worlds.clone()
    }

    /// Returns a snapshot of all portals sorted by name.
    #[must_use]
    pub fn portals_snapshot(&self) -> Vec<PortalEntry> {
        self.portals.read().all().into_iter().cloned().collect()
    }
}

/// Derives the canonical MyWorlds world name from Soulshale's `folder`, `dimension`, and `is_extra`.
#[must_use]
pub fn derive_canonical_world_name(folder: &str, dimension: &str, is_extra: bool) -> String {
    let clean_folder = folder.trim();
    let clean_dim = dimension.trim();
    if is_extra {
        if !clean_folder.is_empty() {
            return clean_folder.to_owned();
        }
        return clean_dim
            .strip_prefix("minecraft:")
            .unwrap_or(clean_dim)
            .to_owned();
    }
    let base = if clean_folder.is_empty() {
        "world"
    } else {
        clean_folder
    };
    match clean_dim {
        "minecraft:the_nether" if !base.ends_with("_nether") => format!("{base}_nether"),
        "minecraft:the_end" if !base.ends_with("_the_end") => format!("{base}_the_end"),
        _ => base.to_owned(),
    }
}

/// Formats a Soulshale ABI [`Uuid`] into standard lowercase hyphenated UUID string.
#[must_use]
pub fn format_uuid(u: Uuid) -> String {
    uuid::Uuid::from_bytes(uuid_to_bytes(u)).to_string()
}

/// Copies a host-borrowed [`soulshale_abi::Str`] into an owned Rust `String`.
#[must_use]
pub fn read_abi_str(s: soulshale_abi::Str) -> String {
    if s.len == 0 || s.ptr.is_null() {
        return String::new();
    }
    // SAFETY: Caller only invokes this with a host-lent `Str` valid for the current callback.
    unsafe { s.to_str() }.unwrap_or_default().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_canonical_names_for_default_and_extra_dimensions() {
        assert_eq!(
            derive_canonical_world_name("world", "minecraft:overworld", false),
            "world"
        );
        assert_eq!(
            derive_canonical_world_name("world", "minecraft:the_nether", false),
            "world_nether"
        );
        assert_eq!(
            derive_canonical_world_name("world", "minecraft:the_end", false),
            "world_the_end"
        );
        assert_eq!(
            derive_canonical_world_name("world_nether", "minecraft:the_nether", false),
            "world_nether"
        );
        assert_eq!(
            derive_canonical_world_name("test_ice", "minecraft:test_ice", true),
            "test_ice"
        );
    }

    #[test]
    fn last_position_and_portal_destination_round_trip() {
        let dir = std::env::temp_dir().join(format!("worldmgr_state_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let state = WorldState::load_from_exact_dir(&dir);

        state
            .worlds
            .write()
            .worlds
            .insert("spawn_world".to_owned(), WorldConfig {
                spawn: Some(SavedLocation::new(None, 100.5, 70.0, -50.5, 90.0, 0.0)),
                ..WorldConfig::default()
            });
        state.portals.write().insert(PortalEntry::new(
            "gate_a",
            "world",
            1.0,
            64.0,
            2.0,
            0.0,
            0.0,
            Some("spawn_world".to_owned()),
        ));

        let dest = state.resolve_destination("gate_a").expect("resolved dest");
        assert_eq!(dest.world, "spawn_world");
        assert_eq!(dest.x, 100.5);

        let player = Uuid { hi: 1, lo: 2 };
        state.record_last_position(
            player,
            "spawn_world",
            SavedLocation::new(None, 42.0, 65.0, -10.0, 180.0, 5.0),
        );

        let reloaded = WorldState::load_from_exact_dir(&dir);
        let saved = reloaded
            .get_last_position(player, "spawn_world")
            .expect("persisted position");
        assert_eq!(saved.x, 42.0);
        assert_eq!(saved.z, -10.0);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
