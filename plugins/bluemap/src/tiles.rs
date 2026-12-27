//! 2D top-down terrain tile rendering and caching using Soulshale `chunks::read`,
//! `blocks::heights`, and `soulshale_plugin::map_colors`.
//!
//! Each tile represents one 16×16 Minecraft chunk (`256` RGBA pixels or compact RGB hex/bytes)
//! with subtle north-south height shading identical to vanilla Minecraft maps.
//!
//! Tile endpoints served under `/maps/:map/tiles/`:
//! - `GET /maps/:map/tiles/:cx/:cz.bin` — raw `16×16` RGBA (`1024` bytes) with `Cache-Control`
//! - `GET /maps/:map/tiles/:cx/:cz.json` — JSON `{ cx, cz, colors: [hex; 256], heights: [i32; 256] }`
//! - `GET /maps/:map/tiles/index.json` — list of cached `[cx, cz]` coordinates for fast viewport fetch

use std::sync::Arc;

use dashmap::DashMap;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use soulshale_plugin::chunk::{ChunkRead, ChunkSections};
use soulshale_plugin::prelude::*;
use soulshale_plugin::raw;

/// Dimensions of a chunk tile (16×16 columns).
pub const TILE_SIZE: usize = 16;
/// Number of columns per tile.
pub const TILE_PIXELS: usize = TILE_SIZE * TILE_SIZE;
/// Raw RGBA byte length of a single tile (`16 × 16 × 4`).
pub const TILE_RGBA_LEN: usize = TILE_PIXELS * 4;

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

/// Thread-safe terrain tile cache and cached `map_colors` palette.
#[derive(Debug, Default)]
pub struct TileCache {
    /// `(map_id, cx, cz) -> TerrainTile`
    tiles: DashMap<(String, i32, i32), TerrainTile>,
    /// Server-run block state -> optional base RGB color from `soulshale_plugin::map_colors()`.
    palette: RwLock<Option<Arc<Vec<Option<u32>>>>>,
}

impl TileCache {
    /// Creates an empty tile cache.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts or replaces a rendered tile in the cache.
    pub fn put(&self, map_id: &str, tile: TerrainTile) {
        self.tiles
            .insert((map_id.to_ascii_lowercase(), tile.cx, tile.cz), tile);
    }

    /// Looks up a cached tile by `(map_id, cx, cz)`.
    #[must_use]
    pub fn get(&self, map_id: &str, cx: i32, cz: i32) -> Option<TerrainTile> {
        self.tiles
            .get(&(map_id.to_ascii_lowercase(), cx, cz))
            .map(|e| e.value().clone())
    }

    /// Lists all cached `[cx, cz]` coordinates for `map_id`.
    #[must_use]
    pub fn list_coords(&self, map_id: &str) -> Vec<[i32; 2]> {
        let lower = map_id.to_ascii_lowercase();
        let mut coords: Vec<[i32; 2]> = self
            .tiles
            .iter()
            .filter(|e| e.key().0 == lower)
            .map(|e| [e.key().1, e.key().2])
            .collect();
        coords.sort_unstable();
        coords
    }

    /// Total cached tile count across all maps.
    #[must_use]
    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    /// Returns whether the cache is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    /// Cached count for one map.
    #[must_use]
    pub fn len_for_map(&self, map_id: &str) -> usize {
        let lower = map_id.to_ascii_lowercase();
        self.tiles.iter().filter(|e| e.key().0 == lower).count()
    }

    /// Clears cached tiles for `map_id`, or all maps when `None`.
    pub fn clear(&self, map_id: Option<&str>) {
        if let Some(id) = map_id {
            let lower = id.to_ascii_lowercase();
            self.tiles.retain(|(m, _, _), _| m != &lower);
        } else {
            self.tiles.clear();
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

/// Renders one loaded chunk `(cx, cz)` using `blocks::heights` + `chunks::read` + `map_colors`.
/// Must be called on the world's owner (inside a task/callback with `&Ctx`).
pub fn render_loaded_chunk_tile(
    ctx: &Ctx<'_>,
    world: WorldHandle,
    cx: i32,
    cz: i32,
    palette: &[Option<u32>],
    buf: &mut ChunkSections,
) -> Option<TerrainTile> {
    let mut heights_raw = [0i32; TILE_PIXELS];
    raw::blocks::heights(
        ctx,
        world,
        cx,
        cz,
        soulshale_plugin::abi::blocks::heightmap::WORLD_SURFACE,
        &mut heights_raw,
    )
    .ok()?;

    // Compute section Y range covering the chunk's surface heights (clamped to valid range).
    let mut min_y = i32::MAX;
    let mut max_y = i32::MIN;
    for &h in &heights_raw {
        let block_y = h.saturating_sub(1);
        min_y = min_y.min(block_y);
        max_y = max_y.max(block_y);
    }
    if min_y > max_y {
        return None;
    }
    let sec_min = (min_y.saturating_sub(1)) >> 4;
    let sec_max = max_y >> 4;

    ctx.world(world)
        .read_chunk(cx, cz, sec_min..=sec_max, ChunkRead::new(), buf)
        .ok()?;

    let mut heights = Vec::with_capacity(TILE_PIXELS);
    let mut rgb = Vec::with_capacity(TILE_PIXELS);

    for z in 0..TILE_SIZE {
        for x in 0..TILE_SIZE {
            let idx = z * TILE_SIZE + x;
            let surface_y = heights_raw[idx].saturating_sub(1);
            heights.push(surface_y);

            let mut base_color = 0x1e293bu32;
            // Scan down a few blocks if the top block is transparent (e.g. tall grass / air).
            let mut probe_y = surface_y;
            let stop_y = (surface_y - 4).max(sec_min << 4);
            while probe_y >= stop_y {
                let sec_y = probe_y >> 4;
                if let Some(sec) = buf.get(sec_y) {
                    let local_idx =
                        soulshale_plugin::chunk::ChunkSection::index(x as i32, probe_y, z as i32);
                    if let Some(state) = sec.block(local_idx)
                        && let Some(Some(col)) = palette.get(state.0 as usize)
                    {
                        base_color = *col;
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

    Some(TerrainTile {
        cx,
        cz,
        heights,
        rgb,
        rendered_ms: chrono::Utc::now().timestamp_millis(),
    })
}

/// Schedules a non-blocking capture of loaded chunks around `(center_cx, center_cz)` in `world`
/// (up to `radius` chunks out) and populates `cache`.
pub fn schedule_region_snapshot(
    engine: Arc<crate::engine::BlueMapEngine>,
    world: WorldHandle,
    map_id: String,
    center_cx: i32,
    center_cz: i32,
    radius: i32,
) {
    let clamped = radius.clamp(0, 6);
    let _ = scheduler::run_on(Owner::World(world), 0, move |ctx| {
        let Some(palette) = engine.tiles().ensure_palette() else {
            return Ok(());
        };
        let mut buf = ChunkSections::new();
        let mut rendered = 0u32;
        for dz in -clamped..=clamped {
            for dx in -clamped..=clamped {
                let cx = center_cx.saturating_add(dx);
                let cz = center_cz.saturating_add(dz);
                if let Some(tile) =
                    render_loaded_chunk_tile(ctx, world, cx, cz, &palette, &mut buf)
                {
                    engine.tiles().put(&map_id, tile);
                    rendered += 1;
                }
            }
        }
        if rendered > 0 {
            engine.record_region_tile(&map_id, center_cx >> 5, center_cz >> 5, rendered);
        }
        Ok(())
    });
}
