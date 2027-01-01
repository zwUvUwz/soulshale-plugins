//! 2D top-down terrain tile rendering and bounded RAM + SQLite WAL caching using Soulshale
//! `chunks::read`, `blocks::heights`, and `soulshale_plugin::map_colors`.
//!
//! Each tile represents one `16×16` Minecraft chunk with vanilla-style north-south elevation
//! shading. Tiles are stored in a bounded RAM cache (evicting oldest entries once
//! `max_ram_tiles` is exceeded) backed by [`crate::storage::TileStore`] with DEFLATE compression
//! and 64-bit content-hash deduplication to prevent disk/DB bloat.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use dashmap::DashMap;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use soulshale_plugin::chunk::{ChunkRead, ChunkSections};
use soulshale_plugin::prelude::*;
use soulshale_plugin::raw;

use crate::storage::{TileStorageStats, TileStore};

/// Dimensions of a chunk tile (16×16 columns).
pub const TILE_SIZE: usize = 16;
/// Number of columns per tile.
pub const TILE_PIXELS: usize = TILE_SIZE * TILE_SIZE;
/// Raw RGBA byte length of a single tile (`16 × 16 × 4`).
pub const TILE_RGBA_LEN: usize = TILE_PIXELS * 4;
/// Upper bound on chunk coords returned by `/tiles/index.json` without viewport bounds.
pub const DEFAULT_INDEX_LIMIT: usize = 2048;

/// Cached 2D top-down terrain tile for one `(map_id, cx, cz)` chunk.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerrainTile {
    pub cx: i32,
    pub cz: i32,
    /// Height (`getHighestBlockYAt`) of each column (`index = z * 16 + x`).
    pub heights: Vec<i32>,
    /// Shaded RGB color (`0xRRGGBB`) of each column (`index = z * 16 + x`).
    pub rgb: Vec<u32>,
    /// Cached epoch milliseconds when this tile was rendered.
    pub rendered_ms: i64,
}

impl TerrainTile {
    /// Converts RGB columns to raw RGBA bytes (`1024` bytes) suitable for `ImageData` / `.bin`.
    #[must_use]
    pub fn to_rgba_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(TILE_RGBA_LEN);
        for &c in self.rgb.iter().take(TILE_PIXELS) {
            out.push(((c >> 16) & 0xff) as u8);
            out.push(((c >> 8) & 0xff) as u8);
            out.push((c & 0xff) as u8);
            out.push(0xff);
        }
        while out.len() < TILE_RGBA_LEN {
            out.extend_from_slice(&[0, 0, 0, 0]);
        }
        out
    }

    /// Converts RGB columns into CSS hex strings (`"#rrggbb"`).
    #[must_use]
    pub fn to_hex_palette(&self) -> Vec<String> {
        self.rgb.iter().map(|c| format!("#{c:06x}")).collect()
    }
}

#[derive(Debug, Clone)]
struct RamEntry {
    tile: TerrainTile,
    last_access: u64,
}

/// Bounded thread-safe RAM tile cache backed by optional persistent SQLite [`TileStore`].
#[derive(Debug)]
pub struct TileCache {
    /// `(map_id, cx, cz) -> RamEntry`
    tiles: DashMap<(String, i32, i32), RamEntry>,
    /// Monotonic access tick for approximate LRU eviction.
    access_seq: AtomicU64,
    /// Configurable RAM entry cap (prevents unbounded heap growth).
    max_ram_tiles: AtomicUsize,
    /// Optional persistent SQLite WAL tile store.
    store: RwLock<Option<Arc<TileStore>>>,
    /// Server-run block state -> optional base RGB color from `soulshale_plugin::map_colors()`.
    palette: RwLock<Option<Arc<Vec<Option<u32>>>>>,
}

impl Default for TileCache {
    fn default() -> Self {
        Self::new()
    }
}

impl TileCache {
    /// Creates an empty RAM-only tile cache with default cap `2048`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            tiles: DashMap::new(),
            access_seq: AtomicU64::new(1),
            max_ram_tiles: AtomicUsize::new(2048),
            store: RwLock::new(None),
            palette: RwLock::new(None),
        }
    }

    /// Attaches a persistent SQLite [`TileStore`] and updates RAM cache capacity.
    pub fn attach_store(&self, store: Arc<TileStore>, max_ram_tiles: usize) {
        self.max_ram_tiles.store(max_ram_tiles.max(64), Ordering::Relaxed);
        *self.store.write() = Some(store);
        self.evict_if_over_cap();
    }

    /// Updates only the RAM cap (e.g. on config reload).
    pub fn set_max_ram_tiles(&self, max_ram_tiles: usize) {
        self.max_ram_tiles.store(max_ram_tiles.max(64), Ordering::Relaxed);
        self.evict_if_over_cap();
    }

    /// Inserts or inspired by a rendered tile in RAM and persists to SQLite if its hash changed.
    /// Returns `true` if persisted as a new/changed tile.
    pub fn put(&self, map_id: &str, tile: TerrainTile) -> bool {
        let lower = map_id.to_ascii_lowercase();
        let persisted = self
            .store
            .read()
            .as_ref()
            .and_then(|s| s.put_if_changed(&lower, &tile).ok())
            .unwrap_or(true);
        let seq = self.access_seq.fetch_add(1, Ordering::Relaxed);
        self.tiles.insert(
            (lower, tile.cx, tile.cz),
            RamEntry {
                tile,
                last_access: seq,
            },
        );
        self.evict_if_over_cap();
        persisted
    }

    /// Looks up a tile by `(map_id, cx, cz)`, falling back to SQLite and promoting into RAM.
    #[must_use]
    pub fn get(&self, map_id: &str, cx: i32, cz: i32) -> Option<TerrainTile> {
        let key = (map_id.to_ascii_lowercase(), cx, cz);
        if let Some(mut e) = self.tiles.get_mut(&key) {
            e.last_access = self.access_seq.fetch_add(1, Ordering::Relaxed);
            return Some(e.tile.clone());
        }
        let store = self.store.read().clone()?;
        let tile = store.get(&key.0, cx, cz)?;
        let seq = self.access_seq.fetch_add(1, Ordering::Relaxed);
        self.tiles.insert(
            key,
            RamEntry {
                tile: tile.clone(),
                last_access: seq,
            },
        );
        self.evict_if_over_cap();
        Some(tile)
    }

    /// Lists cached `[cx, cz]` coordinates for `map_id` (capped to avoid oversized payloads).
    #[must_use]
    pub fn list_coords(&self, map_id: &str) -> Vec<[i32; 2]> {
        self.list_coords_limited(map_id, DEFAULT_INDEX_LIMIT)
    }

    /// Lists cached `[cx, cz]` coordinates for `map_id` with an explicit cap.
    #[must_use]
    pub fn list_coords_limited(&self, map_id: &str, limit: usize) -> Vec<[i32; 2]> {
        let lower = map_id.to_ascii_lowercase();
        if let Some(store) = self.store.read().clone() {
            let mut coords = store.list_coords(&lower, limit);
            if !coords.is_empty() {
                // Also include any freshly written RAM tiles not yet flushed (if store write failed).
                for e in &self.tiles {
                    if e.key().0 == lower && coords.len() < limit {
                        let c = [e.key().1, e.key().2];
                        if coords.binary_search(&c).is_err() {
                            coords.push(c);
                            coords.sort_unstable();
                        }
                    }
                }
                return coords;
            }
        }
        let mut coords: Vec<[i32; 2]> = self
            .tiles
            .iter()
            .filter(|e| e.key().0 == lower)
            .map(|e| [e.key().1, e.key().2])
            .take(limit)
            .collect();
        coords.sort_unstable();
        coords
    }

    /// Lists cached `[cx, cz]` coordinates inside the requested chunk bounding box.
    #[must_use]
    pub fn list_coords_in_bounds(
        &self,
        map_id: &str,
        min_cx: i32,
        max_cx: i32,
        min_cz: i32,
        max_cz: i32,
        limit: usize,
    ) -> Vec<[i32; 2]> {
        let lower = map_id.to_ascii_lowercase();
        if let Some(store) = self.store.read().clone() {
            let out = store.list_coords_in_bounds(&lower, min_cx, max_cx, min_cz, max_cz, limit);
            if !out.is_empty() {
                return out;
            }
        }
        let mut coords: Vec<[i32; 2]> = self
            .tiles
            .iter()
            .filter(|e| {
                let k = e.key();
                k.0 == lower
                    && k.1 >= min_cx
                    && k.1 <= max_cx
                    && k.2 >= min_cz
                    && k.2 <= max_cz
            })
            .map(|e| [e.key().1, e.key().2])
            .take(limit)
            .collect();
        coords.sort_unstable();
        coords
    }

    /// Total cached tile count currently held in RAM.
    #[must_use]
    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    /// Returns whether RAM cache is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    /// Total tile count for `map_id` (prefers SQLite count when attached).
    #[must_use]
    pub fn len_for_map(&self, map_id: &str) -> usize {
        let lower = map_id.to_ascii_lowercase();
        if let Some(store) = self.store.read().clone() {
            let n = store.count_for_map(&lower) as usize;
            if n > 0 {
                return n;
            }
        }
        self.tiles.iter().filter(|e| e.key().0 == lower).count()
    }

    /// Clears cached tiles for `map_id` (or all maps when `None`) from both RAM and SQLite.
    pub fn clear(&self, map_id: Option<&str>) -> u64 {
        if let Some(id) = map_id {
            let lower = id.to_ascii_lowercase();
            self.tiles.retain(|(m, _, _), _| m != &lower);
        } else {
            self.tiles.clear();
        }
        self.store
            .read()
            .as_ref()
            .and_then(|s| s.purge(map_id).ok())
            .unwrap_or(0)
    }

    /// Prunes expired/excess SQLite tiles and checkpoints WAL.
    pub fn prune_store(&self, max_per_map: usize, ttl_days: u32, now_ms: i64) -> u64 {
        self.store
            .read()
            .as_ref()
            .and_then(|s| s.prune(max_per_map, ttl_days, now_ms).ok())
            .unwrap_or(0)
    }

    /// Returns persistent storage statistics when SQLite is attached.
    #[must_use]
    pub fn storage_stats(&self) -> TileStorageStats {
        self.store
            .read()
            .as_ref()
            .map(|s| s.stats())
            .unwrap_or_default()
    }

    /// Checkpoints SQLite WAL (`TRUNCATE` when shutting down).
    pub fn checkpoint_store(&self, truncate: bool) {
        if let Some(store) = self.store.read().as_ref() {
            store.checkpoint(truncate);
        }
    }

    /// Compacts SQLite region blobs (`wal_checkpoint(TRUNCATE); VACUUM;`).
    pub fn compact_store(&self) -> Result<(), String> {
        if let Some(store) = self.store.read().as_ref() {
            store.compact()?;
        }
        Ok(())
    }

    fn evict_if_over_cap(&self) {
        let cap = self.max_ram_tiles.load(Ordering::Relaxed);
        let cur = self.tiles.len();
        if cur <= cap {
            return;
        }
        let drop_n = cur.saturating_sub(cap) + (cap / 16).max(1);
        let mut ages: Vec<((String, i32, i32), u64)> = self
            .tiles
            .iter()
            .map(|e| (e.key().clone(), e.value().last_access))
            .collect();
        ages.sort_unstable_by_key(|(_, seq)| *seq);
        for (k, _) in ages.into_iter().take(drop_n) {
            self.tiles.remove(&k);
        }
    }

    /// Lazily fetches and caches `soulshale_plugin::map_colors()` for the running server.
    pub fn ensure_palette(&self) -> Option<Arc<Vec<Option<u32>>>> {
        if let Some(existing) = self.palette.read().as_ref() {
            return Some(Arc::clone(existing));
        }
        let colors = soulshale_plugin::map_colors().ok()?;
        let mapped: Vec<Option<u32>> = colors
            .into_iter()
            .map(|opt| opt.map(|c| c.value()))
            .collect();
        let arc = Arc::new(mapped);
        *self.palette.write() = Some(Arc::clone(&arc));
        Some(arc)
    }
}

/// Applies subtle vanilla-style elevation shading to a base `0xRRGGBB` color.
#[must_use]
pub fn shade_color(base_rgb: u32, height: i32, north_height: i32) -> u32 {
    let mult: f32 = if height > north_height {
        1.08
    } else if height < north_height {
        0.84
    } else {
        0.96
    };
    let elev_bias = ((height.clamp(-64, 320) - 64) as f32 / 512.0).clamp(-0.12, 0.14);
    let f = (mult + elev_bias).clamp(0.55, 1.18);
    let r = (((base_rgb >> 16) & 0xff) as f32 * f).round().clamp(0.0, 255.0) as u32;
    let g = (((base_rgb >> 8) & 0xff) as f32 * f).round().clamp(0.0, 255.0) as u32;
    let b = ((base_rgb & 0xff) as f32 * f).round().clamp(0.0, 255.0) as u32;
    (r << 16) | (g << 8) | b
}

/// Dimension-aware fallback color for unmapped/empty columns.
#[must_use]
pub fn dimension_fallback_rgb(dimension: &str) -> u32 {
    match dimension {
        "minecraft:the_nether" => 0x3b1515,
        "minecraft:the_end" => 0x1b122b,
        _ => 0x1e293b,
    }
}

/// Renders one chunk `(cx, cz)` using `blocks::heights` + `chunks::read` + `map_colors`.
/// When `allow_load_existing` is `true`, callers should verify the chunk exists on disk first
/// via `WorldMut::chunks_on_disk` so no new blank worldgen chunks are created.
#[allow(clippy::too_many_arguments)]
pub fn render_loaded_chunk_tile(
    ctx: &Ctx<'_>,
    world: WorldHandle,
    cx: i32,
    cz: i32,
    palette: &[Option<u32>],
    buf: &mut ChunkSections,
    fallback_rgb: u32,
    skip_empty: bool,
    allow_load_existing: bool,
) -> Option<TerrainTile> {
    let mut read_opts = ChunkRead::new();
    if allow_load_existing {
        read_opts = read_opts.load();
    }
    let mut heights_raw = [0i32; TILE_PIXELS];
    let has_heights = raw::blocks::heights(
        ctx,
        world,
        cx,
        cz,
        soulshale_plugin::abi::blocks::heightmap::WORLD_SURFACE,
        &mut heights_raw,
    )
    .is_ok();

    let (sec_min, sec_max) = if has_heights {
        let mut min_y = i32::MAX;
        let mut max_y = i32::MIN;
        for &h in &heights_raw {
            let block_y = h.saturating_sub(1);
            min_y = min_y.min(block_y);
            max_y = max_y.max(block_y);
        }
        if min_y <= max_y {
            ((min_y.saturating_sub(6)) >> 4, max_y >> 4)
        } else {
            (-4, 15)
        }
    } else {
        (-4, 15)
    };

    ctx.world(world)
        .read_chunk(cx, cz, sec_min..=sec_max, read_opts, buf)
        .ok()?;

    // If `heights()` was unavailable prior to load, retry now that the chunk is loaded, or scan sections.
    let have_surface = has_heights
        || raw::blocks::heights(
            ctx,
            world,
            cx,
            cz,
            soulshale_plugin::abi::blocks::heightmap::WORLD_SURFACE,
            &mut heights_raw,
        )
        .is_ok();

    if !have_surface {
        for z in 0..TILE_SIZE {
            for x in 0..TILE_SIZE {
                let mut found = sec_min << 4;
                'scan: for sec_y in (sec_min..=sec_max).rev() {
                    if let Some(sec) = buf.get(sec_y) {
                        for ly in (0..16).rev() {
                            let y = (sec_y << 4) + ly;
                            let local_idx =
                                soulshale_plugin::chunk::ChunkSection::index(x as i32, y, z as i32);
                            if let Some(state) = sec.block(local_idx)
                                && palette.get(state.0 as usize).copied().flatten().is_some()
                            {
                                found = y + 1;
                                break 'scan;
                            }
                        }
                    }
                }
                heights_raw[z * TILE_SIZE + x] = found;
            }
        }
    }

    let mut heights = Vec::with_capacity(TILE_PIXELS);
    let mut rgb = Vec::with_capacity(TILE_PIXELS);
    let mut mapped_hits = 0usize;

    for z in 0..TILE_SIZE {
        for x in 0..TILE_SIZE {
            let idx = z * TILE_SIZE + x;
            let surface_y = heights_raw[idx].saturating_sub(1);
            heights.push(surface_y);

            let mut base_color = fallback_rgb;
            let mut probe_y = surface_y;
            let stop_y = (surface_y - 8).max(sec_min << 4);
            while probe_y >= stop_y {
                let sec_y = probe_y >> 4;
                if let Some(sec) = buf.get(sec_y) {
                    let local_idx =
                        soulshale_plugin::chunk::ChunkSection::index(x as i32, probe_y, z as i32);
                    if let Some(state) = sec.block(local_idx)
                        && let Some(Some(col)) = palette.get(state.0 as usize)
                    {
                        base_color = *col;
                        mapped_hits += 1;
                        break;
                    }
                }
                probe_y -= 1;
            }

            let north_y = if z > 0 {
                heights_raw[(z - 1) * TILE_SIZE + x].saturating_sub(1)
            } else {
                surface_y
            };
            rgb.push(shade_color(base_color, surface_y, north_y));
        }
    }

    if skip_empty && mapped_hits == 0 {
        return None;
    }

    Some(TerrainTile {
        cx,
        cz,
        heights,
        rgb,
        rendered_ms: chrono::Utc::now().timestamp_millis(),
    })
}

/// Schedules a non-blocking, tick-sliced capture of loaded or existing on-disk chunks around
/// `(center_cx, center_cz)`. Never generates new blank chunks (`chunks_on_disk` guard).
/// Processes at most `CHUNK_BUDGET_PER_TICK` chunks per world tick so the server watchdog never fires.
pub fn schedule_region_snapshot(
    engine: Arc<crate::engine::BlueMapEngine>,
    world: WorldHandle,
    map_id: String,
    center_cx: i32,
    center_cz: i32,
    radius: i32,
) {
    let cfg = engine.config();
    if engine.is_paused() {
        return;
    }
    if cfg.plugin.player_render_limit > 0
        && engine.player_count() >= cfg.plugin.player_render_limit as usize
    {
        return;
    }
    let clamped = radius.clamp(0, 12);
    let mut coords = Vec::new();
    for dz in -clamped..=clamped {
        for dx in -clamped..=clamped {
            coords.push((center_cx.saturating_add(dx), center_cz.saturating_add(dz)));
        }
    }
    // Sort inner-to-outer so spawn/player area renders first.
    coords.sort_unstable_by_key(|&(cx, cz)| {
        let dx = cx - center_cx;
        let dz = cz - center_cz;
        dx * dx + dz * dz
    });

    let batch = SnapshotBatch {
        engine,
        world,
        map_id,
        center_cx,
        center_cz,
        clamped,
        hires_r: cfg.core.hires_render_radius.min(clamped),
        meshes_enabled: cfg.core.enable_3d_meshes,
        skip_empty: cfg.storage.skip_empty_chunks,
        coords,
        on_disk_flags: None,
        on_disk_retries: 0,
        cursor: 0,
        matched: 0,
        written: 0,
        skipped_unchanged: 0,
        mesh_written: 0,
        mesh_naive: 0,
        mesh_quads: 0,
        mesh_culled: 0,
    };
    schedule_snapshot_step(batch, 0);
}

struct SnapshotBatch {
    engine: Arc<crate::engine::BlueMapEngine>,
    world: WorldHandle,
    map_id: String,
    center_cx: i32,
    center_cz: i32,
    clamped: i32,
    hires_r: i32,
    meshes_enabled: bool,
    skip_empty: bool,
    coords: Vec<(i32, i32)>,
    on_disk_flags: Option<Vec<bool>>,
    on_disk_retries: u8,
    cursor: usize,
    matched: u32,
    written: u32,
    skipped_unchanged: u32,
    mesh_written: u32,
    mesh_naive: u64,
    mesh_quads: u64,
    mesh_culled: u64,
}

fn schedule_snapshot_step(mut batch: SnapshotBatch, delay_ticks: u64) {
    let world = batch.world;
    let _ = scheduler::run_on(Owner::World(world), delay_ticks, move |ctx| {
        if batch.engine.is_paused() {
            return Ok(());
        }
        let cfg = batch.engine.config();
        let map_cfg = cfg.find_map(&batch.map_id).cloned();
        let fallback_rgb = map_cfg
            .as_ref()
            .map(|m| dimension_fallback_rgb(&m.dimension))
            .unwrap_or(0x1e293b);
        let remove_caves_below_y = map_cfg
            .as_ref()
            .map(|m| m.remove_caves_below_y)
            .unwrap_or(55);
        let max_y_clip = map_cfg.as_ref().and_then(|m| m.max_render_y);
        let is_nether = map_cfg
            .as_ref()
            .is_some_and(|m| m.dimension.eq_ignore_ascii_case("minecraft:the_nether"));
        let is_end = map_cfg
            .as_ref()
            .is_some_and(|m| m.dimension.eq_ignore_ascii_case("minecraft:the_end"));

        let Some(palette) = batch.engine.tiles().ensure_palette() else {
            soulshale_plugin::warn!("bluemap: map_colors() unavailable on {}", batch.map_id);
            return Ok(());
        };
        let assets = if batch.meshes_enabled {
            batch.engine.meshes().assets()
        } else {
            None
        };
        let mesh_store = if batch.meshes_enabled {
            batch.engine.meshes().store()
        } else {
            None
        };
        let biome_names = if assets.is_some() {
            Some(batch.engine.meshes().ensure_biome_names())
        } else {
            None
        };
        let (min_sec, max_sec) = if is_nether {
            (0, 7)
        } else if is_end {
            (0, 11)
        } else {
            (-4, 15)
        };

        // Process up to 2 meshed chunks (or 16 hbin-only chunks) per tick to keep TPS at 20.0.
        let wmut = ctx.world(world);
        // Cache `chunks_on_disk` once for the full region so a transient `write_behind`
        // from another plugin (which makes `on_disk` return all-false for one tick) never
        // punches holes into the rendered map!
        if batch.on_disk_flags.is_none() {
            let flags = wmut.chunks_on_disk(&batch.coords).unwrap_or_default();
            if flags.iter().any(|&b| b) || batch.on_disk_retries >= 5 {
                batch.on_disk_flags = Some(flags);
            } else {
                batch.on_disk_retries = batch.on_disk_retries.saturating_add(1);
                schedule_snapshot_step(batch, 2);
                return Ok(());
            }
        }
        let end = batch.coords.len();
        let start = batch.cursor;
        let slice_end = (start + 16).min(end);
        let slice = &batch.coords[start..slice_end];
        let mut buf = ChunkSections::new();
        let mut mesh_buf = ChunkSections::new();
        let mut meshed_this_tick = 0usize;
        let mut processed = 0usize;
        let tick_start = std::time::Instant::now();

        for (i, &(cx, cz)) in slice.iter().enumerate() {
            if processed > 0 && (meshed_this_tick >= 2 || tick_start.elapsed().as_millis() >= 25) {
                break;
            }
            processed += 1;
            let is_loaded = wmut.is_chunk_loaded(cx, cz).unwrap_or(false);
            let exists_disk = batch
                .on_disk_flags
                .as_ref()
                .and_then(|v| v.get(start + i).copied())
                .unwrap_or(false);
            if !is_loaded && !exists_disk {
                continue;
            }
            batch.matched += 1;
            if let Some(tile) = render_loaded_chunk_tile(
                ctx,
                world,
                cx,
                cz,
                &palette,
                &mut buf,
                fallback_rgb,
                batch.skip_empty,
                !is_loaded && exists_disk,
            ) {
                if batch.engine.tiles().put(&batch.map_id, tile) {
                    batch.written += 1;
                } else {
                    batch.skipped_unchanged += 1;
                }
            }
            if let (Some(ass), Some(ms), Some(bn)) = (assets.as_ref(), mesh_store.as_ref(), biome_names.as_ref())
                && (cx - batch.center_cx).abs() <= batch.hires_r
                && (cz - batch.center_cz).abs() <= batch.hires_r
            {
                meshed_this_tick += 1;
                if let Some((did_write, st)) = crate::mesh::mesh_and_store_chunk(
                    ctx,
                    world,
                    &batch.map_id,
                    cx,
                    cz,
                    min_sec,
                    max_sec,
                    max_y_clip,
                    remove_caves_below_y,
                    !is_loaded && exists_disk,
                    &palette,
                    bn,
                    ass,
                    ms,
                    &mut mesh_buf,
                ) {
                    if did_write {
                        batch.mesh_written += 1;
                    }
                    batch.mesh_naive += st.naive_faces;
                    batch.mesh_quads += st.emitted_quads;
                    batch.mesh_culled += st.cave_culled_faces;
                }
            }
        }
        batch.cursor = start + processed;

        if batch.cursor < end {
            schedule_snapshot_step(batch, 1);
        } else {
            if batch.written > 0 {
                batch.engine.tiles().checkpoint_store(false);
                batch.engine.record_region_tile(
                    &batch.map_id,
                    batch.center_cx >> 5,
                    batch.center_cz >> 5,
                    batch.written,
                );
                batch.engine.broadcast_tiles(&batch.map_id, batch.written);
            }
            if batch.mesh_written > 0 {
                batch.engine.meshes().checkpoint(false);
            }
            soulshale_plugin::info!(
                "bluemap: render {} center=({},{}) r={} -> candidates={}, on_disk_or_loaded={}, written={}, dedup_skipped={}, meshes_written={} (naive_faces={}, emitted_quads={}, cave_culled={})",
                batch.map_id,
                batch.center_cx,
                batch.center_cz,
                batch.clamped,
                batch.coords.len(),
                batch.matched,
                batch.written,
                batch.skipped_unchanged,
                batch.mesh_written,
                batch.mesh_naive,
                batch.mesh_quads,
                batch.mesh_culled
            );
        }
        Ok(())
    });
}

/// Captures existing/loaded spawn chunks for matching loaded worlds (matching dimension key first).
pub fn schedule_world_spawn_render(
    engine: Arc<crate::engine::BlueMapEngine>,
    map_filter: Option<&str>,
    radius: i32,
) -> usize {
    let Ok(worlds) = World::all() else {
        return 0;
    };
    let cfg = engine.config();
    let mut scheduled = 0usize;
    for w in worlds {
        let dim = w.dimension().unwrap_or_default();
        let folder = w.folder().unwrap_or_default();
        // Match by exact dimension first (since Overworld/Nether/End share folder `"world"`).
        let map_id = cfg
            .maps
            .iter()
            .find(|m| !dim.is_empty() && m.dimension.eq_ignore_ascii_case(&dim))
            .map(|m| m.id.clone())
            .unwrap_or_else(|| {
                let lookup = if !dim.is_empty() { dim.as_str() } else { folder.as_str() };
                cfg.map_id_for_world(lookup)
            });
        if let Some(filter) = map_filter
            && !map_id.eq_ignore_ascii_case(filter)
            && !dim.eq_ignore_ascii_case(filter)
        {
            continue;
        }
        let eng = Arc::clone(&engine);
        let mid = map_id.clone();
        let r = radius.clamp(0, 12);
        let _ = scheduler::run_on(Owner::World(w.0), 0, move |ctx| {
            let spawn = ctx.world(w.0).spawn_point().ok();
            let (scx, scz) = spawn
                .map(|loc| ((loc.pos.x.floor() as i32) >> 4, (loc.pos.z.floor() as i32) >> 4))
                .unwrap_or((0, 0));
            schedule_region_snapshot(eng, w.0, mid, scx, scz, r);
            Ok(())
        });
        scheduled += 1;
    }
    scheduled
}
