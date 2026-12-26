//! Native Soulshale `minecraft:text_display` Holograms manager (`CMI/Saves/Holograms.yml`).
//!
//! Zero `packetevents` dependency: spawns and refreshes real world `minecraft:text_display`
//! entities via `WorldMut::spawn` / `EntityMut::merge_nbt` / `EntityMut::remove`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_yaml::Value;
use soulshale_plugin::abi::{Uuid, Vec3};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Key, Owner, World, scheduler, services};

use crate::error::AdminResult;
use crate::model::CmiLocation;

/// Persisted CMI hologram definition (`Saves/Holograms.yml`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HologramDef {
    /// Hologram name (case-preserved).
    pub name: String,
    /// Anchor location (`world:x:y:z:pitch:yaw`).
    pub location: CmiLocation,
    /// Ordered text lines (top to bottom).
    pub lines: Vec<String>,
    /// Line spacing in blocks (default `0.25`).
    pub spacing: f64,
    /// Update interval in seconds (default `2.0`).
    pub update_interval_secs: f64,
    /// Billboard mode (`center`, `fixed`, `vertical`, `horizontal`).
    pub billboard: String,
}

impl HologramDef {
    /// Creates a new hologram with sensible CMI defaults.
    #[must_use]
    pub fn new(name: impl Into<String>, location: CmiLocation, lines: Vec<String>) -> Self {
        Self {
            name: name.into(),
            location,
            lines,
            spacing: 0.25,
            update_interval_secs: 2.0,
            billboard: "center".to_owned(),
        }
    }
}

/// Runtime manager owning hologram definitions and live `minecraft:text_display` entity UUIDs.
#[derive(Debug)]
pub struct HologramManager {
    file_path: PathBuf,
    defs: RwLock<BTreeMap<String, HologramDef>>,
    /// Active spawned `text_display` entity UUID per lowercase hologram name.
    spawned: RwLock<BTreeMap<String, (String, Uuid)>>,
}

impl HologramManager {
    /// Loads holograms from `source_dir/Saves/Holograms.yml`.
    #[must_use]
    pub fn load(source_dir: &Path) -> Self {
        let file_path = source_dir.join("Saves").join("Holograms.yml");
        let defs = load_holograms_yaml(&file_path);
        Self {
            file_path,
            defs: RwLock::new(defs),
            spawned: RwLock::new(BTreeMap::new()),
        }
    }

    /// Reloads definitions from disk and returns count loaded.
    pub fn reload(&self) -> usize {
        self.despawn_all();
        let loaded = load_holograms_yaml(&self.file_path);
        let n = loaded.len();
        *self.defs.write() = loaded;
        self.spawn_all();
        n
    }

    /// Lists all hologram definitions.
    #[must_use]
    pub fn list(&self) -> Vec<HologramDef> {
        self.defs.read().values().cloned().collect()
    }

    /// Gets a single hologram by name (case-insensitive).
    #[must_use]
    pub fn get(&self, name: &str) -> Option<HologramDef> {
        self.defs.read().get(&name.to_ascii_lowercase()).cloned()
    }

    /// Creates or replaces a hologram, saves YAML, and spawns its `text_display`.
    pub fn create(&self, def: HologramDef) -> AdminResult<()> {
        let key = def.name.to_ascii_lowercase();
        self.despawn_one(&key);
        self.defs.write().insert(key.clone(), def.clone());
        self.save_yaml()?;
        self.spawn_one(&def);
        Ok(())
    }

    /// Deletes a hologram by name (case-insensitive).
    pub fn delete(&self, name: &str) -> AdminResult<bool> {
        let key = name.to_ascii_lowercase();
        self.despawn_one(&key);
        let removed = self.defs.write().remove(&key).is_some();
        if removed {
            self.save_yaml()?;
        }
        Ok(removed)
    }

    /// Moves an existing hologram to `loc`.
    pub fn move_to(&self, name: &str, loc: CmiLocation) -> AdminResult<bool> {
        let key = name.to_ascii_lowercase();
        let updated = {
            let mut defs = self.defs.write();
            let Some(h) = defs.get_mut(&key) else {
                return Ok(false);
            };
            h.location = loc;
            h.clone()
        };
        self.save_yaml()?;
        self.despawn_one(&key);
        self.spawn_one(&updated);
        Ok(true)
    }

    /// Appends a line to an existing hologram.
    pub fn add_line(&self, name: &str, text: String) -> AdminResult<Option<usize>> {
        let key = name.to_ascii_lowercase();
        let (updated, len) = {
            let mut defs = self.defs.write();
            let Some(h) = defs.get_mut(&key) else {
                return Ok(None);
            };
            h.lines.push(text);
            (h.clone(), h.lines.len())
        };
        self.save_yaml()?;
        self.refresh_one(&updated);
        Ok(Some(len))
    }

    /// Replaces a 1-based line index on an existing hologram.
    pub fn set_line(&self, name: &str, one_based_idx: usize, text: String) -> AdminResult<bool> {
        if one_based_idx == 0 {
            return Ok(false);
        }
        let key = name.to_ascii_lowercase();
        let updated = {
            let mut defs = self.defs.write();
            let Some(h) = defs.get_mut(&key) else {
                return Ok(false);
            };
            let idx = one_based_idx - 1;
            if idx >= h.lines.len() {
                return Ok(false);
            }
            h.lines[idx] = text;
            h.clone()
        };
        self.save_yaml()?;
        self.refresh_one(&updated);
        Ok(true)
    }

    /// Removes a 1-based line index from an existing hologram.
    pub fn del_line(&self, name: &str, one_based_idx: usize) -> AdminResult<bool> {
        if one_based_idx == 0 {
            return Ok(false);
        }
        let key = name.to_ascii_lowercase();
        let updated = {
            let mut defs = self.defs.write();
            let Some(h) = defs.get_mut(&key) else {
                return Ok(false);
            };
            let idx = one_based_idx - 1;
            if idx >= h.lines.len() {
                return Ok(false);
            }
            h.lines.remove(idx);
            h.clone()
        };
        self.save_yaml()?;
        self.refresh_one(&updated);
        Ok(true)
    }

    /// Persists all holograms to `Saves/Holograms.yml` in CMI-compatible YAML format.
    pub fn save_yaml(&self) -> AdminResult<()> {
        let defs = self.defs.read();
        save_holograms_yaml(&self.file_path, &defs)
    }

    /// Spawns `minecraft:text_display` entities for all loaded holograms.
    pub fn spawn_all(&self) {
        let list = self.list();
        for def in list {
            self.spawn_one(&def);
        }
    }

    /// Refreshes rendered placeholder text on all active holograms.
    pub fn refresh_all(&self) {
        let list = self.list();
        for def in list {
            self.refresh_one(&def);
        }
    }

    /// Despawns all managed `text_display` entities (called on disable/reload).
    pub fn despawn_all(&self) {
        let entries: Vec<(String, Uuid)> = {
            let mut guard = self.spawned.write();
            let list = guard.values().cloned().collect();
            guard.clear();
            list
        };
        for (world_name, uuid) in entries {
            if let Ok(world) = World::find(&world_name) {
                let _ = scheduler::run_on(Owner::World(world.0), 0, move |ctx| {
                    let _ = ctx.entity(uuid).remove();
                    Ok(())
                });
            }
        }
    }

    fn despawn_one(&self, key: &str) {
        if let Some((world_name, uuid)) = self.spawned.write().remove(key)
            && let Ok(world) = World::find(&world_name)
        {
            let _ = scheduler::run_on(Owner::World(world.0), 0, move |ctx| {
                let _ = ctx.entity(uuid).remove();
                Ok(())
            });
        }
    }

    fn spawn_one(&self, def: &HologramDef) {
        let Ok(world) = World::find(&def.location.world) else {
            return;
        };
        let Ok(kind) = Key::of("minecraft:text_display") else {
            return;
        };
        let pos = Vec3 {
            x: def.location.x,
            y: def.location.y,
            z: def.location.z,
        };
        let snbt = build_text_display_snbt(&def.lines, &def.billboard);
        let key = def.name.to_ascii_lowercase();
        let wname = def.location.world.clone();
        let spawned_ref = self.spawned.read().get(&key).cloned();
        if spawned_ref.is_some() {
            self.refresh_one(def);
            return;
        }
        // Schedule spawn on world owner and store spawned UUID via callback?
        // Since we cannot pass `&self` into `'static`, we schedule spawn directly;
        // for tracking we pre-generate a deterministic/fresh entity via WorldMut::spawn
        // inside a helper when called through `Arc<HologramManager>` in `spawn_all_arc`.
        let _ = scheduler::run_on(Owner::World(world.0), 0, move |ctx| {
            let _ = ctx.world(world.0).spawn(kind, pos, 0.0, 0.0, &snbt);
            Ok(())
        });
        let _ = (key, wname);
    }

    /// Spawns all holograms tracking their entity UUIDs inside `self.spawned` (preferred).
    pub fn spawn_all_tracked(self: &std::sync::Arc<Self>) {
        for def in self.list() {
            self.spawn_one_tracked(&def);
        }
    }

    /// Spawns a single hologram and records its `text_display` entity UUID for refresh/cleanup.
    pub fn spawn_one_tracked(self: &std::sync::Arc<Self>, def: &HologramDef) {
        let Ok(world) = World::find(&def.location.world) else {
            return;
        };
        let Ok(kind) = Key::of("minecraft:text_display") else {
            return;
        };
        let key = def.name.to_ascii_lowercase();
        self.despawn_one(&key);

        let pos = Vec3 {
            x: def.location.x,
            y: def.location.y,
            z: def.location.z,
        };
        let snbt = build_text_display_snbt(&def.lines, &def.billboard);
        let wname = def.location.world.clone();
        let mgr = std::sync::Arc::clone(self);
        let _ = scheduler::run_on(Owner::World(world.0), 0, move |ctx| {
            if let Ok(uuid) = ctx.world(world.0).spawn(kind, pos, 0.0, 0.0, &snbt) {
                mgr.spawned.write().insert(key, (wname, uuid));
            }
            Ok(())
        });
    }

    fn refresh_one(&self, def: &HologramDef) {
        let key = def.name.to_ascii_lowercase();
        let Some((world_name, uuid)) = self.spawned.read().get(&key).cloned() else {
            return;
        };
        let Ok(world) = World::find(&world_name) else {
            return;
        };
        let snbt = build_text_display_snbt(&def.lines, &def.billboard);
        let _ = scheduler::run_on(Owner::World(world.0), 0, move |ctx| {
            let _ = ctx.entity(uuid).merge_nbt(&snbt);
            Ok(())
        });
    }
}

/// Builds SNBT for a native `minecraft:text_display` hologram entity.
#[must_use]
pub fn build_text_display_snbt(lines: &[String], billboard: &str) -> String {
    let resolved: Vec<String> = lines
        .iter()
        .map(|line| {
            services::resolve_placeholders(None, line).unwrap_or_else(|_| line.clone())
        })
        .collect();
    let joined = resolved.join("\n");
    let text_comp = Text::legacy(&joined);
    let escaped_json = text_comp
        .as_str()
        .replace('\\', "\\\\")
        .replace('\'', "\\'");
    let bb = match billboard.to_ascii_lowercase().as_str() {
        "fixed" | "vertical" | "horizontal" | "center" => billboard.to_ascii_lowercase(),
        _ => "center".to_owned(),
    };
    format!(
        "{{billboard:\"{bb}\",shadow:1b,see_through:0b,line_width:320,text:'{escaped_json}'}}"
    )
}

/// Loads hologram definitions from a CMI `Saves/Holograms.yml` file.
#[must_use]
pub fn load_holograms_yaml(path: &Path) -> BTreeMap<String, HologramDef> {
    let mut map = BTreeMap::new();
    let Ok(raw) = std::fs::read_to_string(path) else {
        return map;
    };
    if raw.trim().is_empty() {
        return map;
    }
    let Ok(Value::Mapping(root)) = serde_yaml::from_str::<Value>(&raw) else {
        return map;
    };
    for (k, v) in root {
        let Some(name) = k.as_str() else {
            continue;
        };
        let Some(m) = v.as_mapping() else {
            continue;
        };
        let Some(loc_str) = m
            .get(Value::String("Loc".to_owned()))
            .or_else(|| m.get(Value::String("Location".to_owned())))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let Some(location) = CmiLocation::parse(loc_str) else {
            continue;
        };
        let lines = m
            .get(Value::String("Lines".to_owned()))
            .and_then(Value::as_sequence)
            .map(|seq| {
                seq.iter()
                    .filter_map(Value::as_str)
                    .map(ToOwned::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let spacing = m
            .get(Value::String("Spacing".to_owned()))
            .and_then(Value::as_f64)
            .unwrap_or(0.25);
        let update_interval_secs = m
            .get(Value::String("Interval".to_owned()))
            .and_then(Value::as_f64)
            .unwrap_or(2.0);
        let billboard = m
            .get(Value::String("Billboard".to_owned()))
            .and_then(Value::as_str)
            .unwrap_or("center")
            .to_owned();
        map.insert(
            name.to_ascii_lowercase(),
            HologramDef {
                name: name.to_owned(),
                location,
                lines,
                spacing,
                update_interval_secs,
                billboard,
            },
        );
    }
    map
}

/// Saves hologram definitions to a CMI-compatible `Saves/Holograms.yml` file.
pub fn save_holograms_yaml(path: &Path, defs: &BTreeMap<String, HologramDef>) -> AdminResult<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut root = serde_yaml::Mapping::new();
    for h in defs.values() {
        let mut entry = serde_yaml::Mapping::new();
        entry.insert(
            Value::String("Loc".to_owned()),
            Value::String(h.location.format_cmi()),
        );
        entry.insert(
            Value::String("Interval".to_owned()),
            Value::Number(serde_yaml::Number::from(h.update_interval_secs)),
        );
        entry.insert(
            Value::String("Spacing".to_owned()),
            Value::Number(serde_yaml::Number::from(h.spacing)),
        );
        entry.insert(
            Value::String("Billboard".to_owned()),
            Value::String(h.billboard.clone()),
        );
        entry.insert(
            Value::String("Lines".to_owned()),
            Value::Sequence(h.lines.iter().cloned().map(Value::String).collect()),
        );
        root.insert(Value::String(h.name.clone()), Value::Mapping(entry));
    }
    let yaml = serde_yaml::to_string(&Value::Mapping(root))?;
    std::fs::write(path, yaml)?;
    Ok(())
}
