//! Custom drop table engine and DropEdit2-compatible JSON/GZIP persistence.
//!
//! Supports:
//! - Direct reading/writing of `data/drops.json` (with DropEdit2's `entityInfoMap` root key)
//! - Direct reading/writing of `data/meta_data.json` (handles `null` cleanly)
//! - Direct reading/writing of `data/blockTracker.json.gz` (anti-exploit placed-block tracker)
//! - Per-entity & per-block drop rules: chance (`0.0..=100.0`), min/max amounts, XP override,
//!  keep-vanilla-drops flag, allow-spawner flag, permission/world conditions, Fortune/Looting scaling.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use parking_lot::RwLock;
use rand::Rng;
use serde::{Deserialize, Serialize};

/// Maximum decompressed JSON bytes allowed when reading `blockTracker.json.gz`.
const MAX_TRACKER_JSON_BYTES: u64 = 64 * 1024 * 1024;
/// Maximum number of tracked block positions retained in memory.
const MAX_TRACKED_BLOCKS: usize = 500_000;

fn atomic_tmp_path(target: &Path) -> std::path::PathBuf {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let fname = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("data");
    target.with_file_name(format!("{fname}.{}.{n}.tmp", std::process::id()))
}

/// Whether a drop table targets a mob entity or a block material.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetKind {
    /// Entity / mob type (e.g. `minecraft:zombie`).
    Mob,
    /// Block material (e.g. `minecraft:diamond_ore`).
    Block,
}

/// Normalizes a Minecraft entity or block identifier to lowercase `namespace:path`.
#[must_use]
pub fn normalize_id(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.contains(':') {
        trimmed
    } else {
        format!("minecraft:{trimmed}")
    }
}

/// Strips the `minecraft:` prefix for compact display in chat/GUI titles.
#[must_use]
pub fn short_id(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

/// A single custom drop item entry inside a [`DropTable`].
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct DropEntry {
    /// Item identifier (e.g. `minecraft:diamond`).
    pub item_id: String,
    /// Drop chance percentage in `0.0..=100.0`.
    pub chance: f64,
    /// Minimum stack count dropped on success.
    pub min_amount: u32,
    /// Maximum stack count dropped on success.
    pub max_amount: u32,
    /// Apply Looting (mobs) or Fortune (blocks) scaling when enabled in `config.yml`.
    pub scale_with_enchant: bool,
    /// Optional permission required on the player (killer/breaker).
    pub permission: Option<String>,
    /// Optional world allowlist (empty = all worlds).
    pub worlds: Vec<String>,
}

impl Default for DropEntry {
    fn default() -> Self {
        Self {
            item_id: "minecraft:stone".to_owned(),
            chance: 100.0,
            min_amount: 1,
            max_amount: 1,
            scale_with_enchant: true,
            permission: None,
            worlds: Vec::new(),
        }
    }
}

impl DropEntry {
    /// Creates a simple drop entry with clamped chance (`0.0..=100.0`) and normalized item id.
    #[must_use]
    pub fn new(item_id: &str, chance: f64, min_amount: u32, max_amount: u32) -> Self {
        let min = min_amount.max(1);
        let max = max_amount.max(min);
        Self {
            item_id: normalize_id(item_id),
            chance: chance.clamp(0.0, 100.0),
            min_amount: min,
            max_amount: max,
            scale_with_enchant: true,
            permission: None,
            worlds: Vec::new(),
        }
    }
}

/// Drop table configuration for a single mob or block type.
///
/// Mirrors DropEdit2's per-entity JSON object while keeping extended fields optional so existing
/// `drops.json` files load seamlessly.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct DropTable {
    /// Target kind (`mob` or `block`).
    #[serde(rename = "targetKind")]
    pub target_kind: TargetKind,
    /// Keep vanilla drops in addition to custom drops (`true` by default in DropEdit2).
    #[serde(rename = "vanillaDrops")]
    pub vanilla_drops: bool,
    /// XP override (`-1` uses vanilla experience).
    #[serde(rename = "xp")]
    pub xp_override: i32,
    /// Allow custom drops for mobs spawned from monster spawners.
    #[serde(rename = "spawnerDrops")]
    pub spawner_drops: bool,
    /// Use precise percentage mode instead of classic slot-weight mode.
    #[serde(rename = "preciseMode")]
    pub precise_mode: bool,
    /// Optional permission required to trigger this entire drop table.
    pub permission: Option<String>,
    /// Optional world allowlist for this entire drop table (empty = all worlds).
    pub worlds: Vec<String>,
    /// Configured custom drop entries.
    pub drops: Vec<DropEntry>,
}

impl Default for DropTable {
    fn default() -> Self {
        Self {
            target_kind: TargetKind::Mob,
            vanilla_drops: true,
            xp_override: -1,
            spawner_drops: true,
            precise_mode: false,
            permission: None,
            worlds: Vec::new(),
            drops: Vec::new(),
        }
    }
}

impl DropTable {
    /// Creates an empty mob drop table.
    #[must_use]
    pub fn mob() -> Self {
        Self {
            target_kind: TargetKind::Mob,
            ..Self::default()
        }
    }

    /// Creates an empty block drop table.
    #[must_use]
    pub fn block() -> Self {
        Self {
            target_kind: TargetKind::Block,
            ..Self::default()
        }
    }

    /// Sum of all configured entry chances.
    #[must_use]
    pub fn total_chance(&self) -> f64 {
        self.drops.iter().map(|d| d.chance.clamp(0.0, 100.0)).sum()
    }
}

/// On-disk JSON structure matching DropEdit2's `data/drops.json`.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct DropsFile {
    /// Map of normalized entity or block id to its [`DropTable`].
    #[serde(rename = "entityInfoMap")]
    pub entity_info_map: BTreeMap<String, DropTable>,
}

impl DropsFile {
    /// Reads `data/drops.json`, returning an empty structure if missing.
    pub fn load(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed == "null" {
            return Ok(Self::default());
        }
        let mut parsed: Self =
            serde_json::from_str(trimmed).map_err(|e| format!("parse {}: {e}", path.display()))?;
        // Normalize keys on load.
        let mut normalized = BTreeMap::new();
        for (k, v) in std::mem::take(&mut parsed.entity_info_map) {
            normalized.insert(normalize_id(&k), v);
        }
        parsed.entity_info_map = normalized;
        Ok(parsed)
    }

    /// Atomically writes `data/drops.json` (creating parent dirs as needed).
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("serialize {}: {e}", path.display()))?;
        let tmp = atomic_tmp_path(path);
        fs::write(&tmp, json).map_err(|e| format!("write {}: {e}", tmp.display()))?;
        fs::rename(&tmp, path).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("rename {}: {e}", path.display())
        })?;
        Ok(())
    }
}

/// Optional DropEdit2 `data/meta_data.json` contents (often `null` on disk).
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct MetaDataFile(pub Option<serde_json::Value>);

impl MetaDataFile {
    /// Reads `data/meta_data.json`, tolerating `null` or missing files.
    pub fn load(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            return Ok(Self(None));
        }
        let raw = fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed == "null" {
            return Ok(Self(None));
        }
        let val: serde_json::Value =
            serde_json::from_str(trimmed).map_err(|e| format!("parse {}: {e}", path.display()))?;
        Ok(Self(Some(val)))
    }

    /// Saves `data/meta_data.json`.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        }
        let json = match &self.0 {
            Some(v) => serde_json::to_string_pretty(v)
                .map_err(|e| format!("serialize {}: {e}", path.display()))?,
            None => "null".to_owned(),
        };
        let tmp = atomic_tmp_path(path);
        fs::write(&tmp, json).map_err(|e| format!("write {}: {e}", tmp.display()))?;
        fs::rename(&tmp, path).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("rename {}: {e}", path.display())
        })
    }
}

/// On-disk JSON structure matching DropEdit2's `data/blockTracker.json.gz`.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
struct BlockTrackerFile {
    #[serde(rename = "blockTracker")]
    block_tracker: BlockTrackerInner,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
struct BlockTrackerInner {
    #[serde(rename = "blockLocation")]
    block_location: HashMap<String, Vec<String>>,
}

/// Position key inside a world for the placed-block anti-exploit tracker.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TrackedPos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl TrackedPos {
    /// Serializes a coordinate in DropEdit2's `x:y:z` format.
    #[must_use]
    pub fn to_key(self) -> String {
        format!("{}:{}:{}", self.x, self.y, self.z)
    }

    /// Parses a coordinate from `x:y:z` (or `x,y,z`) format.
    #[must_use]
    pub fn from_key(s: &str) -> Option<Self> {
        let sep = if s.contains(':') { ':' } else { ',' };
        let mut parts = s.split(sep);
        let x = parts.next()?.trim().parse().ok()?;
        let y = parts.next()?.trim().parse().ok()?;
        let z = parts.next()?.trim().parse().ok()?;
        Some(Self { x, y, z })
    }
}

/// Anti-exploit tracker remembering player-placed blocks so Silk/re-place cannot farm custom drops.
#[derive(Debug, Default)]
pub struct PlacedBlockTracker {
    blocks: RwLock<HashMap<String, HashSet<TrackedPos>>>,
}

impl PlacedBlockTracker {
    /// Creates an empty tracker.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a block placed by a player (bounded to avoid OOM).
    pub fn mark_placed(&self, world: &str, pos: TrackedPos) {
        let mut guard = self.blocks.write();
        let total: usize = guard.values().map(HashSet::len).sum();
        if total >= MAX_TRACKED_BLOCKS {
            return;
        }
        guard
            .entry(world.to_owned())
            .or_default()
            .insert(pos);
    }

    /// Removes and returns `true` if the broken block had been placed by a player.
    pub fn consume_if_placed(&self, world: &str, pos: TrackedPos) -> bool {
        let mut guard = self.blocks.write();
        if let Some(set) = guard.get_mut(world) {
            let removed = set.remove(&pos);
            if set.is_empty() {
                guard.remove(world);
            }
            return removed;
        }
        false
    }

    /// Checks whether a block is currently marked as player-placed without removing it.
    #[must_use]
    pub fn is_placed(&self, world: &str, pos: TrackedPos) -> bool {
        self.blocks
            .read()
            .get(world)
            .is_some_and(|set| set.contains(&pos))
    }

    /// Total number of tracked player-placed block positions across all worlds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.blocks.read().values().map(HashSet::len).sum()
    }

    /// Returns `true` when no blocks are tracked.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Loads tracked blocks from DropEdit2's `blockTracker.json.gz`.
    pub fn load_gzip(&self, path: &Path) -> Result<usize, String> {
        if !path.exists() {
            return Ok(0);
        }
        let file = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
        let decoder = GzDecoder::new(file);
        let mut json = String::new();
        decoder
            .take(MAX_TRACKER_JSON_BYTES + 1)
            .read_to_string(&mut json)
            .map_err(|e| format!("decompress {}: {e}", path.display()))?;
        if (json.len() as u64) > MAX_TRACKER_JSON_BYTES {
            return Err(format!(
                "decompressed {} exceeds safety limit ({MAX_TRACKER_JSON_BYTES} bytes)",
                path.display()
            ));
        }
        let trimmed = json.trim();
        if trimmed.is_empty() || trimmed == "null" {
            return Ok(0);
        }
        let parsed: BlockTrackerFile =
            serde_json::from_str(trimmed).map_err(|e| format!("parse {}: {e}", path.display()))?;
        let mut guard = self.blocks.write();
        guard.clear();
        let mut count = 0usize;
        for (world, coords) in parsed.block_tracker.block_location {
            let set = guard.entry(world).or_default();
            for c in coords {
                if let Some(pos) = TrackedPos::from_key(&c) {
                    set.insert(pos);
                    count += 1;
                }
            }
        }
        Ok(count)
    }

    /// Saves tracked blocks to DropEdit2's `blockTracker.json.gz`.
    pub fn save_gzip(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        }
        let mut map = HashMap::new();
        for (world, set) in self.blocks.read().iter() {
            if !set.is_empty() {
                let mut coords: Vec<String> = set.iter().copied().map(TrackedPos::to_key).collect();
                coords.sort();
                map.insert(world.clone(), coords);
            }
        }
        let payload = BlockTrackerFile {
            block_tracker: BlockTrackerInner {
                block_location: map,
            },
        };
        let json = serde_json::to_string_pretty(&payload)
            .map_err(|e| format!("serialize {}: {e}", path.display()))?;
        let tmp = atomic_tmp_path(path);
        {
            let file = File::create(&tmp).map_err(|e| format!("create {}: {e}", tmp.display()))?;
            let mut encoder = GzEncoder::new(file, Compression::fast());
            encoder
                .write_all(json.as_bytes())
                .map_err(|e| format!("compress {}: {e}", tmp.display()))?;
            encoder
                .finish()
                .map_err(|e| format!("finish gzip {}: {e}", tmp.display()))?;
        }
        fs::rename(&tmp, path).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("rename {}: {e}", path.display())
        })?;
        Ok(())
    }
}

/// Context passed when rolling a [`DropTable`].
#[derive(Clone)]
pub struct RollContext<'a> {
    /// World folder name (e.g. `"world"`).
    pub world: &'a str,
    /// Looting (for mobs) or Fortune (for blocks) enchantment level.
    pub enchant_level: u32,
    /// Whether enchant scaling is globally enabled in `config.yml`.
    pub allow_enchant_scaling: bool,
    /// Whether the kill/break was triggered by a player.
    pub by_player: bool,
    /// Whether the mob originated from a monster spawner.
    pub from_spawner: bool,
    /// Global `allow-custom-drops-only-for-players` config flag.
    pub custom_only_for_players: bool,
    /// Permission checker callback (returns `true` if player has permission).
    pub has_permission: &'a dyn Fn(&str) -> bool,
}

impl std::fmt::Debug for RollContext<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RollContext")
            .field("world", &self.world)
            .field("enchant_level", &self.enchant_level)
            .field("allow_enchant_scaling", &self.allow_enchant_scaling)
            .field("by_player", &self.by_player)
            .field("from_spawner", &self.from_spawner)
            .field("custom_only_for_players", &self.custom_only_for_players)
            .finish_non_exhaustive()
    }
}

/// A single rolled item stack result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RolledItem {
    /// Normalized item ID.
    pub item_id: String,
    /// Final amount (after enchantment scaling).
    pub amount: u32,
}

/// Result of rolling a [`DropTable`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RollResult {
    /// Whether vanilla drops should be preserved.
    pub keep_vanilla: bool,
    /// Custom XP override (`-1` keeps vanilla XP).
    pub xp_override: i32,
    /// Rolled custom items.
    pub items: Vec<RolledItem>,
}

/// Rolls `table` using `ctx` and caller-supplied RNG.
#[must_use]
pub fn roll_table<R: Rng + ?Sized>(
    table: &DropTable,
    ctx: &RollContext<'_>,
    rng: &mut R,
) -> RollResult {
    let mut out = RollResult {
        keep_vanilla: table.vanilla_drops,
        xp_override: table.xp_override,
        items: Vec::new(),
    };

    if ctx.custom_only_for_players && !ctx.by_player {
        return out;
    }
    if ctx.from_spawner && !table.spawner_drops {
        return out;
    }
    if !world_allowed(&table.worlds, ctx.world) {
        return out;
    }
    if let Some(ref perm) = table.permission
        && !perm.trim().is_empty()
        && !(ctx.has_permission)(perm.trim())
    {
        return out;
    }

    for entry in &table.drops {
        if !world_allowed(&entry.worlds, ctx.world) {
            continue;
        }
        if let Some(ref perm) = entry.permission
            && !perm.trim().is_empty()
            && !(ctx.has_permission)(perm.trim())
        {
            continue;
        }
        if !entry.chance.is_finite() {
            continue;
        }
        let chance = entry.chance.clamp(0.0, 100.0);
        if chance <= 0.0 {
            continue;
        }
        let roll: f64 = rng.random_range(0.0..100.0);
        if roll >= chance {
            continue;
        }
        let min = entry.min_amount.max(1);
        let max = entry.max_amount.max(min);
        let base_amount = if min == max {
            min
        } else {
            rng.random_range(min..=max)
        };
        let bonus = if ctx.allow_enchant_scaling && entry.scale_with_enchant && ctx.enchant_level > 0
        {
            rng.random_range(0..=ctx.enchant_level)
        } else {
            0
        };
        out.items.push(RolledItem {
            item_id: normalize_id(&entry.item_id),
            amount: base_amount.saturating_add(bonus),
        });
    }

    out
}

fn world_allowed(allowed: &[String], current: &str) -> bool {
    if allowed.is_empty() {
        return true;
    }
    allowed.iter().any(|w| w.eq_ignore_ascii_case(current))
}

/// Thread-safe in-memory registry of all configured drop tables.
#[derive(Debug, Default)]
pub struct DropRegistry {
    tables: RwLock<BTreeMap<String, DropTable>>,
    meta: RwLock<MetaDataFile>,
}

impl DropRegistry {
    /// Creates an empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Loads `drops.json` and `meta_data.json` from `data_dir`.
    pub fn load_from_dir(&self, data_dir: &Path) -> Result<usize, String> {
        let drops = DropsFile::load(&data_dir.join("drops.json"))?;
        let meta = MetaDataFile::load(&data_dir.join("meta_data.json"))?;
        let count = drops.entity_info_map.len();
        *self.tables.write() = drops.entity_info_map;
        *self.meta.write() = meta;
        Ok(count)
    }

    /// Persists `drops.json` and `meta_data.json` to `data_dir`.
    pub fn save_to_dir(&self, data_dir: &Path) -> Result<(), String> {
        let snapshot = DropsFile {
            entity_info_map: self.tables.read().clone(),
        };
        snapshot.save(&data_dir.join("drops.json"))?;
        self.meta.read().save(&data_dir.join("meta_data.json"))?;
        Ok(())
    }

    /// Returns a cloned [`DropTable`] for `id` (if configured).
    #[must_use]
    pub fn get(&self, id: &str) -> Option<DropTable> {
        let key = normalize_id(id);
        self.tables.read().get(&key).cloned()
    }

    /// Inserts or inspired by the drop table for `id`.
    pub fn set(&self, id: &str, table: DropTable) {
        self.tables.write().insert(normalize_id(id), table);
    }

    /// Removes the drop table for `id`, returning the previous table if present.
    pub fn remove(&self, id: &str) -> Option<DropTable> {
        self.tables.write().remove(&normalize_id(id))
    }

    /// Ensures a table exists for `id` and mutates it via `f`.
    pub fn edit_or_create<R>(
        &self,
        id: &str,
        kind: TargetKind,
        f: impl FnOnce(&mut DropTable) -> R,
    ) -> R {
        let key = normalize_id(id);
        let mut guard = self.tables.write();
        let entry = guard.entry(key).or_insert_with(|| match kind {
            TargetKind::Mob => DropTable::mob(),
            TargetKind::Block => DropTable::block(),
        });
        f(entry)
    }

    /// Lists all configured `(id, table)` pairs sorted by ID.
    #[must_use]
    pub fn list(&self) -> Vec<(String, DropTable)> {
        self.tables
            .read()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// Total number of configured drop tables.
    #[must_use]
    pub fn len(&self) -> usize {
        self.tables.read().len()
    }

    /// Returns `true` when no drop tables are configured.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
