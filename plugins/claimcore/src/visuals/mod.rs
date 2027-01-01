//! Border crossing tracker (Title/Subtitle/Actionbar/Messages) and visualizer orchestration.

pub mod fake_block;
pub mod particles;

use dashmap::DashMap;
use soulshale_plugin::abi::Uuid;

use crate::model::ClaimId;

/// Cached last block position and claim ID per player so border events fire only on crossings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BorderCacheEntry {
    pub block_x: i32,
    pub block_y: i32,
    pub block_z: i32,
    pub claim_id: Option<ClaimId>,
}

/// Zero-allocation-fast-path tracker detecting claim enter/exit transitions per player.
#[derive(Debug, Default)]
pub struct BorderTracker {
    entries: DashMap<u128, BorderCacheEntry>,
}

impl BorderTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `Some((prev_claim, next_claim))` only when player crosses from one claim to another.
    pub fn check_transition(
        &self,
        player: Uuid,
        bx: i32,
        by: i32,
        bz: i32,
        current_claim: Option<ClaimId>,
    ) -> Option<(Option<ClaimId>, Option<ClaimId>)> {
        let key = player.to_u128();
        if let Some(mut entry) = self.entries.get_mut(&key) {
            if entry.block_x == bx && entry.block_y == by && entry.block_z == bz {
                return None;
            }
            let prev = entry.claim_id;
            entry.block_x = bx;
            entry.block_y = by;
            entry.block_z = bz;
            if prev == current_claim {
                return None;
            }
            entry.claim_id = current_claim;
            return Some((prev, current_claim));
        }
        self.entries.insert(
            key,
            BorderCacheEntry {
                block_x: bx,
                block_y: by,
                block_z: bz,
                claim_id: current_claim,
            },
        );
        None
    }

    pub fn remove_player(&self, player: Uuid) {
        self.entries.remove(&player.to_u128());
    }

    pub fn clear(&self) {
        self.entries.clear();
    }
}
