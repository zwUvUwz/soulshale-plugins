//! 3D `.b3m` mesh pipeline: compact binary format, greedy mesher, and `region_meshes` SQLite store.

pub mod b3m;
pub mod greedy;
pub mod storage;

use std::sync::Arc;

use parking_lot::RwLock;
use soulshale_plugin::chunk::{BiomeDetail, ChunkRead, ChunkSections};
use soulshale_plugin::prelude::*;

use crate::assets::{AssetPackStack, CompiledAssets};
use crate::config::CoreConfig;
use crate::mesh::greedy::{ChunkMeshStats, ChunkVolume, mesh_chunk_volume};
use crate::mesh::storage::{MeshStorageStats, MeshStore};

/// Thread-safe holder combining compiled assets (atlas + models) and the persistent `bluemap_meshes.db`.
#[derive(Debug)]
pub struct MeshRuntime {
    assets: RwLock<Option<Arc<CompiledAssets>>>,
    store: RwLock<Option<Arc<MeshStore>>>,
    biome_names: RwLock<Option<Arc<Vec<String>>>>,
}

impl Default for MeshRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl MeshRuntime {
    #[must_use]
    pub fn new() -> Self {
        Self {
            assets: RwLock::new(None),
            store: RwLock::new(None),
            biome_names: RwLock::new(None),
        }
    }

    /// Attaches the persistent `bluemap_meshes.db` store.
    pub fn attach_store(&self, store: Arc<MeshStore>) {
        *self.store.write() = Some(store);
    }

    /// Returns the attached store if present.
    #[must_use]
    pub fn store(&self) -> Option<Arc<MeshStore>> {
        self.store.read().clone()
    }

    /// Returns the currently compiled texture atlas & model library if available.
    #[must_use]
    pub fn assets(&self) -> Option<Arc<CompiledAssets>> {
        self.assets.read().clone()
    }

    /// Discovers configured resource packs and builds the texture atlas + model library.
    pub fn rebuild_assets(
        &self,
        data_dir: &std::path::Path,
        core: &CoreConfig,
    ) -> Result<(usize, String, Vec<String>), String> {
        let (stack, notes) = AssetPackStack::discover(data_dir, core);
        if !stack.has_packs() {
            *self.assets.write() = None;
            return Ok((0, String::new(), notes));
        }
        let compiled = Arc::new(CompiledAssets::build_from_stack(
            &stack,
            notes.clone(),
            core.fast_leaves,
        )?);
        let tile_count = compiled.atlas.tiles.len();
        let hash = compiled.atlas.hash.clone();
        *self.assets.write() = Some(compiled);
        Ok((tile_count, hash, notes))
    }

    /// Returns persistent mesh DB metrics (or defaults when disabled).
    #[must_use]
    pub fn storage_stats(&self) -> MeshStorageStats {
        self.store
            .read()
            .as_ref()
            .map(|s| s.stats())
            .unwrap_or_default()
    }

    /// Prunes expired or over-budget `region_meshes` rows.
    pub fn prune(&self, ttl_days: u32, now_ms: i64) -> u64 {
        self.store
            .read()
            .as_ref()
            .and_then(|s| s.prune(ttl_days, now_ms).ok())
            .unwrap_or(0)
    }

    /// Purges stored `.b3m` meshes for `map_id` (or all maps if `None`).
    pub fn purge(&self, map_id: Option<&str>) -> u64 {
        self.store
            .read()
            .as_ref()
            .and_then(|s| s.purge(map_id).ok())
            .unwrap_or(0)
    }

    /// Checkpoints `bluemap_meshes.db` WAL.
    pub fn checkpoint(&self, truncate: bool) {
        if let Some(s) = self.store.read().as_ref() {
            s.checkpoint(truncate);
        }
    }

    /// Compacts `bluemap_meshes.db`.
    pub fn compact(&self) -> Result<(), String> {
        if let Some(s) = self.store.read().as_ref() {
            s.compact()?;
        }
        Ok(())
    }

    /// Caches the server's runtime biome registry name list (`minecraft:worldgen/biome`).
    pub fn ensure_biome_names(&self) -> Arc<Vec<String>> {
        if let Some(hit) = self.biome_names.read().as_ref() {
            return Arc::clone(hit);
        }
        let list = soulshale_plugin::registry_entries("minecraft:worldgen/biome")
            .unwrap_or_default();
        let arc = Arc::new(list);
        *self.biome_names.write() = Some(Arc::clone(&arc));
        arc
    }
}

/// Reads one existing/loaded chunk into a [`ChunkVolume`], runs greedy meshing + cave culling,
/// and stores it in `region_meshes` when its hash changed.
#[allow(clippy::too_many_arguments)]
pub fn mesh_and_store_chunk(
    ctx: &Ctx<'_>,
    world: WorldHandle,
    map_id: &str,
    cx: i32,
    cz: i32,
    min_sec: i32,
    max_sec: i32,
    max_y_clip: Option<i32>,
    remove_caves_below_y: i32,
    allow_load_existing: bool,
    palette_colors: &[Option<u32>],
    biome_names: &[String],
    assets: &CompiledAssets,
    store: &MeshStore,
    buf: &mut ChunkSections,
) -> Option<(bool, ChunkMeshStats)> {
    let mut opts = ChunkRead::new().biomes(BiomeDetail::Cells);
    if allow_load_existing {
        opts = opts.load();
    }
    ctx.world(world)
        .read_chunk(cx, cz, min_sec..=max_sec, opts, buf)
        .ok()?;

    let min_y = min_sec * 16;
    let height = (max_sec - min_sec + 1) * 16;
    let mut vol = ChunkVolume::new_air(cx, cz, min_y, height);
    let mut pal_map: std::collections::HashMap<u32, u16> = std::collections::HashMap::new();
    let mut biome_map: std::collections::HashMap<u32, u16> = std::collections::HashMap::new();

    for sec_y in min_sec..=max_sec {
        let Some(sec) = buf.get(sec_y) else {
            continue;
        };
        // Pre-compile section block palette into `vol.palette`.
        let sec_pal = sec.palette();
        let mut local_to_vol = Vec::with_capacity(sec_pal.len());
        for &state in sec_pal {
            let vid = if let Some(&existing) = pal_map.get(&state.0) {
                existing
            } else {
                let text = state.text().unwrap_or_else(|_| "minecraft:air".to_owned());
                let fb = palette_colors
                    .get(state.0 as usize)
                    .copied()
                    .flatten()
                    .map(|c| [((c >> 16) & 0xff) as u8, ((c >> 8) & 0xff) as u8, (c & 0xff) as u8]);
                let compiled = assets.compiled_block(&text, fb);
                let id = vol.palette.len() as u16;
                vol.palette.push(compiled);
                pal_map.insert(state.0, id);
                id
            };
            local_to_vol.push(vid);
        }

        if let Some(indices) = sec.indices() {
            let base_y = (sec_y - min_sec) as usize * 4096;
            for (i, &li) in indices.iter().enumerate() {
                if let Some(&vid) = local_to_vol.get(usize::from(li)) {
                    vol.blocks[base_y + i] = vid;
                }
            }
        }

        if let Some(biomes) = sec.biomes() {
            let base_cell = (sec_y - min_sec) as usize * 64;
            match biomes {
                soulshale_plugin::chunk::Biomes::Cells(cells) => {
                    for (ci, &bid) in cells.iter().enumerate() {
                        let mapped = if let Some(&ex) = biome_map.get(&bid) {
                            ex
                        } else {
                            let name = biome_names
                                .get(bid as usize)
                                .map(String::as_str)
                                .unwrap_or("minecraft:plains");
                            let idx = vol.biome_palette.len() as u16;
                            vol.biome_palette.push(name.to_owned());
                            biome_map.insert(bid, idx);
                            idx
                        };
                        if base_cell + ci < vol.biome_cells.len() {
                            vol.biome_cells[base_cell + ci] = mapped;
                        }
                    }
                }
                soulshale_plugin::chunk::Biomes::Blocks(blocks) => {
                    for cy in 0..4usize {
                        for cz4 in 0..4usize {
                            for cx4 in 0..4usize {
                                let bidx = ((cy * 4) * 16 + (cz4 * 4)) * 16 + (cx4 * 4);
                                let bid = blocks.get(bidx).copied().unwrap_or(0);
                                let mapped = if let Some(&ex) = biome_map.get(&bid) {
                                    ex
                                } else {
                                    let name = biome_names
                                        .get(bid as usize)
                                        .map(String::as_str)
                                        .unwrap_or("minecraft:plains");
                                    let idx = vol.biome_palette.len() as u16;
                                    vol.biome_palette.push(name.to_owned());
                                    biome_map.insert(bid, idx);
                                    idx
                                };
                                let ci = (cy * 4 + cz4) * 4 + cx4;
                                if base_cell + ci < vol.biome_cells.len() {
                                    vol.biome_cells[base_cell + ci] = mapped;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let (mesh, stats) = mesh_chunk_volume(&vol, &assets.atlas, remove_caves_below_y, max_y_clip);
    if mesh.is_empty() {
        return Some((false, stats));
    }
    let now_ms = chrono::Utc::now().timestamp_millis();
    let written = store
        .put_chunk_if_changed(map_id, cx, cz, &mesh, now_ms)
        .ok()?;
    Some((written, stats))
}
