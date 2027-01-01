//! Layered resource-pack loader (`client.jar` + `packs/*.zip` + optional `Nieko/generated_pack.zip`)
//! producing a compiled [`TextureAtlas`] and [`ModelLibrary`].
//!
//! Zero Mojang assets are ever bundled in git or the compiled DLL; packs are read strictly from
//! operator-supplied local files configured via `core.conf`.

pub mod atlas;
pub mod models;
pub mod png;
pub mod zip;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::RwLock;

use crate::assets::atlas::{TextureAtlas, build_atlas};
use crate::assets::models::{CompiledBlock, ModelLibrary};
use crate::assets::zip::ZipArchive;
use crate::config::CoreConfig;

/// Ordered stack of resource packs (later entries override earlier ones).
#[derive(Debug)]
pub struct AssetPackStack {
    layers: Vec<(String, ZipArchive)>,
}

impl AssetPackStack {
    /// Opens the configured client JAR, sorted `packs/*.zip`, and optionally `Nieko/generated_pack.zip`.
    /// Missing files are skipped gracefully so the server continues running in 2D/`hbin` mode.
    #[must_use]
    pub fn discover(data_dir: &Path, core: &CoreConfig) -> (Self, Vec<String>) {
        let mut layers = Vec::new();
        let mut notes = Vec::new();

        // 1. Base Vanilla JAR (`client-jar-path` in `core.conf`, or first `*.jar` in `packs/`).
        let packs_dir = data_dir.join("packs");
        let jar_candidates: Vec<PathBuf> = {
            let mut list = Vec::new();
            let configured = core.client_jar_path.trim();
            if !configured.is_empty() {
                list.push(PathBuf::from(configured));
            }
            if packs_dir.is_dir()
                && let Ok(entries) = fs::read_dir(&packs_dir)
            {
                let mut jars: Vec<PathBuf> = entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("jar"))
                    .collect();
                jars.sort();
                list.extend(jars);
            }
            list
        };

        for jar in jar_candidates {
            if jar.is_file() {
                match ZipArchive::open(&jar) {
                    Ok(z) => {
                        notes.push(format!("base jar loaded: {} ({} files)", jar.display(), z.file_count()));
                        layers.push((jar.display().to_string(), z));
                        break;
                    }
                    Err(e) => notes.push(format!("failed opening jar {}: {e}", jar.display())),
                }
            } else {
                notes.push(format!("base jar not found: {}", jar.display()));
            }
        }

        // 2. Custom `packs/*.zip` sorted alphabetically.
        if packs_dir.is_dir()
            && let Ok(entries) = fs::read_dir(&packs_dir)
        {
            let mut zips: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("zip"))
                .collect();
            zips.sort();
            for zpath in zips {
                if let Ok(z) = ZipArchive::open(&zpath) {
                    notes.push(format!("pack loaded: {} ({} files)", zpath.display(), z.file_count()));
                    layers.push((zpath.display().to_string(), z));
                }
            }
        }

        // 3. Optional Nieko generated pack when `scan-for-mod-resources: true`.
        if core.scan_for_mod_resources
            && let Some(plugins_dir) = data_dir.parent()
        {
            for cand in [
                plugins_dir.join("Nieko").join("generated_pack.zip"),
                plugins_dir.join("nieko").join("generated_pack.zip"),
            ] {
                if cand.is_file() {
                    if let Ok(z) = ZipArchive::open(&cand) {
                        notes.push(format!(
                            "mod pack loaded: {} ({} files)",
                            cand.display(),
                            z.file_count()
                        ));
                        layers.push((cand.display().to_string(), z));
                    }
                    break;
                }
            }
        }

        (Self { layers }, notes)
    }

    /// True if at least one pack archive is loaded.
    #[must_use]
    pub fn has_packs(&self) -> bool {
        !self.layers.is_empty()
    }

    /// Reads an asset path from the highest-priority layer containing it.
    #[must_use]
    pub fn read_bytes(&self, path: &str) -> Option<Vec<u8>> {
        for (_, z) in self.layers.iter().rev() {
            if let Ok(Some(bytes)) = z.read_by_name(path) {
                return Some(bytes);
            }
        }
        None
    }

    /// Lists deduplicated asset paths across all loaded layers.
    #[must_use]
    pub fn all_file_names(&self) -> Vec<String> {
        let mut set = std::collections::BTreeSet::new();
        for (_, z) in &self.layers {
            for name in z.file_names() {
                set.insert(name.to_owned());
            }
        }
        set.into_iter().collect()
    }
}

/// Thread-safe holder for compiled atlas, models, and lazily cached `BlockState` lookup table.
#[derive(Debug)]
pub struct CompiledAssets {
    pub atlas: TextureAtlas,
    pub models: ModelLibrary,
    pub sources: Vec<String>,
    /// Cached `CompiledBlock` per concrete `state_text` (`Arc` for fast cloning during chunk scans).
    state_cache: RwLock<BTreeMap<String, Arc<CompiledBlock>>>,
}

impl CompiledAssets {
    /// Compiles an [`AssetPackStack`] into a ready-to-serve atlas + model library.
    pub fn build_from_stack(
        stack: &AssetPackStack,
        sources: Vec<String>,
        fast_leaves: bool,
    ) -> Result<Self, String> {
        let mut models = ModelLibrary::load_from_stack(
            || stack.all_file_names(),
            |p| stack.read_bytes(p),
        );
        let textures = models.resolve_all_and_collect_textures();
        let grass_png = stack.read_bytes("assets/minecraft/textures/colormap/grass.png");
        let foliage_png = stack.read_bytes("assets/minecraft/textures/colormap/foliage.png");
        let atlas = build_atlas(
            &textures,
            |p| stack.read_bytes(p),
            grass_png.as_deref(),
            foliage_png.as_deref(),
            fast_leaves,
        )?;
        Ok(Self {
            atlas,
            models,
            sources,
            state_cache: RwLock::new(BTreeMap::new()),
        })
    }

    /// Compiles (and caches) a [`CompiledBlock`] for `state_text` + optional `map_colors()` fallback.
    #[must_use]
    pub fn compiled_block(
        &self,
        state_text: &str,
        fallback_rgb: Option<[u8; 3]>,
    ) -> Arc<CompiledBlock> {
        if let Some(hit) = self.state_cache.read().get(state_text) {
            return Arc::clone(hit);
        }
        let compiled = Arc::new(self.models.compile_state(state_text, fallback_rgb, &self.atlas));
        self.state_cache
            .write()
            .insert(state_text.to_owned(), Arc::clone(&compiled));
        compiled
    }

    /// Builds a flat `Vec<Arc<CompiledBlock>>` for a chunk palette slice.
    #[must_use]
    pub fn compile_palette_texts(
        &self,
        texts: &[String],
        fallbacks: &[Option<[u8; 3]>],
    ) -> Vec<Arc<CompiledBlock>> {
        texts
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let fb = fallbacks.get(i).copied().flatten();
                self.compiled_block(t, fb)
            })
            .collect()
    }
}
