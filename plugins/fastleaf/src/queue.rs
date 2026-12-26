//! Per-world tick-budgeted decay queue for `fastleaf`.

use std::collections::{HashSet, VecDeque};

use soulshale_plugin::abi::{BlockPos, WorldHandle};

/// Hashable identity key for a [`WorldHandle`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WorldKey {
    /// Handle index.
    pub index: u32,
    /// Handle generation.
    pub generation: u32,
}

impl WorldKey {
    /// Converts a [`WorldHandle`] into a [`WorldKey`].
    pub const fn from_handle(handle: WorldHandle) -> Self {
        Self {
            index: handle.index,
            generation: handle.generation,
        }
    }

    /// Converts back into a [`WorldHandle`].
    pub const fn to_handle(self) -> WorldHandle {
        WorldHandle {
            index: self.index,
            generation: self.generation,
        }
    }
}

/// Hashable coordinate key for deduplicating queued blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PosKey {
    /// World key.
    pub world: WorldKey,
    /// X coordinate.
    pub x: i32,
    /// Y coordinate.
    pub y: i32,
    /// Z coordinate.
    pub z: i32,
}

impl PosKey {
    /// Creates a new [`PosKey`].
    pub const fn new(world: WorldKey, pos: BlockPos) -> Self {
        Self {
            world,
            x: pos.x,
            y: pos.y,
            z: pos.z,
        }
    }

    /// Returns the underlying [`BlockPos`].
    pub const fn pos(self) -> BlockPos {
        BlockPos {
            x: self.x,
            y: self.y,
            z: self.z,
        }
    }
}

/// Two-phase tick-budgeted queue for checking and breaking decaying leaves.
///
/// Separating `pending_checks` from `pending_breaks` allows enforcing both
/// `settings.decay.ticks.check` and `settings.decay.ticks.break` without stalling the world tick.
#[derive(Debug, Default)]
pub struct DecayQueue {
    pending_checks: VecDeque<PosKey>,
    check_set: HashSet<PosKey>,
    pending_breaks: VecDeque<PosKey>,
    break_set: HashSet<PosKey>,
}

impl DecayQueue {
    /// Creates an empty decay queue.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of blocks awaiting BFS decay check.
    pub fn pending_checks_len(&self) -> usize {
        self.pending_checks.len()
    }

    /// Number of confirmed decaying leaves awaiting removal.
    pub fn pending_breaks_len(&self) -> usize {
        self.pending_breaks.len()
    }

    /// Total queued items across both check and break queues.
    pub fn total_len(&self) -> usize {
        self.pending_checks.len().saturating_add(self.pending_breaks.len())
    }

    /// Returns `true` if both queues are empty.
    pub fn is_empty(&self) -> bool {
        self.pending_checks.is_empty() && self.pending_breaks.is_empty()
    }

    /// Enqueues a candidate position for decay checking if not already queued.
    pub fn enqueue_check(&mut self, world: WorldHandle, pos: BlockPos) -> bool {
        let key = PosKey::new(WorldKey::from_handle(world), pos);
        if self.break_set.contains(&key) || !self.check_set.insert(key) {
            return false;
        }
        self.pending_checks.push_back(key);
        true
    }

    /// Enqueues all 6 cardinal neighbors of `pos` for decay checking.
    pub fn enqueue_neighbors(&mut self, world: WorldHandle, pos: BlockPos) -> usize {
        let mut added = 0usize;
        for neighbor in crate::decay::cardinal_neighbors(pos) {
            if self.enqueue_check(world, neighbor) {
                added = added.saturating_add(1);
            }
        }
        added
    }

    /// Enqueues a confirmed decaying leaf for removal if not already queued.
    pub fn enqueue_break(&mut self, world: WorldHandle, pos: BlockPos) -> bool {
        let key = PosKey::new(WorldKey::from_handle(world), pos);
        if !self.break_set.insert(key) {
            return false;
        }
        self.pending_breaks.push_back(key);
        true
    }

    /// Pops up to `budget` check candidates belonging to `world`.
    pub fn pop_checks_for_world(&mut self, world: WorldHandle, budget: usize) -> Vec<BlockPos> {
        let target = WorldKey::from_handle(world);
        let mut out = Vec::new();
        let mut deferred = VecDeque::new();

        while out.len() < budget {
            let Some(item) = self.pending_checks.pop_front() else {
                break;
            };
            if item.world == target {
                self.check_set.remove(&item);
                out.push(item.pos());
            } else {
                deferred.push_back(item);
            }
        }

        while let Some(item) = deferred.pop_back() {
            self.pending_checks.push_front(item);
        }

        out
    }

    /// Pops up to `budget` confirmed break positions belonging to `world`.
    pub fn pop_breaks_for_world(&mut self, world: WorldHandle, budget: usize) -> Vec<BlockPos> {
        let target = WorldKey::from_handle(world);
        let mut out = Vec::new();
        let mut deferred = VecDeque::new();

        while out.len() < budget {
            let Some(item) = self.pending_breaks.pop_front() else {
                break;
            };
            if item.world == target {
                self.break_set.remove(&item);
                out.push(item.pos());
            } else {
                deferred.push_back(item);
            }
        }

        while let Some(item) = deferred.pop_back() {
            self.pending_breaks.push_front(item);
        }

        out
    }

    /// Returns `true` if `world` still has pending checks or breaks.
    pub fn has_work_for_world(&self, world: WorldHandle) -> bool {
        let target = WorldKey::from_handle(world);
        self.pending_checks.iter().any(|k| k.world == target)
            || self.pending_breaks.iter().any(|k| k.world == target)
    }

    /// Clears all queued checks and breaks.
    pub fn clear(&mut self) {
        self.pending_checks.clear();
        self.check_set.clear();
        self.pending_breaks.clear();
        self.break_set.clear();
    }
}
