//! Vanilla Minecraft `blockstates/*.json` and `models/block/*.json` compiler.
//!
//! Supports:
//! - `variants` exact matching (`""`, `"facing=north,half=bottom"`, etc.)
//! - `multipart` conditional assembly (`AND` objects, `OR` arrays, pipe-separated values `"a|b"`)
//! - `models/block/*.json` recursive `parent` inheritance (cycle-safe depth cap)
//! - `#texture` variable chaining
//! - `elements` with `from`/`to`, element `rotation` (`origin`, `axis`, `angle`, `rescale`),
//!   face `uv`, `rotation`, `cullface`, and `tintindex`
//! - variant-level `x` and `y` rotation (multiples of 90°) + `uvlock`
//! - automatic `map_colors()` fallback cube generation for blocks absent from older client JARs

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::Value;

use crate::assets::atlas::{
    RenderBucket, TILE_ID_WHITE_OPAQUE, TextureAtlas, TintKind, normalize_texture_id,
};

/// Canonical face direction indices matching `.b3m` metadata (`3` bits).
pub const DIR_UP: u8 = 0; // +Y
pub const DIR_DOWN: u8 = 1; // -Y
pub const DIR_NORTH: u8 = 2; // -Z
pub const DIR_SOUTH: u8 = 3; // +Z
pub const DIR_WEST: u8 = 4; // -X
pub const DIR_EAST: u8 = 5; // +X

/// Normal step vector per canonical direction index.
pub const DIR_NORMALS: [[i32; 3]; 6] = [
    [0, 1, 0],  // UP
    [0, -1, 0], // DOWN
    [0, 0, -1], // NORTH
    [0, 0, 1],  // SOUTH
    [-1, 0, 0], // WEST
    [1, 0, 0],  // EAST
];

/// Pre-baked single quad inside `[0..1]` block space (up to slight overhang for rotated cross models).
#[derive(Debug, Clone)]
pub struct BakedQuad {
    /// 4 corner positions in block space (`[x, y, z]`).
    pub pos: [[f32; 3]; 4],
    /// 4 corner local UVs in `1/16` texels (`0.0..=16.0`).
    pub uv: [[f32; 2]; 4],
    /// Canonical face direction (`0..=5`) for lighting/shading.
    pub face_dir: u8,
    /// Optional neighbor cull direction (`0..=5`).
    pub cullface: Option<u8>,
    /// Atlas texture tile ID.
    pub tile_id: u16,
    /// Render pass bucket (`Opaque`, `Cutout`, `Translucent`).
    pub bucket: RenderBucket,
    /// Biome tint category.
    pub tint: TintKind,
    /// Emissive block (overrides dark sky light).
    pub emissive: bool,
}

/// Baked geometry and culling classification for one concrete `BlockState`.
#[derive(Debug, Clone)]
pub struct CompiledBlock {
    /// Invisible / air block (no geometry emitted).
    pub is_air: bool,
    /// Special fluid handling (`None`, `Some(FluidKind::Water/Lava)`).
    pub fluid: Option<FluidKind>,
    /// Fluid level `0` (source / full) .. `7` (lowest flowing).
    pub fluid_level: u8,
    /// True only if this block occludes every face of a neighbor cube.
    pub is_full_opaque_cube: bool,
    /// True for `*_leaves` blocks (enables smart interior leaf culling + snow-cap top culling).
    pub is_leaf: bool,
    /// True for `minecraft:snow[layers=1..8]` (culls leaf top underneath so zero poke-through).
    pub is_snow_layer: bool,
    /// True if the 6 opaque unit faces can be greedy-merged (`quads` may still hold cutout overlays).
    pub greedy_tiles: Option<[(u16, TintKind, bool); 6]>,
    /// Extra non-greedy quads (or cutout overlay quads when `greedy_tiles` is `Some`).
    pub quads: Vec<BakedQuad>,
    /// Fallback RGB tint when rendered via `TILE_ID_WHITE_OPAQUE` (`map_colors()`).
    pub fallback_rgb: Option<[u8; 3]>,
}

impl CompiledBlock {
    #[must_use]
    pub const fn air() -> Self {
        Self {
            is_air: true,
            fluid: None,
            fluid_level: 0,
            is_full_opaque_cube: false,
            is_leaf: false,
            is_snow_layer: false,
            greedy_tiles: None,
            quads: Vec::new(),
            fallback_rgb: None,
        }
    }

    #[must_use]
    pub fn fallback_cube(rgb: [u8; 3]) -> Self {
        Self {
            is_air: false,
            fluid: None,
            fluid_level: 0,
            is_full_opaque_cube: true,
            is_leaf: false,
            is_snow_layer: false,
            greedy_tiles: Some([(TILE_ID_WHITE_OPAQUE, TintKind::None, false); 6]),
            quads: Vec::new(),
            fallback_rgb: Some(rgb),
        }
    }

    #[must_use]
    pub const fn fluid(kind: FluidKind, level: u8) -> Self {
        Self {
            is_air: false,
            fluid: Some(kind),
            fluid_level: level,
            is_full_opaque_cube: false,
            is_leaf: false,
            is_snow_layer: false,
            greedy_tiles: None,
            quads: Vec::new(),
            fallback_rgb: None,
        }
    }
}

/// Fluid type for specialized surface-height meshing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FluidKind {
    Water,
    Lava,
}

/// Raw JSON model repository loaded from the pack stack.
#[derive(Debug, Default)]
pub struct ModelLibrary {
    pub blockstates: HashMap<String, Value>,
    pub models: HashMap<String, Value>,
    resolved_models: HashMap<String, ResolvedModel>,
}

#[derive(Debug, Clone, Default)]
struct ResolvedModel {
    textures: HashMap<String, String>,
    elements: Vec<RawElement>,
}

#[derive(Debug, Clone)]
struct RawElement {
    from: [f32; 3],
    to: [f32; 3],
    rotation: Option<ElementRotation>,
    faces: Vec<RawFace>,
}

#[derive(Debug, Clone)]
struct ElementRotation {
    origin: [f32; 3],
    axis: u8, // 0=x, 1=y, 2=z
    angle_deg: f32,
    rescale: bool,
}

#[derive(Debug, Clone)]
struct RawFace {
    dir: u8,
    uv: Option<[f32; 4]>,
    rotation_deg: i32,
    texture: String,
    cullface: Option<u8>,
    tintindex: Option<i32>,
}

/// Normalizes `"minecraft:block/oak_log"` or `"block/oak_log"` to `"minecraft:block/oak_log"`.
#[must_use]
pub fn normalize_model_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some((ns, p)) = trimmed.split_once(':') {
        format!("{ns}:{}", p.strip_suffix(".json").unwrap_or(p))
    } else {
        format!("minecraft:{}", trimmed.strip_suffix(".json").unwrap_or(trimmed))
    }
}

/// Normalizes a block id (`"stone"` -> `"minecraft:stone"`).
#[must_use]
pub fn normalize_block_id(raw: &str) -> String {
    if raw.contains(':') {
        raw.to_owned()
    } else {
        format!("minecraft:{raw}")
    }
}

impl ModelLibrary {
    /// Parses all `assets/*/blockstates/*.json` and `assets/*/models/block/*.json` entries.
    pub fn load_from_stack<FList, FRead>(list_files: FList, read_file: FRead) -> Self
    where
        FList: Fn() -> Vec<String>,
        FRead: Fn(&str) -> Option<Vec<u8>>,
    {
        let mut lib = Self::default();
        for path in list_files() {
            if let Some(rest) = path.strip_prefix("assets/") {
                if let Some((ns, tail)) = rest.split_once("/blockstates/")
                    && let Some(stem) = tail.strip_suffix(".json")
                    && let Some(bytes) = read_file(&path)
                    && let Ok(val) = serde_json::from_slice::<Value>(&bytes)
                {
                    lib.blockstates.insert(format!("{ns}:{stem}"), val);
                } else if let Some((ns, tail)) = rest.split_once("/models/")
                    && tail.starts_with("block/")
                    && let Some(stem) = tail.strip_suffix(".json")
                    && let Some(bytes) = read_file(&path)
                    && let Ok(val) = serde_json::from_slice::<Value>(&bytes)
                {
                    lib.models.insert(format!("{ns}:{stem}"), val);
                }
            }
        }
        lib
    }

    /// Resolves every block model's `parent` chain and collects all referenced texture IDs.
    pub fn resolve_all_and_collect_textures(&mut self) -> BTreeSet<String> {
        let keys: Vec<String> = self.models.keys().cloned().collect();
        let mut tex_set = BTreeSet::new();
        for key in keys {
            let resolved = self.resolve_model(&key, 0);
            for el in &resolved.elements {
                for face in &el.faces {
                    if let Some(tex) = resolve_tex_var(&face.texture, &resolved.textures)
                        && !tex.starts_with('#')
                    {
                        tex_set.insert(normalize_texture_id(&tex));
                    }
                }
            }
            self.resolved_models.insert(key, resolved);
        }
        // Always include fluid textures even though vanilla water/lava models omit `elements`.
        for extra in [
            "minecraft:block/water_still",
            "minecraft:block/water_flow",
            "minecraft:block/lava_still",
            "minecraft:block/lava_flow",
        ] {
            tex_set.insert(extra.to_owned());
        }
        tex_set
    }

    fn resolve_model(&self, model_id: &str, depth: usize) -> ResolvedModel {
        if depth > 16 {
            return ResolvedModel::default();
        }
        let norm = normalize_model_id(model_id);
        let Some(json) = self.models.get(&norm) else {
            return ResolvedModel::default();
        };
        let mut out = if let Some(parent) = json.get("parent").and_then(Value::as_str) {
            self.resolve_model(parent, depth + 1)
        } else {
            ResolvedModel::default()
        };
        if let Some(tex_obj) = json.get("textures").and_then(Value::as_object) {
            for (k, v) in tex_obj {
                if let Some(s) = v.as_str() {
                    out.textures.insert(k.clone(), s.to_owned());
                }
            }
        }
        if let Some(els) = json.get("elements").and_then(Value::as_array) {
            out.elements.clear();
            for el in els {
                if let Some(parsed) = parse_element(el) {
                    out.elements.push(parsed);
                }
            }
        }
        out
    }

    /// Compiles a single Minecraft blockstate string (e.g. `"minecraft:oak_stairs[facing=north,half=bottom]"`)
    /// against `atlas`, using `fallback_rgb` if the blockstate is absent from the resource pack.
    #[must_use]
    pub fn compile_state(
        &self,
        state_text: &str,
        fallback_rgb: Option<[u8; 3]>,
        atlas: &TextureAtlas,
    ) -> CompiledBlock {
        let (raw_block, props) = split_state_text(state_text);
        let block_id = normalize_block_id(raw_block);
        let short = block_id.strip_prefix("minecraft:").unwrap_or(&block_id);

        if matches!(
            short,
            "air" | "cave_air" | "void_air" | "barrier" | "structure_void" | "light"
        ) {
            return CompiledBlock::air();
        }
        if short == "water" {
            let level = props
                .get("level")
                .and_then(|s| s.parse::<u8>().ok())
                .unwrap_or(0)
                .min(7);
            return CompiledBlock::fluid(FluidKind::Water, level);
        }
        if short == "lava" {
            let level = props
                .get("level")
                .and_then(|s| s.parse::<u8>().ok())
                .unwrap_or(0)
                .min(7);
            return CompiledBlock::fluid(FluidKind::Lava, level);
        }

        let Some(bs_json) = self.blockstates.get(&block_id) else {
            return match fallback_rgb {
                Some(rgb) => CompiledBlock::fallback_cube(rgb),
                None => CompiledBlock::air(),
            };
        };

        let mut applies: Vec<(String, i32, i32, bool)> = Vec::new();
        if let Some(variants) = bs_json.get("variants").and_then(Value::as_object) {
            if let Some(chosen) = match_variant(variants, &props) {
                applies.push(chosen);
            }
        } else if let Some(parts) = bs_json.get("multipart").and_then(Value::as_array) {
            for part in parts {
                let matches = part
                    .get("when")
                    .map(|w| eval_multipart_when(w, &props))
                    .unwrap_or(true);
                if matches
                    && let Some(apply_val) = part.get("apply")
                    && let Some(chosen) = pick_apply(apply_val)
                {
                    applies.push(chosen);
                }
            }
        }

        if applies.is_empty() {
            return match fallback_rgb {
                Some(rgb) => CompiledBlock::fallback_cube(rgb),
                None => CompiledBlock::air(),
            };
        }

        let mut quads = Vec::new();
        let block_tint_override = fixed_tint_for_block(short);

        for (model_ref, rx, ry, uvlock) in applies {
            let norm_model = normalize_model_id(&model_ref);
            let Some(resolved) = self.resolved_models.get(&norm_model) else {
                continue;
            };
            bake_model_applies(
                resolved,
                rx,
                ry,
                uvlock,
                block_tint_override,
                atlas,
                &mut quads,
            );
        }

        if quads.is_empty() {
            return match fallback_rgb {
                Some(rgb) => CompiledBlock::fallback_cube(rgb),
                None => CompiledBlock::air(),
            };
        }

        let is_leaf = short.ends_with("_leaves");
        let is_snow_layer = short == "snow";
        let (is_full_opaque, greedy_tiles, remaining_quads) =
            detect_full_opaque_cube(quads, short);

        CompiledBlock {
            is_air: false,
            fluid: None,
            fluid_level: 0,
            is_full_opaque_cube: is_full_opaque,
            is_leaf,
            is_snow_layer,
            greedy_tiles,
            quads: remaining_quads,
            fallback_rgb,
        }
    }
}

type GreedyCubeTiles = [(u16, TintKind, bool); 6];

fn detect_full_opaque_cube(
    quads: Vec<BakedQuad>,
    short_name: &str,
) -> (bool, Option<GreedyCubeTiles>, Vec<BakedQuad>) {
    if short_name.contains("glass") || short_name == "ice" {
        return (false, None, quads);
    }
    let mut tiles = [(0u16, TintKind::None, false); 6];
    let mut seen = [false; 6];
    let mut extra = Vec::new();
    let mut has_translucent = false;

    for q in &quads {
        if q.bucket == RenderBucket::Translucent {
            has_translucent = true;
            break;
        }
    }
    if has_translucent {
        return (false, None, quads);
    }

    for q in quads {
        let d = usize::from(q.face_dir);
        if q.bucket == RenderBucket::Opaque && is_unit_face(&q) && !seen[d] {
            seen[d] = true;
            tiles[d] = (q.tile_id, q.tint, q.emissive);
        } else {
            extra.push(q);
        }
    }
    if seen.iter().all(|&s| s) {
        if extra.is_empty() || short_name == "grass_block" || short_name == "podzol" || short_name == "mycelium" {
            // Keep opaque 6 base faces in greedy_tiles; emit remaining cutout overlay faces separately!
            (true, Some(tiles), extra)
        } else {
            // Re-assemble full quad list for complex multi-element full cubes
            let mut back = extra;
            for (dir, (tile_id, tint, emissive)) in tiles.into_iter().enumerate() {
                let (pos, uv) = make_element_face([0.0, 0.0, 0.0], [16.0, 16.0, 16.0], dir as u8, None, 0);
                back.push(BakedQuad {
                    pos: pos.map(|p| [p[0] / 16.0, p[1] / 16.0, p[2] / 16.0]),
                    uv,
                    face_dir: dir as u8,
                    cullface: Some(dir as u8),
                    tile_id,
                    bucket: RenderBucket::Opaque,
                    tint,
                    emissive,
                });
            }
            (true, None, back)
        }
    } else {
        // Non-full cube: reconstruct quads untouched
        let mut back = extra;
        for (dir, (tile_id, tint, emissive)) in tiles.into_iter().enumerate() {
            if seen[dir] {
                let (pos, uv) = make_element_face([0.0, 0.0, 0.0], [16.0, 16.0, 16.0], dir as u8, None, 0);
                back.push(BakedQuad {
                    pos: pos.map(|p| [p[0] / 16.0, p[1] / 16.0, p[2] / 16.0]),
                    uv,
                    face_dir: dir as u8,
                    cullface: Some(dir as u8),
                    tile_id,
                    bucket: RenderBucket::Opaque,
                    tint,
                    emissive,
                });
            }
        }
        (false, None, back)
    }
}

fn is_unit_face(q: &BakedQuad) -> bool {
    let eps = 0.002f32;
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut min_z = f32::INFINITY;
    let mut max_z = f32::NEG_INFINITY;
    for p in &q.pos {
        min_x = min_x.min(p[0]);
        max_x = max_x.max(p[0]);
        min_y = min_y.min(p[1]);
        max_y = max_y.max(p[1]);
        min_z = min_z.min(p[2]);
        max_z = max_z.max(p[2]);
    }
    let span_x = (max_x - min_x) > 1.0 - eps;
    let span_y = (max_y - min_y) > 1.0 - eps;
    let span_z = (max_z - min_z) > 1.0 - eps;
    match q.face_dir {
        DIR_UP => (min_y - 1.0).abs() < eps && span_x && span_z,
        DIR_DOWN => min_y.abs() < eps && span_x && span_z,
        DIR_NORTH => min_z.abs() < eps && span_x && span_y,
        DIR_SOUTH => (min_z - 1.0).abs() < eps && span_x && span_y,
        DIR_WEST => min_x.abs() < eps && span_y && span_z,
        DIR_EAST => (min_x - 1.0).abs() < eps && span_y && span_z,
        _ => false,
    }
}

fn bake_model_applies(
    model: &ResolvedModel,
    var_x: i32,
    var_y: i32,
    uvlock: bool,
    tint_override: Option<TintKind>,
    atlas: &TextureAtlas,
    out: &mut Vec<BakedQuad>,
) {
    for el in &model.elements {
        for face in &el.faces {
            let Some(tex_id) = resolve_tex_var(&face.texture, &model.textures) else {
                continue;
            };
            let Some(tile_id) = atlas.get_tile_id(&tex_id) else {
                continue;
            };
            let bucket = atlas.tile_bucket(tile_id);
            let emissive = atlas.tile_emissive(tile_id);

            let (mut pos, mut uv) = make_element_face(el.from, el.to, face.dir, face.uv, face.rotation_deg);

            // Apply element-local rotation (e.g. cross flowers ±45°, rails, torches).
            if let Some(ref rot) = el.rotation {
                for p in &mut pos {
                    *p = rotate_element_point(*p, rot);
                }
            }

            // Apply blockstate variant x, y rotations (multiples of 90°).
            let mut face_dir = face.dir;
            let mut cullface = face.cullface;
            if var_x != 0 {
                let steps = ((var_x / 90).rem_euclid(4)) as usize;
                for _ in 0..steps {
                    for p in &mut pos {
                        *p = rot90_x(*p);
                    }
                    face_dir = rot90_x_dir(face_dir);
                    cullface = cullface.map(rot90_x_dir);
                }
                if uvlock && matches!(face_dir, DIR_UP | DIR_DOWN | DIR_NORTH | DIR_SOUTH) {
                    // Keep textures upright under X rotation where applicable.
                    uv = rotate_uv_quad(uv, (steps * 90) as i32);
                }
            }
            if var_y != 0 {
                let steps = ((var_y / 90).rem_euclid(4)) as usize;
                for _ in 0..steps {
                    for p in &mut pos {
                        *p = rot90_y(*p);
                    }
                    face_dir = rot90_y_dir(face_dir);
                    cullface = cullface.map(rot90_y_dir);
                }
                if uvlock && matches!(face_dir, DIR_UP | DIR_DOWN) {
                    uv = rotate_uv_quad(uv, (steps * 90) as i32);
                }
            }

            // Convert 0..16 model units into 0..1 block space.
            for p in &mut pos {
                p[0] /= 16.0;
                p[1] /= 16.0;
                p[2] /= 16.0;
            }

            let tint = if let Some(ov) = tint_override {
                if face.tintindex.is_some() {
                    ov
                } else {
                    TintKind::None
                }
            } else if face.tintindex.is_some() {
                if tex_id.contains("leaves") || tex_id.contains("vine") {
                    TintKind::Foliage
                } else if tex_id.contains("water") {
                    TintKind::Water
                } else if tex_id.contains("redstone") {
                    TintKind::Redstone
                } else {
                    TintKind::Grass
                }
            } else {
                TintKind::None
            };

            out.push(BakedQuad {
                pos,
                uv,
                face_dir,
                cullface,
                tile_id,
                bucket,
                tint,
                emissive,
            });
        }
    }
}

fn fixed_tint_for_block(short: &str) -> Option<TintKind> {
    match short {
        "spruce_leaves" => Some(TintKind::Spruce),
        "birch_leaves" => Some(TintKind::Birch),
        "lily_pad" => Some(TintKind::Lily),
        "redstone_wire" => Some(TintKind::Redstone),
        s if s.ends_with("_leaves") || s == "vine" || s == "sugar_cane" => {
            if matches!(s, "cherry_leaves" | "azalea_leaves" | "flowering_azalea_leaves") {
                Some(TintKind::None)
            } else {
                Some(TintKind::Foliage)
            }
        }
        "grass_block" | "short_grass" | "tall_grass" | "fern" | "large_fern" | "bush"
        | "pink_petals" => Some(TintKind::Grass),
        _ => None,
    }
}

fn make_element_face(
    from: [f32; 3],
    to: [f32; 3],
    dir: u8,
    explicit_uv: Option<[f32; 4]>,
    rot_deg: i32,
) -> ([[f32; 3]; 4], [[f32; 2]; 4]) {
    let (x0, y0, z0) = (from[0], from[1], from[2]);
    let (x1, y1, z1) = (to[0], to[1], to[2]);
    let pos = match dir {
        DIR_UP => [[x0, y1, z0], [x0, y1, z1], [x1, y1, z1], [x1, y1, z0]],
        DIR_DOWN => [[x0, y0, z1], [x0, y0, z0], [x1, y0, z0], [x1, y0, z1]],
        DIR_NORTH => [[x1, y1, z0], [x1, y0, z0], [x0, y0, z0], [x0, y1, z0]],
        DIR_SOUTH => [[x0, y1, z1], [x0, y0, z1], [x1, y0, z1], [x1, y1, z1]],
        DIR_WEST => [[x0, y1, z0], [x0, y0, z0], [x0, y0, z1], [x0, y1, z1]],
        _ => [[x1, y1, z1], [x1, y0, z1], [x1, y0, z0], [x1, y1, z0]], // EAST
    };
    let [u0, v0, u1, v1] = explicit_uv.unwrap_or(match dir {
        DIR_UP => [x0, z0, x1, z1],
        DIR_DOWN => [x0, 16.0 - z1, x1, 16.0 - z0],
        DIR_NORTH => [16.0 - x1, 16.0 - y1, 16.0 - x0, 16.0 - y0],
        DIR_SOUTH => [x0, 16.0 - y1, x1, 16.0 - y0],
        DIR_WEST => [z0, 16.0 - y1, z1, 16.0 - y0],
        _ => [16.0 - z1, 16.0 - y1, 16.0 - z0, 16.0 - y0],
    });
    let uv = [[u0, v0], [u0, v1], [u1, v1], [u1, v0]];
    (pos, rotate_uv_quad(uv, rot_deg))
}

fn rotate_uv_quad(uv: [[f32; 2]; 4], rot_deg: i32) -> [[f32; 2]; 4] {
    match (rot_deg / 90).rem_euclid(4) {
        1 => [uv[3], uv[0], uv[1], uv[2]],
        2 => [uv[2], uv[3], uv[0], uv[1]],
        3 => [uv[1], uv[2], uv[3], uv[0]],
        _ => uv,
    }
}

fn rotate_element_point(p: [f32; 3], rot: &ElementRotation) -> [f32; 3] {
    let rad = rot.angle_deg.to_radians();
    let (s, c) = rad.sin_cos();
    let mut d = [
        p[0] - rot.origin[0],
        p[1] - rot.origin[1],
        p[2] - rot.origin[2],
    ];
    let scale = if rot.rescale && c.abs() > 0.01 {
        1.0 / c.abs()
    } else {
        1.0
    };
    match rot.axis {
        0 => {
            let y = d[1] * c - d[2] * s;
            let z = d[1] * s + d[2] * c;
            d[1] = y * scale;
            d[2] = z * scale;
        }
        1 => {
            let x = d[0] * c + d[2] * s;
            let z = -d[0] * s + d[2] * c;
            d[0] = x * scale;
            d[2] = z * scale;
        }
        _ => {
            let x = d[0] * c - d[1] * s;
            let y = d[0] * s + d[1] * c;
            d[0] = x * scale;
            d[1] = y * scale;
        }
    }
    [
        d[0] + rot.origin[0],
        d[1] + rot.origin[1],
        d[2] + rot.origin[2],
    ]
}

// Minecraft blockstate X rotation: +90 deg clockwise around +X centered at (8,8,8).
#[inline]
fn rot90_x(p: [f32; 3]) -> [f32; 3] {
    [p[0], 16.0 - p[2], p[1]]
}

#[inline]
fn rot90_y(p: [f32; 3]) -> [f32; 3] {
    [16.0 - p[2], p[1], p[0]]
}

const fn rot90_x_dir(d: u8) -> u8 {
    match d {
        DIR_UP => DIR_SOUTH,
        DIR_SOUTH => DIR_DOWN,
        DIR_DOWN => DIR_NORTH,
        DIR_NORTH => DIR_UP,
        other => other,
    }
}

const fn rot90_y_dir(d: u8) -> u8 {
    match d {
        DIR_NORTH => DIR_EAST,
        DIR_EAST => DIR_SOUTH,
        DIR_SOUTH => DIR_WEST,
        DIR_WEST => DIR_NORTH,
        other => other,
    }
}

fn parse_element(val: &Value) -> Option<RawElement> {
    let from = parse_vec3(val.get("from")?)?;
    let to = parse_vec3(val.get("to")?)?;
    let rotation = val.get("rotation").and_then(|r| {
        let origin = parse_vec3(r.get("origin")?)?;
        let axis = match r.get("axis")?.as_str()? {
            "x" => 0,
            "y" => 1,
            "z" => 2,
            _ => return None,
        };
        let angle_deg = r.get("angle")?.as_f64()? as f32;
        let rescale = r.get("rescale").and_then(Value::as_bool).unwrap_or(false);
        Some(ElementRotation {
            origin,
            axis,
            angle_deg,
            rescale,
        })
    });
    let mut faces = Vec::new();
    if let Some(fobj) = val.get("faces").and_then(Value::as_object) {
        for (name, fval) in fobj {
            let Some(dir) = parse_dir_name(name) else {
                continue;
            };
            let Some(texture) = fval.get("texture").and_then(Value::as_str) else {
                continue;
            };
            let uv = fval.get("uv").and_then(parse_vec4);
            let rotation_deg = fval
                .get("rotation")
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32;
            let cullface = fval
                .get("cullface")
                .and_then(Value::as_str)
                .and_then(parse_dir_name);
            let tintindex = fval
                .get("tintindex")
                .and_then(Value::as_i64)
                .map(|v| v as i32);
            faces.push(RawFace {
                dir,
                uv,
                rotation_deg,
                texture: texture.to_owned(),
                cullface,
                tintindex,
            });
        }
    }
    Some(RawElement {
        from,
        to,
        rotation,
        faces,
    })
}

fn parse_dir_name(s: &str) -> Option<u8> {
    match s {
        "up" => Some(DIR_UP),
        "down" => Some(DIR_DOWN),
        "north" => Some(DIR_NORTH),
        "south" => Some(DIR_SOUTH),
        "west" => Some(DIR_WEST),
        "east" => Some(DIR_EAST),
        _ => None,
    }
}

fn parse_vec3(v: &Value) -> Option<[f32; 3]> {
    let a = v.as_array()?;
    if a.len() != 3 {
        return None;
    }
    Some([
        a[0].as_f64()? as f32,
        a[1].as_f64()? as f32,
        a[2].as_f64()? as f32,
    ])
}

fn parse_vec4(v: &Value) -> Option<[f32; 4]> {
    let a = v.as_array()?;
    if a.len() != 4 {
        return None;
    }
    Some([
        a[0].as_f64()? as f32,
        a[1].as_f64()? as f32,
        a[2].as_f64()? as f32,
        a[3].as_f64()? as f32,
    ])
}

fn resolve_tex_var<'a>(mut raw: &'a str, table: &'a HashMap<String, String>) -> Option<String> {
    for _ in 0..8 {
        if let Some(var) = raw.strip_prefix('#') {
            raw = table.get(var)?.as_str();
        } else {
            return Some(raw.to_owned());
        }
    }
    None
}

fn match_variant(
    variants: &serde_json::Map<String, Value>,
    props: &BTreeMap<String, String>,
) -> Option<(String, i32, i32, bool)> {
    if let Some(v) = variants.get("") {
        return pick_apply(v);
    }
    // Find exact match where every condition key=val in the variant selector holds in `props`.
    for (selector, val) in variants {
        let mut ok = true;
        for part in selector.split(',') {
            let Some((k, expected)) = part.split_once('=') else {
                ok = false;
                break;
            };
            if props.get(k).map(String::as_str) != Some(expected) {
                ok = false;
                break;
            }
        }
        if ok {
            return pick_apply(val);
        }
    }
    // Fallback to first variant entry so partially mismatched future blockstates still render.
    variants.values().next().and_then(pick_apply)
}

fn eval_multipart_when(when: &Value, props: &BTreeMap<String, String>) -> bool {
    let Some(obj) = when.as_object() else {
        return true;
    };
    if let Some(or_arr) = obj.get("OR").and_then(Value::as_array) {
        return or_arr.iter().any(|sub| eval_multipart_when(sub, props));
    }
    if let Some(and_arr) = obj.get("AND").and_then(Value::as_array) {
        return and_arr.iter().all(|sub| eval_multipart_when(sub, props));
    }
    for (k, v) in obj {
        let actual = props.get(k).map(String::as_str).unwrap_or("");
        let cond_str = match v {
            Value::String(s) => s.clone(),
            Value::Bool(b) => b.to_string(),
            Value::Number(n) => n.to_string(),
            _ => return false,
        };
        if !cond_str.split('|').any(|cand| cand == actual) {
            return false;
        }
    }
    true
}

fn pick_apply(val: &Value) -> Option<(String, i32, i32, bool)> {
    let obj = if let Some(arr) = val.as_array() {
        arr.first()?.as_object()?
    } else {
        val.as_object()?
    };
    let model = obj.get("model")?.as_str()?.to_owned();
    let x = obj.get("x").and_then(Value::as_i64).unwrap_or(0) as i32;
    let y = obj.get("y").and_then(Value::as_i64).unwrap_or(0) as i32;
    let uvlock = obj.get("uvlock").and_then(Value::as_bool).unwrap_or(false);
    Some((model, x, y, uvlock))
}

fn split_state_text(text: &str) -> (&str, BTreeMap<String, String>) {
    let (block, rest) = text.split_once('[').unwrap_or((text, ""));
    let mut props = BTreeMap::new();
    for pair in rest.trim_end_matches(']').split(',') {
        if let Some((k, v)) = pair.split_once('=') {
            props.insert(k.trim().to_owned(), v.trim().to_owned());
        }
    }
    (block.trim(), props)
}
