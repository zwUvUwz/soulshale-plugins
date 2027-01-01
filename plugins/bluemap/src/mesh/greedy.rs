//! Greedy-meshing, cave-culling, vertex-AO, fluid, and custom block-model compiler
//! turning a chunk block/biome volume into a compact [`B3mMesh`].

use std::sync::Arc;

use crate::assets::atlas::{RenderBucket, TextureAtlas, TintKind};
use crate::assets::models::{
    CompiledBlock, DIR_DOWN, DIR_EAST, DIR_NORMALS, DIR_NORTH, DIR_SOUTH, DIR_UP, DIR_WEST,
    FluidKind,
};
use crate::mesh::b3m::{B3M_DEFAULT_MIN_Y, B3mMesh, B3mVertex};

/// Max greedy quad span in blocks (`15 * 16 = 240 <= u8::MAX`, preventing UV byte overflow).
pub const MAX_GREEDY_SPAN: usize = 15;

/// Self-contained chunk block/biome volume ready for pure-Rust meshing (no Soulshale ctx needed,
/// making it 100% unit-testable and runnable off the world tick thread).
#[derive(Debug)]
pub struct ChunkVolume {
    pub cx: i32,
    pub cz: i32,
    pub min_y: i32,
    /// Number of vertical blocks (`height = sections * 16`, must be multiple of 16).
    pub height: i32,
    /// Palette of compiled blocks (`index = palette_id`).
    pub palette: Vec<Arc<CompiledBlock>>,
    /// Palette indices per block (`((y - min_y) * 16 + z) * 16 + x`).
    pub blocks: Vec<u16>,
    /// Biome name palette (e.g. `"minecraft:plains"`).
    pub biome_palette: Vec<String>,
    /// Biome palette index per `4×4×4` cell (`((cy) * 4 + cz) * 4 + cx`).
    pub biome_cells: Vec<u16>,
}

impl ChunkVolume {
    /// Creates an air-filled volume spanning `min_y..min_y+height`.
    #[must_use]
    pub fn new_air(cx: i32, cz: i32, min_y: i32, height: i32) -> Self {
        let h = height.max(16);
        let n_blocks = (h as usize) * 256;
        let n_cells = ((h / 4) as usize) * 16;
        Self {
            cx,
            cz,
            min_y,
            height: h,
            palette: vec![Arc::new(CompiledBlock::air())],
            blocks: vec![0; n_blocks],
            biome_palette: vec!["minecraft:plains".to_owned()],
            biome_cells: vec![0; n_cells],
        }
    }

    #[inline]
    fn idx(&self, x: i32, y: i32, z: i32) -> Option<usize> {
        if !(0..16).contains(&x) || !(0..16).contains(&z) {
            return None;
        }
        let ry = y - self.min_y;
        if ry < 0 || ry >= self.height {
            return None;
        }
        Some(((ry as usize) << 8) | ((z as usize) << 4) | (x as usize))
    }

    /// Sets a block state by palette index if in bounds.
    pub fn set_block(&mut self, x: i32, y: i32, z: i32, pal_idx: u16) {
        if let Some(i) = self.idx(x, y, z) {
            self.blocks[i] = pal_idx;
        }
    }

    #[inline]
    fn block_at(&self, x: i32, y: i32, z: i32) -> Option<&CompiledBlock> {
        let i = self.idx(x, y, z)?;
        let pid = usize::from(self.blocks[i]);
        self.palette.get(pid).map(Arc::as_ref)
    }

    #[inline]
    fn is_opaque_at(&self, x: i32, y: i32, z: i32) -> bool {
        self.block_at(x, y, z)
            .is_some_and(|b| b.is_full_opaque_cube)
    }

    #[inline]
    fn biome_at(&self, x: i32, y: i32, z: i32) -> &str {
        let ry = (y - self.min_y).clamp(0, self.height - 1);
        let cell = (((ry >> 2) as usize) << 4)
            | (((z.clamp(0, 15) >> 2) as usize) << 2)
            | ((x.clamp(0, 15) >> 2) as usize);
        let pid = self.biome_cells.get(cell).copied().unwrap_or(0) as usize;
        self.biome_palette
            .get(pid)
            .map(String::as_str)
            .unwrap_or("minecraft:plains")
    }
}

/// Statistics returned by [`mesh_chunk_volume`].
#[derive(Debug, Clone, Copy, Default)]
pub struct ChunkMeshStats {
    pub naive_faces: u64,
    pub emitted_quads: u64,
    pub cave_culled_faces: u64,
    pub greedy_merged_quads: u64,
}

/// Compiles a [`ChunkVolume`] into a compact chunk-local [`B3mMesh`] using greedy merging
/// (for coplanar `FullOpaqueCube` faces), cave culling, vertex AO, fluids, and custom models.
#[must_use]
pub fn mesh_chunk_volume(
    vol: &ChunkVolume,
    atlas: &TextureAtlas,
    remove_caves_below_y: i32,
    max_y_clip: Option<i32>,
) -> (B3mMesh, ChunkMeshStats) {
    let mut mesh = B3mMesh::new(B3M_DEFAULT_MIN_Y);
    let mut stats = ChunkMeshStats::default();
    let max_y = max_y_clip
        .map(|cap| (vol.min_y + vol.height).min(cap))
        .unwrap_or(vol.min_y + vol.height);

    let water_still = atlas
        .get_tile_id("minecraft:block/water_still")
        .unwrap_or(0);
    let water_flow = atlas
        .get_tile_id("minecraft:block/water_flow")
        .unwrap_or(water_still);
    let lava_still = atlas.get_tile_id("minecraft:block/lava_still").unwrap_or(0);

    // Precompute column highest opaque block Y for fast sky-light / cave culling heuristic.
    let mut top_opaque = [i32::MIN; 256];
    for z in 0..16 {
        for x in 0..16 {
            for y in (vol.min_y..max_y).rev() {
                if vol.is_opaque_at(x, y, z) {
                    top_opaque[(z * 16 + x) as usize] = y;
                    break;
                }
            }
        }
    }

    let sky_level = |x: i32, y: i32, z: i32| -> u8 {
        if !(0..16).contains(&x) || !(0..16).contains(&z) {
            // Chunk outer wall: assume sky if above remove_caves_below_y.
            return if y >= remove_caves_below_y { 6 } else { 2 };
        }
        let top = top_opaque[(z * 16 + x) as usize];
        if y >= top {
            return 7;
        }
        // Check if neighboring column opens to sky within 1 block (overhangs, trees, steps).
        let mut best_diff = top - y;
        for (nx, nz) in [(x - 1, z), (x + 1, z), (x, z - 1), (x, z + 1)] {
            if (0..16).contains(&nx) && (0..16).contains(&nz) {
                let ntop = top_opaque[(nz * 16 + nx) as usize];
                best_diff = best_diff.min((ntop - y).max(0));
            }
        }
        if best_diff <= 2 {
            6
        } else if best_diff <= 6 {
            4
        } else if best_diff <= 12 {
            2
        } else {
            0
        }
    };

    // 1. Greedy-merge pass for coplanar `FullOpaqueCube` faces along all 6 directions.
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct GreedyKey {
        tile_id: u16,
        tint_idx: u8,
        ao: [u8; 4],
        sky: u8,
    }

    // Track per-direction slice height/depth bounds using compact 16×16 masks.
    let mut active_slices = vec![None::<GreedyKey>; 256];
    let mut used = [false; 256];

    let cull_deep = remove_caves_below_y > -1000;
    // Direction 0/1: horizontal slices `y = vol.min_y..max_y`, plane `(u=x, v=z)`
    for dir in [DIR_UP, DIR_DOWN] {
        let ny_off = DIR_NORMALS[usize::from(dir)][1];
        for y in vol.min_y..max_y {
            if dir == DIR_DOWN && y == vol.min_y {
                continue; // Bottom world floor is never visible
            }
            active_slices.fill(None);
            let mut any = false;
            for v in 0..16 {
                for u in 0..16 {
                    let (x, z) = (u as i32, v as i32);
                    let Some(blk) = vol.block_at(x, y, z) else {
                        continue;
                    };
                    let Some(gtiles) = blk.greedy_tiles else {
                        continue;
                    };
                    if vol.is_opaque_at(x, y + ny_off, z) {
                        continue;
                    }
                    // When fast-leaves makes leaves opaque, still skip top face under snow layers.
                    if blk.is_leaf && dir == DIR_UP && vol.block_at(x, y + 1, z).is_some_and(|nb| nb.is_snow_layer) {
                        continue;
                    }
                    stats.naive_faces += 1;
                    let (_, tint_kind, emissive) = gtiles[usize::from(dir)];
                    let sky = if emissive {
                        7
                    } else {
                        sky_level(x, y + ny_off, z)
                    };
                    if !emissive && cull_deep && sky == 0 {
                        stats.cave_culled_faces += 1;
                        continue;
                    }
                    let (tile_id, _, _) = gtiles[usize::from(dir)];
                    let tint_rgb = if let Some(fb) = blk.fallback_rgb {
                        fb
                    } else {
                        atlas.biome_tint(vol.biome_at(x, y, z), tint_kind)
                    };
                    let tint_idx = mesh.intern_tint(tint_rgb);
                    let ao = compute_face_ao(vol, x, y, z, dir);
                    active_slices[v * 16 + u] = Some(GreedyKey {
                        tile_id,
                        tint_idx,
                        ao,
                        sky,
                    });
                    any = true;
                }
            }
            if !any {
                continue;
            }
            used.fill(false);
            for v in 0..16 {
                for u in 0..16 {
                    let idx = v * 16 + u;
                    if used[idx] {
                        continue;
                    }
                    let Some(key) = active_slices[idx] else {
                        continue;
                    };
                    let mut w = 1usize;
                    while u + w < 16
                        && w < MAX_GREEDY_SPAN
                        && !used[v * 16 + u + w]
                        && active_slices[v * 16 + u + w] == Some(key)
                    {
                        w += 1;
                    }
                    let mut h = 1usize;
                    'grow: while v + h < 16 && h < MAX_GREEDY_SPAN {
                        for k in 0..w {
                            let ci = (v + h) * 16 + u + k;
                            if used[ci] || active_slices[ci] != Some(key) {
                                break 'grow;
                            }
                        }
                        h += 1;
                    }
                    for dv in 0..h {
                        for du in 0..w {
                            used[(v + dv) * 16 + u + du] = true;
                        }
                    }
                    emit_greedy_y_quad(
                        &mut mesh,
                        dir,
                        u as i32,
                        y,
                        v as i32,
                        w as u16,
                        h as u16,
                        key.tile_id,
                        key.ao,
                        key.sky,
                        key.tint_idx,
                    );
                    stats.emitted_quads += 1;
                    if w * h > 1 {
                        stats.greedy_merged_quads += 1;
                    }
                }
            }
        }
    }

    // Direction 2/3 (NORTH/SOUTH): slices `z = 0..16`, plane `(u=x, v=y)` in vertical blocks.
    // To stay simple and bounded, scan per 16-block vertical section so UV height <= 15.
    for dir in [DIR_NORTH, DIR_SOUTH] {
        let nz_off = DIR_NORMALS[usize::from(dir)][2];
        for z in 0..16 {
            let mut sec_y = vol.min_y;
            while sec_y < max_y {
                let slice_h = (max_y - sec_y).min(16) as usize;
                active_slices.fill(None);
                let mut any = false;
                for v in 0..slice_h {
                    let y = sec_y + v as i32;
                    for u in 0..16 {
                        let x = u as i32;
                        let Some(blk) = vol.block_at(x, y, z) else {
                            continue;
                        };
                        let Some(gtiles) = blk.greedy_tiles else {
                            continue;
                        };
                        if vol.is_opaque_at(x, y, z + nz_off) {
                            continue;
                        }
                        stats.naive_faces += 1;
                        let (tile_id, tint_kind, emissive) = gtiles[usize::from(dir)];
                        let sky = if emissive {
                            7
                        } else {
                            sky_level(x, y, z + nz_off)
                        };
                        if !emissive && cull_deep && sky == 0 {
                            stats.cave_culled_faces += 1;
                            continue;
                        }
                        let tint_rgb = if let Some(fb) = blk.fallback_rgb {
                            fb
                        } else {
                            atlas.biome_tint(vol.biome_at(x, y, z), tint_kind)
                        };
                        let tint_idx = mesh.intern_tint(tint_rgb);
                        let ao = compute_face_ao(vol, x, y, z, dir);
                        active_slices[v * 16 + u] = Some(GreedyKey {
                            tile_id,
                            tint_idx,
                            ao,
                            sky,
                        });
                        any = true;
                    }
                }
                if any {
                    used.fill(false);
                    for v in 0..slice_h {
                        for u in 0..16 {
                            let idx = v * 16 + u;
                            if used[idx] {
                                continue;
                            }
                            let Some(key) = active_slices[idx] else {
                                continue;
                            };
                            let mut w = 1usize;
                            while u + w < 16
                                && w < MAX_GREEDY_SPAN
                                && !used[v * 16 + u + w]
                                && active_slices[v * 16 + u + w] == Some(key)
                            {
                                w += 1;
                            }
                            let mut h = 1usize;
                            'grow_z: while v + h < slice_h && h < MAX_GREEDY_SPAN {
                                for k in 0..w {
                                    let ci = (v + h) * 16 + u + k;
                                    if used[ci] || active_slices[ci] != Some(key) {
                                        break 'grow_z;
                                    }
                                }
                                h += 1;
                            }
                            for dv in 0..h {
                                for du in 0..w {
                                    used[(v + dv) * 16 + u + du] = true;
                                }
                            }
                            emit_greedy_z_quad(
                                &mut mesh,
                                dir,
                                u as i32,
                                sec_y + v as i32,
                                z,
                                w as u16,
                                h as u16,
                                key.tile_id,
                                key.ao,
                                key.sky,
                                key.tint_idx,
                            );
                            stats.emitted_quads += 1;
                            if w * h > 1 {
                                stats.greedy_merged_quads += 1;
                            }
                        }
                    }
                }
                sec_y += 16;
            }
        }
    }

    // Direction 4/5 (WEST/EAST): slices `x = 0..16`, plane `(u=z, v=y)`.
    for dir in [DIR_WEST, DIR_EAST] {
        let nx_off = DIR_NORMALS[usize::from(dir)][0];
        for x in 0..16 {
            let mut sec_y = vol.min_y;
            while sec_y < max_y {
                let slice_h = (max_y - sec_y).min(16) as usize;
                active_slices.fill(None);
                let mut any = false;
                for v in 0..slice_h {
                    let y = sec_y + v as i32;
                    for u in 0..16 {
                        let z = u as i32;
                        let Some(blk) = vol.block_at(x, y, z) else {
                            continue;
                        };
                        let Some(gtiles) = blk.greedy_tiles else {
                            continue;
                        };
                        if vol.is_opaque_at(x + nx_off, y, z) {
                            continue;
                        }
                        stats.naive_faces += 1;
                        let (tile_id, tint_kind, emissive) = gtiles[usize::from(dir)];
                        let sky = if emissive {
                            7
                        } else {
                            sky_level(x + nx_off, y, z)
                        };
                        if !emissive && cull_deep && sky == 0 {
                            stats.cave_culled_faces += 1;
                            continue;
                        }
                        let tint_rgb = if let Some(fb) = blk.fallback_rgb {
                            fb
                        } else {
                            atlas.biome_tint(vol.biome_at(x, y, z), tint_kind)
                        };
                        let tint_idx = mesh.intern_tint(tint_rgb);
                        let ao = compute_face_ao(vol, x, y, z, dir);
                        active_slices[v * 16 + u] = Some(GreedyKey {
                            tile_id,
                            tint_idx,
                            ao,
                            sky,
                        });
                        any = true;
                    }
                }
                if any {
                    used.fill(false);
                    for v in 0..slice_h {
                        for u in 0..16 {
                            let idx = v * 16 + u;
                            if used[idx] {
                                continue;
                            }
                            let Some(key) = active_slices[idx] else {
                                continue;
                            };
                            let mut w = 1usize;
                            while u + w < 16
                                && w < MAX_GREEDY_SPAN
                                && !used[v * 16 + u + w]
                                && active_slices[v * 16 + u + w] == Some(key)
                            {
                                w += 1;
                            }
                            let mut h = 1usize;
                            'grow_x: while v + h < slice_h && h < MAX_GREEDY_SPAN {
                                for k in 0..w {
                                    let ci = (v + h) * 16 + u + k;
                                    if used[ci] || active_slices[ci] != Some(key) {
                                        break 'grow_x;
                                    }
                                }
                                h += 1;
                            }
                            for dv in 0..h {
                                for du in 0..w {
                                    used[(v + dv) * 16 + u + du] = true;
                                }
                            }
                            emit_greedy_x_quad(
                                &mut mesh,
                                dir,
                                x,
                                sec_y + v as i32,
                                u as i32,
                                w as u16,
                                h as u16,
                                key.tile_id,
                                key.ao,
                                key.sky,
                                key.tint_idx,
                            );
                            stats.emitted_quads += 1;
                            if w * h > 1 {
                                stats.greedy_merged_quads += 1;
                            }
                        }
                    }
                }
                sec_y += 16;
            }
        }
    }

    // 2. Non-greedy blocks AND cutout overlay quads attached to greedy blocks (`grass_block`).
    for y in vol.min_y..max_y {
        for z in 0..16 {
            for x in 0..16 {
                let Some(blk) = vol.block_at(x, y, z) else {
                    continue;
                };
                if blk.is_air || (blk.greedy_tiles.is_some() && blk.quads.is_empty()) {
                    continue;
                }
                let sky_here = sky_level(x, y, z);
                if let Some(kind) = blk.fluid {
                    if cull_deep && sky_here == 0 && kind == FluidKind::Water {
                        stats.cave_culled_faces += 1;
                        continue;
                    }
                    let added = emit_fluid(
                        &mut mesh,
                        vol,
                        atlas,
                        x,
                        y,
                        z,
                        kind,
                        blk.fluid_level,
                        water_still,
                        water_flow,
                        lava_still,
                        sky_here,
                    );
                    stats.naive_faces += added;
                    stats.emitted_quads += added;
                    continue;
                }

                for q in &blk.quads {
                    if let Some(cf) = q.cullface {
                        let [dx, dy, dz] = DIR_NORMALS[usize::from(cf)];
                        let nx = x + dx;
                        let ny = y + dy;
                        let nz = z + dz;
                        if vol.is_opaque_at(nx, ny, nz) {
                            continue;
                        }
                        if let Some(nb) = vol.block_at(nx, ny, nz) {
                            // Smart leaf culling: skip interior leaf-to-leaf faces and leaf tops under snow!
                            if blk.is_leaf && nb.is_leaf {
                                continue;
                            }
                            if blk.is_leaf && cf == DIR_UP && nb.is_snow_layer {
                                continue;
                            }
                            if q.bucket == RenderBucket::Translucent
                                && nb.quads.iter().any(|nq| nq.tile_id == q.tile_id)
                            {
                                continue;
                            }
                        }
                    }
                    let sky = if q.emissive {
                        7
                    } else if let Some(cf) = q.cullface {
                        let [dx, dy, dz] = DIR_NORMALS[usize::from(cf)];
                        sky_level(x + dx, y + dy, z + dz).max(sky_here)
                    } else {
                        sky_here
                    };
                    if !q.emissive && cull_deep && sky == 0 {
                        stats.cave_culled_faces += 1;
                        continue;
                    }
                    let tint_rgb = if q.tint != TintKind::None {
                        atlas.biome_tint(vol.biome_at(x, y, z), q.tint)
                    } else {
                        [255, 255, 255]
                    };
                    let tint_idx = mesh.intern_tint(tint_rgb);
                    let ao = if blk.is_full_opaque_cube {
                        compute_face_ao(vol, x, y, z, q.face_dir)
                    } else {
                        [3, 3, 3, 3]
                    };
                    let target = match q.bucket {
                        RenderBucket::Opaque => &mut mesh.opaque,
                        RenderBucket::Cutout => &mut mesh.cutout,
                        RenderBucket::Translucent => &mut mesh.translucent,
                    };
                    for (i, &ao_v) in ao.iter().enumerate() {
                        let px = ((x as f32 + q.pos[i][0]) * 16.0).round().clamp(0.0, 65_535.0) as u16;
                        let py = ((y - i32::from(mesh.min_y)) as f32 + q.pos[i][1]) * 16.0;
                        let py_u = py.round().clamp(0.0, 65_535.0) as u16;
                        let pz = ((z as f32 + q.pos[i][2]) * 16.0).round().clamp(0.0, 65_535.0) as u16;
                        let u = q.uv[i][0].round().clamp(0.0, 255.0) as u8;
                        let v = q.uv[i][1].round().clamp(0.0, 255.0) as u8;
                        target.push(B3mVertex {
                            x: px,
                            y: py_u,
                            z: pz,
                            tile_id: q.tile_id,
                            u,
                            v,
                            meta: B3mVertex::pack_meta(q.face_dir, ao_v, sky),
                            tint_idx,
                        });
                    }
                    stats.naive_faces += 1;
                    stats.emitted_quads += 1;
                }
            }
        }
    }

    (mesh, stats)
}

#[allow(clippy::too_many_arguments)]
fn emit_greedy_y_quad(
    mesh: &mut B3mMesh,
    dir: u8,
    x: i32,
    y: i32,
    z: i32,
    w: u16,
    h: u16,
    tile_id: u16,
    ao: [u8; 4],
    sky: u8,
    tint_idx: u8,
) {
    let x0 = (x as u16) * 16;
    let x1 = x0 + w * 16;
    let z0 = (z as u16) * 16;
    let z1 = z0 + h * 16;
    let yb = ((y - i32::from(mesh.min_y)) as u16) * 16;
    let py = if dir == DIR_UP { yb + 16 } else { yb };
    let u1 = (w * 16).min(240) as u8;
    let v1 = (h * 16).min(240) as u8;
    let corners = if dir == DIR_UP {
        [(x0, z0, 0, 0), (x0, z1, 0, v1), (x1, z1, u1, v1), (x1, z0, u1, 0)]
    } else {
        [(x0, z1, 0, 0), (x0, z0, 0, v1), (x1, z0, u1, v1), (x1, z1, u1, 0)]
    };
    for (i, (px, pz, u, v)) in corners.into_iter().enumerate() {
        mesh.opaque.push(B3mVertex {
            x: px,
            y: py,
            z: pz,
            tile_id,
            u,
            v,
            meta: B3mVertex::pack_meta(dir, ao[i], sky),
            tint_idx,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_greedy_z_quad(
    mesh: &mut B3mMesh,
    dir: u8,
    x: i32,
    y: i32,
    z: i32,
    w: u16,
    h: u16,
    tile_id: u16,
    ao: [u8; 4],
    sky: u8,
    tint_idx: u8,
) {
    let x0 = (x as u16) * 16;
    let x1 = x0 + w * 16;
    let y0 = ((y - i32::from(mesh.min_y)) as u16) * 16;
    let y1 = y0 + h * 16;
    let pz = if dir == DIR_SOUTH {
        (z as u16 + 1) * 16
    } else {
        (z as u16) * 16
    };
    let u1 = (w * 16).min(240) as u8;
    let v1 = (h * 16).min(240) as u8;
    let corners = if dir == DIR_NORTH {
        [(x1, y1, 0, 0), (x1, y0, 0, v1), (x0, y0, u1, v1), (x0, y1, u1, 0)]
    } else {
        [(x0, y1, 0, 0), (x0, y0, 0, v1), (x1, y0, u1, v1), (x1, y1, u1, 0)]
    };
    for (i, (px, py, u, v)) in corners.into_iter().enumerate() {
        mesh.opaque.push(B3mVertex {
            x: px,
            y: py,
            z: pz,
            tile_id,
            u,
            v,
            meta: B3mVertex::pack_meta(dir, ao[i], sky),
            tint_idx,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_greedy_x_quad(
    mesh: &mut B3mMesh,
    dir: u8,
    x: i32,
    y: i32,
    z: i32,
    w: u16,
    h: u16,
    tile_id: u16,
    ao: [u8; 4],
    sky: u8,
    tint_idx: u8,
) {
    let z0 = (z as u16) * 16;
    let z1 = z0 + w * 16;
    let y0 = ((y - i32::from(mesh.min_y)) as u16) * 16;
    let y1 = y0 + h * 16;
    let px = if dir == DIR_EAST {
        (x as u16 + 1) * 16
    } else {
        (x as u16) * 16
    };
    let u1 = (w * 16).min(240) as u8;
    let v1 = (h * 16).min(240) as u8;
    let corners = if dir == DIR_WEST {
        [(z0, y1, 0, 0), (z0, y0, 0, v1), (z1, y0, u1, v1), (z1, y1, u1, 0)]
    } else {
        [(z1, y1, 0, 0), (z1, y0, 0, v1), (z0, y0, u1, v1), (z0, y1, u1, 0)]
    };
    for (i, (pz, py, u, v)) in corners.into_iter().enumerate() {
        mesh.opaque.push(B3mVertex {
            x: px,
            y: py,
            z: pz,
            tile_id,
            u,
            v,
            meta: B3mVertex::pack_meta(dir, ao[i], sky),
            tint_idx,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_fluid(
    mesh: &mut B3mMesh,
    vol: &ChunkVolume,
    atlas: &TextureAtlas,
    x: i32,
    y: i32,
    z: i32,
    kind: FluidKind,
    level: u8,
    water_still: u16,
    water_flow: u16,
    lava_still: u16,
    sky_here: u8,
) -> u64 {
    let same_above = vol.block_at(x, y + 1, z).is_some_and(|b| b.fluid == Some(kind));
    let top_sub = if same_above {
        16u16
    } else {
        match level {
            0 => 14,
            1 => 12,
            2 => 10,
            3 => 8,
            4 => 6,
            5 => 4,
            6 => 3,
            _ => 2,
        }
    };
    let (tile_top, tile_side, tint_idx, is_opaque) = match kind {
        FluidKind::Water => {
            let rgb = atlas.biome_tint(vol.biome_at(x, y, z), TintKind::Water);
            (water_still, water_flow, mesh.intern_tint(rgb), false)
        }
        FluidKind::Lava => (lava_still, lava_still, 0, true),
    };
    let sky = if kind == FluidKind::Lava { 7 } else { sky_here };
    let dst = if is_opaque {
        &mut mesh.opaque
    } else {
        &mut mesh.translucent
    };
    let x0 = (x as u16) * 16;
    let x1 = x0 + 16;
    let z0 = (z as u16) * 16;
    let z1 = z0 + 16;
    let y0 = ((y - i32::from(mesh.min_y)) as u16) * 16;
    let y1 = y0 + top_sub;
    let mut emitted = 0u64;

    if !same_above && !vol.is_opaque_at(x, y + 1, z) {
        let meta = B3mVertex::pack_meta(DIR_UP, 3, sky);
        for (px, pz, u, v) in [(x0, z0, 0, 0), (x0, z1, 0, 16), (x1, z1, 16, 16), (x1, z0, 16, 0)] {
            dst.push(B3mVertex {
                x: px,
                y: y1,
                z: pz,
                tile_id: tile_top,
                u,
                v,
                meta,
                tint_idx,
            });
        }
        emitted += 1;
    }

    for dir in [DIR_NORTH, DIR_SOUTH, DIR_WEST, DIR_EAST] {
        let [dx, _, dz] = DIR_NORMALS[usize::from(dir)];
        let nx = x + dx;
        let nz = z + dz;
        if vol.is_opaque_at(nx, y, nz) {
            continue;
        }
        if vol.block_at(nx, y, nz).is_some_and(|b| b.fluid == Some(kind)) {
            continue;
        }
        let meta = B3mVertex::pack_meta(dir, 3, sky);
        let pts = match dir {
            DIR_NORTH => [(x1, y1, z0, 0, 0), (x1, y0, z0, 0, 16), (x0, y0, z0, 16, 16), (x0, y1, z0, 16, 0)],
            DIR_SOUTH => [(x0, y1, z1, 0, 0), (x0, y0, z1, 0, 16), (x1, y0, z1, 16, 16), (x1, y1, z1, 16, 0)],
            DIR_WEST => [(x0, y1, z0, 0, 0), (x0, y0, z0, 0, 16), (x0, y0, z1, 16, 16), (x0, y1, z1, 16, 0)],
            _ => [(x1, y1, z1, 0, 0), (x1, y0, z1, 0, 16), (x1, y0, z0, 16, 16), (x1, y1, z0, 16, 0)],
        };
        for (px, py, pz, u, v) in pts {
            dst.push(B3mVertex {
                x: px,
                y: py,
                z: pz,
                tile_id: tile_side,
                u,
                v,
                meta,
                tint_idx,
            });
        }
        emitted += 1;
    }

    emitted
}

/// Computes classic 4-corner Minecraft vertex AO (`0` darkest .. `3` brightest).
fn compute_face_ao(vol: &ChunkVolume, x: i32, y: i32, z: i32, dir: u8) -> [u8; 4] {
    let [nx, ny, nz] = DIR_NORMALS[usize::from(dir)];
    let (bx, by, bz) = (x + nx, y + ny, z + nz);
    let ao_val = |s1: bool, s2: bool, c: bool| -> u8 {
        if s1 && s2 {
            0
        } else {
            3 - (u8::from(s1) + u8::from(s2) + u8::from(c))
        }
    };
    let corners: [([i32; 3], [i32; 3], [i32; 3]); 4] = match dir {
        DIR_UP => [
            ([-1, 0, 0], [0, 0, -1], [-1, 0, -1]),
            ([-1, 0, 0], [0, 0, 1], [-1, 0, 1]),
            ([1, 0, 0], [0, 0, 1], [1, 0, 1]),
            ([1, 0, 0], [0, 0, -1], [1, 0, -1]),
        ],
        DIR_DOWN => [
            ([-1, 0, 0], [0, 0, 1], [-1, 0, 1]),
            ([-1, 0, 0], [0, 0, -1], [-1, 0, -1]),
            ([1, 0, 0], [0, 0, -1], [1, 0, -1]),
            ([1, 0, 0], [0, 0, 1], [1, 0, 1]),
        ],
        DIR_NORTH => [
            ([1, 0, 0], [0, 1, 0], [1, 1, 0]),
            ([1, 0, 0], [0, -1, 0], [1, -1, 0]),
            ([-1, 0, 0], [0, -1, 0], [-1, -1, 0]),
            ([-1, 0, 0], [0, 1, 0], [-1, 1, 0]),
        ],
        DIR_SOUTH => [
            ([-1, 0, 0], [0, 1, 0], [-1, 1, 0]),
            ([-1, 0, 0], [0, -1, 0], [-1, -1, 0]),
            ([1, 0, 0], [0, -1, 0], [1, -1, 0]),
            ([1, 0, 0], [0, 1, 0], [1, 1, 0]),
        ],
        DIR_WEST => [
            ([0, 0, -1], [0, 1, 0], [0, 1, -1]),
            ([0, 0, -1], [0, -1, 0], [0, -1, -1]),
            ([0, 0, 1], [0, -1, 0], [0, -1, 1]),
            ([0, 0, 1], [0, 1, 0], [0, 1, 1]),
        ],
        _ => [
            ([0, 0, 1], [0, 1, 0], [0, 1, 1]),
            ([0, 0, 1], [0, -1, 0], [0, -1, 1]),
            ([0, 0, -1], [0, -1, 0], [0, -1, -1]),
            ([0, 0, -1], [0, 1, 0], [0, 1, -1]),
        ],
    };
    let mut out = [3u8; 4];
    for (i, (a, b, c)) in corners.iter().enumerate() {
        let s1 = vol.is_opaque_at(bx + a[0], by + a[1], bz + a[2]);
        let s2 = vol.is_opaque_at(bx + b[0], by + b[1], bz + b[2]);
        let cr = vol.is_opaque_at(bx + c[0], by + c[1], bz + c[2]);
        out[i] = ao_val(s1, s2, cr);
    }
    out
}
