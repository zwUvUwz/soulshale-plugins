//! Lock-free immutable spatial index (`ChunkClaimIndex`) mirroring GP3D v20's O(1) chunk lookup.
//!
//! Snapshots are rebuilt on claim mutations and swapped atomically behind `Arc`, so protection
//! hooks (`check`, `check_subject`, `check_area`) never block or touch SQLite/world data.

use std::collections::HashMap;
use std::sync::Arc;

use crate::geometry::polygon::Rect2D;
use crate::model::{Claim, ClaimId};

/// Packed `(chunk_x, chunk_z)` hash key.
#[inline]
pub fn chunk_key(cx: i32, cz: i32) -> u64 {
    ((cx as u32 as u64) << 32) | (cz as u32 as u64)
}

/// Immutable world-wide spatial index snapshot shared lock-free across all threads.
#[derive(Clone, Debug, Default)]
pub struct ClaimWorldIndex {
    /// All claims indexed by id for O(1) lookup.
    pub claims: HashMap<ClaimId, Arc<Claim>>,
    /// Per-world chunk table: `world_lower -> chunk_key -> claim_ids (deepest first)`.
    pub by_world_chunk: HashMap<String, HashMap<u64, Vec<ClaimId>>>,
    /// Per-world flat list for iteration / BlueMap sync / overlap sweeps.
    pub by_world: HashMap<String, Vec<ClaimId>>,
    /// Per-owner claim list (`owner_uuid_lower -> [claim_ids]`).
    pub by_owner: HashMap<String, Vec<ClaimId>>,
    /// Claim group flag overrides (`group_id -> (flag -> value)`).
    pub group_flags: HashMap<String, HashMap<String, String>>,
    /// World-level flag overrides (`world_lower -> (flag -> value)`).
    pub world_flags: HashMap<String, HashMap<String, String>>,
    /// Server-global flag overrides (`flag -> value`).
    pub server_flags: HashMap<String, String>,
    /// ClaimType default flag overrides (`type_str -> (flag -> value)`).
    pub type_flags: HashMap<String, HashMap<String, String>>,
    /// Monotonic snapshot revision counter.
    pub version: u64,
}

impl ClaimWorldIndex {
    /// Builds a fresh immutable snapshot from a list of claims and scoped flag maps.
    #[allow(clippy::too_many_arguments)]
    pub fn build(
        claims_iter: impl IntoIterator<Item = Claim>,
        group_flags: HashMap<String, HashMap<String, String>>,
        world_flags: HashMap<String, HashMap<String, String>>,
        type_flags: HashMap<String, HashMap<String, String>>,
        server_flags: HashMap<String, String>,
        version: u64,
    ) -> Self {
        let mut idx = Self {
            group_flags,
            world_flags,
            type_flags,
            server_flags,
            version,
            ..Self::default()
        };

        for claim in claims_iter {
            let id = claim.id;
            let world_key = claim.world.to_ascii_lowercase();
            let bb = claim.bounds.bounding_box();
            let cmin_x = bb.min_x >> 4;
            let cmax_x = bb.max_x >> 4;
            let cmin_z = bb.min_z >> 4;
            let cmax_z = bb.max_z >> 4;

            let world_chunks = idx.by_world_chunk.entry(world_key.clone()).or_default();
            for cx in cmin_x..=cmax_x {
                for cz in cmin_z..=cmax_z {
                    let k = chunk_key(cx, cz);
                    world_chunks.entry(k).or_default().push(id);
                }
            }
            idx.by_world.entry(world_key).or_default().push(id);
            if let Some(ref owner) = claim.owner_uuid {
                idx.by_owner
                    .entry(owner.to_ascii_lowercase())
                    .or_default()
                    .push(id);
            }
            idx.claims.insert(id, Arc::new(claim));
        }

        // Sort each chunk bucket so subdivisions/plots (depth 2) always precede root claims (depth 0).
        for chunks in idx.by_world_chunk.values_mut() {
            for ids in chunks.values_mut() {
                ids.sort_by(|a, b| {
                    let da = idx.claims.get(a).map_or(0, |c| c.effective_depth());
                    let db = idx.claims.get(b).map_or(0, |c| c.effective_depth());
                    db.cmp(&da).then_with(|| b.cmp(a))
                });
            }
        }

        idx
    }

    /// Returns the highest-priority (deepest) claim containing `(world, x, y, z)` in O(1) avg time.
    pub fn claim_at(&self, world: &str, x: i32, y: i32, z: i32) -> Option<&Arc<Claim>> {
        let world_key = world.to_ascii_lowercase();
        let chunks = self.by_world_chunk.get(&world_key)?;
        let ids = chunks.get(&chunk_key(x >> 4, z >> 4))?;
        for id in ids {
            if let Some(claim) = self.claims.get(id)
                && claim.bounds.contains_xyz(x, y, z)
            {
                return Some(claim);
            }
        }
        None
    }

    /// Returns all unique claims overlapping `query_box` (with optional horizontal gap) in `world`.
    pub fn claims_in_box(
        &self,
        world: &str,
        query_box: &Rect2D,
        min_y: i32,
        max_y: i32,
        gap: i32,
    ) -> Vec<Arc<Claim>> {
        let world_key = world.to_ascii_lowercase();
        let Some(chunks) = self.by_world_chunk.get(&world_key) else {
            return Vec::new();
        };
        let pad = gap.max(0);
        let expanded = Rect2D {
            min_x: query_box.min_x.saturating_sub(pad),
            min_z: query_box.min_z.saturating_sub(pad),
            max_x: query_box.max_x.saturating_add(pad),
            max_z: query_box.max_z.saturating_add(pad),
        };
        let mut seen = Vec::new();
        let mut out = Vec::new();
        for cx in (expanded.min_x >> 4)..=(expanded.max_x >> 4) {
            for cz in (expanded.min_z >> 4)..=(expanded.max_z >> 4) {
                let Some(ids) = chunks.get(&chunk_key(cx, cz)) else {
                    continue;
                };
                for &id in ids {
                    if seen.contains(&id) {
                        continue;
                    }
                    seen.push(id);
                    if let Some(claim) = self.claims.get(&id)
                        && claim.bounds.min_y() <= max_y
                        && claim.bounds.max_y() >= min_y
                        && claim.bounds.bounding_box().overlaps(&expanded, 0)
                    {
                        out.push(Arc::clone(claim));
                    }
                }
            }
        }
        // Sort shallowest first so AreaBlocks::allow/deny writes parents before subclaims.
        out.sort_by_key(|c| (c.effective_depth(), c.id));
        out
    }

    /// Returns all root claims owned by `owner_uuid` (case-insensitive).
    pub fn claims_by_owner(&self, owner_uuid: &str) -> Vec<Arc<Claim>> {
        self.by_owner
            .get(&owner_uuid.to_ascii_lowercase())
            .into_iter()
            .flatten()
            .filter_map(|id| self.claims.get(id).cloned())
            .collect()
    }

    /// Returns all subclaims whose `parent_id == Some(parent_id)`.
    pub fn children_of(&self, parent_id: ClaimId) -> Vec<Arc<Claim>> {
        self.claims
            .values()
            .filter(|c| c.parent_id == Some(parent_id))
            .cloned()
            .collect()
    }
}
