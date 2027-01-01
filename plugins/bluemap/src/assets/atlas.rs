//! Texture atlas builder and biome colormap sampler.
//!
//! Packs `16×16` block textures from the layered resource-pack stack into a single power-of-two
//! PNG texture atlas with `1px` edge-extruded border padding (eliminating UV seam bleed on
//! `NEAREST` pixelated rendering and greedy quad tiling).

use std::collections::{BTreeSet, HashMap};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::assets::png::{RgbaImage, decode_png, encode_png};

/// Tile pixel resolution inside the atlas (`16×16` vanilla Minecraft pixel crispness).
pub const ATLAS_TILE_PX: u32 = 16;
/// Edge-extruded padding pixels around every tile (`1px` each side -> `18×18` cell).
pub const ATLAS_PAD_PX: u32 = 1;
/// Total cell stride per tile inside the atlas.
pub const ATLAS_CELL_PX: u32 = ATLAS_TILE_PX + ATLAS_PAD_PX * 2;
/// Reserved tile ID `0`: pure-white opaque `16×16` tile used for `map_colors()` fallback blocks.
pub const TILE_ID_WHITE_OPAQUE: u16 = 0;

/// Render bucket determining the WebGL2 pass and depth/alpha handling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[repr(u8)]
pub enum RenderBucket {
    Opaque = 0,
    Cutout = 1,
    Translucent = 2,
}

impl RenderBucket {
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }
}

/// Metadata emitted for one packed texture slot in `atlas.json`.
#[derive(Debug, Clone, Serialize)]
pub struct AtlasTileMeta {
    pub id: u16,
    pub name: String,
    pub u0: f32,
    pub v0: f32,
    pub du: f32,
    pub dv: f32,
    pub bucket: u8,
    pub emissive: bool,
}

/// JSON manifest served at `GET /assets/atlas.json`.
#[derive(Debug, Clone, Serialize)]
pub struct AtlasManifest {
    pub hash: String,
    pub url: String,
    pub width: u32,
    pub height: u32,
    pub tile_px: u32,
    pub pad_px: u32,
    pub tile_count: usize,
    pub tiles: Vec<AtlasTileMeta>,
}

/// `256×256` Minecraft climate colormap (`grass.png` / `foliage.png`).
#[derive(Debug, Clone)]
pub struct Colormap {
    rgb: Vec<[u8; 3]>,
}

impl Colormap {
    /// Parses a `256×256` colormap PNG, or returns a fallback lush green map.
    #[must_use]
    pub fn from_png_or_default(png: Option<&[u8]>, default_rgb: [u8; 3]) -> Self {
        if let Some(bytes) = png
            && let Ok(img) = decode_png(bytes)
            && img.width == 256
            && img.height == 256
        {
            let mut rgb = Vec::with_capacity(256 * 256);
            for &[r, g, b, _] in img.data.as_chunks::<4>().0 {
                rgb.push([r, g, b]);
            }
            return Self { rgb };
        }
        Self {
            rgb: vec![default_rgb; 256 * 256],
        }
    }

    /// Samples `(temperature, downfall)` clamped to `[0.0..=1.0]` using Minecraft's formula.
    #[must_use]
    pub fn sample(&self, temperature: f32, downfall: f32) -> [u8; 3] {
        let t = temperature.clamp(0.0, 1.0);
        let d = downfall.clamp(0.0, 1.0) * t;
        let x = ((1.0 - t) * 255.0).round().clamp(0.0, 255.0) as usize;
        let y = ((1.0 - d) * 255.0).round().clamp(0.0, 255.0) as usize;
        self.rgb[y * 256 + x]
    }
}

/// Compiled texture atlas + lookup maps + biome colormaps.
#[derive(Debug, Clone)]
pub struct TextureAtlas {
    pub hash: String,
    pub png_bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub manifest_json: String,
    pub tiles: Vec<AtlasTileMeta>,
    pub tile_by_name: HashMap<String, u16>,
    pub grass_map: Colormap,
    pub foliage_map: Colormap,
}

impl TextureAtlas {
    /// Looks up a tile slot by normalized resource id (e.g. `"minecraft:block/oak_log"`).
    #[must_use]
    pub fn get_tile_id(&self, tex_id: &str) -> Option<u16> {
        let norm = normalize_texture_id(tex_id);
        self.tile_by_name.get(&norm).copied()
    }

    /// Returns the render bucket for a tile id (`Opaque` if out of range).
    #[must_use]
    pub fn tile_bucket(&self, tile_id: u16) -> RenderBucket {
        match self.tiles.get(usize::from(tile_id)).map(|t| t.bucket) {
            Some(1) => RenderBucket::Cutout,
            Some(2) => RenderBucket::Translucent,
            _ => RenderBucket::Opaque,
        }
    }

    /// Returns whether a tile emits full brightness (lava, glowstone, lantern, sea lantern, etc.).
    #[must_use]
    pub fn tile_emissive(&self, tile_id: u16) -> bool {
        self.tiles
            .get(usize::from(tile_id))
            .is_some_and(|t| t.emissive)
    }

    /// Computes a Minecraft-like grass / foliage / water biome tint RGB triple.
    #[must_use]
    pub fn biome_tint(&self, biome_name: &str, kind: TintKind) -> [u8; 3] {
        let b = biome_name.strip_prefix("minecraft:").unwrap_or(biome_name);
        match kind {
            TintKind::None => [255, 255, 255],
            TintKind::Spruce => [0x61, 0x99, 0x61],
            TintKind::Birch => [0x80, 0xA7, 0x55],
            TintKind::Lily => [0x20, 0x80, 0x30],
            TintKind::Redstone => [0xE0, 0x24, 0x16],
            TintKind::Water => water_tint_for_biome(b),
            TintKind::Grass => {
                if matches!(b, "swamp" | "mangrove_swamp") {
                    return [0x6A, 0x70, 0x39];
                }
                if b == "dark_forest" {
                    let c = self.grass_map.sample(0.7, 0.8);
                    return [
                        ((u16::from(c[0]) + 0x28) >> 1) as u8,
                        ((u16::from(c[1]) + 0x34) >> 1) as u8,
                        ((u16::from(c[2]) + 0x0A) >> 1) as u8,
                    ];
                }
                if b == "badlands" || b == "eroded_badlands" || b == "wooded_badlands" {
                    return [0x90, 0x81, 0x4D];
                }
                if b == "pale_garden" {
                    return [0x77, 0x82, 0x72];
                }
                let (temp, down) = biome_climate(b);
                self.grass_map.sample(temp, down)
            }
            TintKind::Foliage => {
                if matches!(b, "swamp" | "mangrove_swamp") {
                    return [0x6A, 0x70, 0x39];
                }
                if b == "badlands" || b == "eroded_badlands" || b == "wooded_badlands" {
                    return [0x9E, 0x81, 0x4D];
                }
                if b == "pale_garden" {
                    return [0x87, 0x8D, 0x76];
                }
                let (temp, down) = biome_climate(b);
                self.foliage_map.sample(temp, down)
            }
        }
    }
}

/// Tint category assigned to baked quads during model compilation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum TintKind {
    None = 0,
    Grass = 1,
    Foliage = 2,
    Water = 3,
    Spruce = 4,
    Birch = 5,
    Lily = 6,
    Redstone = 7,
}

/// Normalizes `"block/oak_log"` or `"minecraft:textures/block/oak_log.png"` to `"minecraft:block/oak_log"`.
#[must_use]
pub fn normalize_texture_id(raw: &str) -> String {
    let trimmed = raw.trim();
    let (ns, path) = if let Some((n, p)) = trimmed.split_once(':') {
        (n, p)
    } else {
        ("minecraft", trimmed)
    };
    let p1 = path.strip_prefix("textures/").unwrap_or(path);
    let clean = p1.strip_suffix(".png").unwrap_or(p1);
    format!("{ns}:{clean}")
}

/// Converts a normalized texture id (`"minecraft:block/oak_log"`) to a pack archive path.
#[must_use]
pub fn texture_zip_path(tex_id: &str) -> String {
    let norm = normalize_texture_id(tex_id);
    let (ns, path) = norm.split_once(':').unwrap_or(("minecraft", &norm));
    format!("assets/{ns}/textures/{path}.png")
}

/// Builds a packed [`TextureAtlas`] from the supplied texture names + reader closure.
pub fn build_atlas<F>(
    texture_ids: &BTreeSet<String>,
    read_file: F,
    grass_png: Option<&[u8]>,
    foliage_png: Option<&[u8]>,
    fast_leaves: bool,
) -> Result<TextureAtlas, String>
where
    F: Fn(&str) -> Option<Vec<u8>>,
{
    // Always reserve slot 0 as pure-white opaque fallback for `map_colors()` blocks.
    let mut entries: Vec<(String, RgbaImage, RenderBucket, bool)> = Vec::with_capacity(texture_ids.len() + 1);
    entries.push((
        "bluemap:white".to_owned(),
        RgbaImage::filled(ATLAS_TILE_PX, ATLAS_TILE_PX, [255, 255, 255, 255]),
        RenderBucket::Opaque,
        false,
    ));

    for raw in texture_ids {
        let norm = normalize_texture_id(raw);
        if norm == "bluemap:white" {
            continue;
        }
        let path = texture_zip_path(&norm);
        let Some(bytes) = read_file(&path) else {
            continue;
        };
        let Ok(decoded) = decode_png(&bytes) else {
            continue;
        };
        let frame0 = decoded.first_animation_frame();
        let mut tile = frame0.resize_nearest(ATLAS_TILE_PX, ATLAS_TILE_PX);
        let short = norm.rsplit('/').next().unwrap_or(&norm);
        if fast_leaves && short.ends_with("_leaves") {
            composite_opaque_leaf_backing(&mut tile);
        }
        let bucket = if fast_leaves && short.ends_with("_leaves") {
            RenderBucket::Opaque
        } else {
            classify_bucket(&norm, &tile)
        };
        let emissive = is_emissive_texture(&norm);
        entries.push((norm, tile, bucket, emissive));
        if entries.len() >= 12_000 {
            break;
        }
    }

    // Choose smallest power-of-two square atlas that fits all `18×18` padded cells.
    let count = entries.len() as u32;
    let mut dim = 256u32;
    while (dim / ATLAS_CELL_PX) * (dim / ATLAS_CELL_PX) < count && dim < 4096 {
        dim *= 2;
    }
    let cols = (dim / ATLAS_CELL_PX).max(1);
    let max_slots = (cols * cols) as usize;
    if entries.len() > max_slots {
        entries.truncate(max_slots);
    }

    let mut sheet = RgbaImage::filled(dim, dim, [0, 0, 0, 0]);
    let mut tiles = Vec::with_capacity(entries.len());
    let mut tile_by_name = HashMap::with_capacity(entries.len());
    let inv_w = 1.0f32 / dim as f32;
    let inv_h = 1.0f32 / dim as f32;

    for (idx, (name, tile, bucket, emissive)) in entries.into_iter().enumerate() {
        let gx = (idx as u32) % cols;
        let gy = (idx as u32) / cols;
        let ox = gx * ATLAS_CELL_PX + ATLAS_PAD_PX;
        let oy = gy * ATLAS_CELL_PX + ATLAS_PAD_PX;

        blit_with_extruded_border(&mut sheet, &tile, ox, oy);

        let id = idx as u16;
        let u0 = ox as f32 * inv_w;
        let v0 = oy as f32 * inv_h;
        let du = ATLAS_TILE_PX as f32 * inv_w;
        let dv = ATLAS_TILE_PX as f32 * inv_h;
        tile_by_name.insert(name.clone(), id);
        tiles.push(AtlasTileMeta {
            id,
            name,
            u0,
            v0,
            du,
            dv,
            bucket: bucket.as_u8(),
            emissive,
        });
    }

    let png_bytes = encode_png(&sheet);
    let digest = Sha256::digest(&png_bytes);
    let hash = hex::encode(&digest[..6]); // 12 lowercase hex chars
    let url = format!("/assets/atlas-{hash}.png");

    let manifest = AtlasManifest {
        hash: hash.clone(),
        url,
        width: dim,
        height: dim,
        tile_px: ATLAS_TILE_PX,
        pad_px: ATLAS_PAD_PX,
        tile_count: tiles.len(),
        tiles: tiles.clone(),
    };
    let manifest_json = serde_json::to_string(&manifest).map_err(|e| format!("atlas json: {e}"))?;

    let grass_map = Colormap::from_png_or_default(grass_png, [0x79, 0xC0, 0x5A]);
    let foliage_map = Colormap::from_png_or_default(foliage_png, [0x59, 0xAE, 0x30]);

    Ok(TextureAtlas {
        hash,
        png_bytes,
        width: dim,
        height: dim,
        manifest_json,
        tiles,
        tile_by_name,
        grass_map,
        foliage_map,
    })
}

fn blit_with_extruded_border(dst: &mut RgbaImage, src: &RgbaImage, ox: u32, oy: u32) {
    let w = src.width;
    let h = src.height;
    for y in 0..h {
        for x in 0..w {
            dst.set_pixel(ox + x, oy + y, src.get_pixel(x, y));
        }
    }
    // Extrude 1px border (edges + corners) to prevent texture bleed.
    for x in 0..w {
        dst.set_pixel(ox + x, oy - 1, src.get_pixel(x, 0));
        dst.set_pixel(ox + x, oy + h, src.get_pixel(x, h - 1));
    }
    for y in 0..h {
        dst.set_pixel(ox - 1, oy + y, src.get_pixel(0, y));
        dst.set_pixel(ox + w, oy + y, src.get_pixel(w - 1, y));
    }
    dst.set_pixel(ox - 1, oy - 1, src.get_pixel(0, 0));
    dst.set_pixel(ox + w, oy - 1, src.get_pixel(w - 1, 0));
    dst.set_pixel(ox - 1, oy + h, src.get_pixel(0, h - 1));
    dst.set_pixel(ox + w, oy + h, src.get_pixel(w - 1, h - 1));
}

/// Fills transparent alpha holes in `*_leaves` with a darkened average leaf color (like
/// Minecraft's Fast Graphics) so leaves become crisp opaque cubes with zero snow-cap dots.
fn composite_opaque_leaf_backing(tile: &mut RgbaImage) {
    let mut rs = 0u64;
    let mut gs = 0u64;
    let mut bs = 0u64;
    let mut cnt = 0u64;
    for &[r, g, b, a] in tile.data.as_chunks::<4>().0 {
        if a >= 128 {
            rs += u64::from(r);
            gs += u64::from(g);
            bs += u64::from(b);
            cnt += 1;
        }
    }
    let back = rs.checked_div(cnt).map_or([0x1e, 0x35, 0x18], |r_avg| {
        [
            (r_avg * 42 / 100) as u8,
            ((gs / cnt) * 42 / 100) as u8,
            ((bs / cnt) * 42 / 100) as u8,
        ]
    });
    for px in tile.data.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a < 255 {
            let af = u16::from(a);
            let inv = 255 - af;
            px[0] = ((u16::from(px[0]) * af + u16::from(back[0]) * inv) / 255) as u8;
            px[1] = ((u16::from(px[1]) * af + u16::from(back[1]) * inv) / 255) as u8;
            px[2] = ((u16::from(px[2]) * af + u16::from(back[2]) * inv) / 255) as u8;
            px[3] = 255;
        }
    }
}

fn classify_bucket(name: &str, tile: &RgbaImage) -> RenderBucket {
    let short = name.rsplit('/').next().unwrap_or(name);
    if short.starts_with("water_")
        || short.contains("stained_glass")
        || short == "ice"
        || short == "frosted_ice_0"
        || short == "slime_block"
        || short == "honey_block_side"
        || short == "honey_block_top"
        || short == "honey_block_bottom"
        || short == "nether_portal"
    {
        return RenderBucket::Translucent;
    }
    let total = (tile.width * tile.height).max(1) as usize;
    let mut semi = 0usize;
    let mut hole = 0usize;
    for &[_, _, _, a] in tile.data.as_chunks::<4>().0 {
        if a < 16 {
            hole += 1;
        } else if a <= 240 {
            semi += 1;
        }
    }
    if semi * 12 >= total {
        RenderBucket::Translucent
    } else if hole > 0 || semi > 0 {
        RenderBucket::Cutout
    } else {
        RenderBucket::Opaque
    }
}

fn is_emissive_texture(name: &str) -> bool {
    let short = name.rsplit('/').next().unwrap_or(name);
    short.starts_with("lava_")
        || short == "glowstone"
        || short == "sea_lantern"
        || short == "shroomlight"
        || short == "jack_o_lantern"
        || short == "ochre_froglight_side"
        || short == "ochre_froglight_top"
        || short == "verdant_froglight_side"
        || short == "verdant_froglight_top"
        || short == "pearlescent_froglight_side"
        || short == "pearlescent_froglight_top"
        || short == "torch"
        || short == "soul_torch"
        || short == "lantern"
        || short == "soul_lantern"
        || short == "magma"
        || short == "end_rod"
        || short == "beacon"
        || short == "redstone_lamp_on"
        || short == "fire_0"
        || short == "soul_fire_0"
}

fn biome_climate(biome: &str) -> (f32, f32) {
    match biome {
        "desert" | "savanna" | "savanna_plateau" | "windswept_savanna" | "nether_wastes"
        | "basalt_deltas" | "crimson_forest" | "warped_forest" | "soul_sand_valley" => (1.0, 0.0),
        "jungle" | "bamboo_jungle" => (0.95, 0.9),
        "sparse_jungle" => (0.95, 0.8),
        "plains" | "sunflower_plains" | "meadow" => (0.8, 0.4),
        "forest" | "flower_forest" | "birch_forest" | "old_growth_birch_forest" => (0.7, 0.8),
        "cherry_grove" => (0.5, 0.8),
        "beach" | "river" | "ocean" | "deep_ocean" | "lukewarm_ocean" | "deep_lukewarm_ocean"
        | "warm_ocean" | "dripstone_caves" | "lush_caves" => (0.8, 0.4),
        "taiga" | "old_growth_pine_taiga" => (0.25, 0.8),
        "old_growth_spruce_taiga" => (0.25, 0.8),
        "windswept_hills" | "windswept_forest" | "windswept_gravelly_hills" | "stony_shore"
        | "cold_ocean" | "deep_cold_ocean" => (0.2, 0.3),
        "snowy_plains" | "snowy_taiga" | "snowy_beach" | "snowy_slopes" | "frozen_river"
        | "frozen_ocean" | "deep_frozen_ocean" | "frozen_peaks" | "jagged_peaks" | "grove"
        | "ice_spikes" => (0.0, 0.5),
        "mushroom_fields" => (0.9, 1.0),
        _ => (0.8, 0.4),
    }
}

fn water_tint_for_biome(biome: &str) -> [u8; 3] {
    match biome {
        "swamp" => [0x61, 0x7B, 0x64],
        "mangrove_swamp" => [0x3A, 0x7A, 0x6A],
        "warm_ocean" => [0x43, 0xD5, 0xEE],
        "lukewarm_ocean" | "deep_lukewarm_ocean" => [0x45, 0xAD, 0xF2],
        "cold_ocean" | "deep_cold_ocean" => [0x3D, 0x57, 0xD6],
        "frozen_ocean" | "deep_frozen_ocean" | "frozen_river" => [0x39, 0x38, 0xC9],
        "meadow" => [0x0E, 0x4E, 0xCF],
        "cherry_grove" => [0x5D, 0xB7, 0xEF],
        "pale_garden" => [0x76, 0x88, 0x9D],
        _ => [0x3F, 0x76, 0xE4],
    }
}
