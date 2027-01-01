//! Runtime helpers for flags with world side-effects (`keep-loaded`, `change-biome`, messages).

use dashmap::DashMap;
use soulshale_plugin::{ChunkHold, World};

use crate::model::ClaimId;

/// Tracks active `World::hold_chunk` tickets for claims with `keep-loaded = allow`.
#[derive(Debug, Default)]
pub struct KeepLoadedTracker {
    holds: DashMap<ClaimId, Vec<ChunkHold>>,
}

impl KeepLoadedTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Holds all chunks intersecting `(min_cx..=max_cx, min_cz..=max_cz)` (capped for safety).
    #[allow(clippy::too_many_arguments)]
    pub fn hold_claim_chunks(
        &self,
        claim_id: ClaimId,
        world: World,
        min_cx: i32,
        max_cx: i32,
        min_cz: i32,
        max_cz: i32,
        max_chunks_cap: usize,
    ) {
        self.release_claim(claim_id);
        let mut acquired = Vec::new();
        'outer: for cx in min_cx..=max_cx {
            for cz in min_cz..=max_cz {
                if acquired.len() >= max_chunks_cap {
                    break 'outer;
                }
                if let Ok(hold) = world.hold_chunk(cx, cz, false, |_| Ok(())) {
                    acquired.push(hold);
                }
            }
        }
        if !acquired.is_empty() {
            self.holds.insert(claim_id, acquired);
        }
    }

    /// Releases all chunk holds owned by `claim_id`.
    pub fn release_claim(&self, claim_id: ClaimId) {
        self.holds.remove(&claim_id);
    }

    /// Releases all holds (called on plugin disable).
    pub fn clear(&self) {
        self.holds.clear();
    }

    pub fn held_claim_count(&self) -> usize {
        self.holds.len()
    }
}
