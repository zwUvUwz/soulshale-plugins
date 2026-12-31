//! Bottom-up block regeneration queue and timing scheduler logic.

use std::cmp::Ordering;
use std::collections::VecDeque;

use soulshale_plugin::abi::{BlockPos, BlockState, WorldHandle};

/// Hashable identity key for a [`WorldHandle`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WorldKey {
    /// Handle index.
    pub index: u32,
    /// Handle generation.
    pub generation: u32,
}

impl WorldKey {
    /// Converts a [`WorldHandle`] to a hashable [`WorldKey`].
    pub const fn from_handle(handle: WorldHandle) -> Self {
        Self {
            index: handle.index,
            generation: handle.generation,
        }
    }

    /// Converts back to a [`WorldHandle`].
    pub const fn to_handle(self) -> WorldHandle {
        WorldHandle {
            index: self.index,
            generation: self.generation,
        }
    }
}

/// A single block snapshot waiting to be restored.
#[derive(Clone, Copy, Debug)]
pub struct PendingBlock {
    /// Target world handle.
    pub world: WorldHandle,
    /// Block position to restore.
    pub pos: BlockPos,
    /// Captured block state prior to the explosion.
    pub state: BlockState,
    /// Tick offset (from the explosion tick) at which this block becomes eligible.
    pub ready_at_tick: u64,
}

/// Hard maximum number of queued pending blocks across all explosions to bound memory/CPU.
pub const MAX_PENDING_BLOCKS: usize = 8_192;

/// Queue of exploded blocks sorted bottom-up (ascending `y`, then `x`, then `z`).
#[derive(Debug, Default)]
pub struct RegenQueue {
    items: VecDeque<PendingBlock>,
}

impl RegenQueue {
    /// Creates an empty regeneration queue.
    pub fn new() -> Self {
        Self {
            items: VecDeque::new(),
        }
    }

    /// Number of blocks currently queued for restoration.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether the queue has no pending blocks.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Enqueues a batch of blocks from an explosion, sorting bottom-up by `y`
    /// and assigning staggered `ready_at_tick` values based on `delay_ticks`,
    /// `period_ticks`, and `blocks_per_tick`.
    pub fn enqueue_explosion(
        &mut self,
        world: WorldHandle,
        mut blocks: Vec<(BlockPos, BlockState)>,
        current_tick: u64,
        delay_ticks: u64,
        period_ticks: u64,
        blocks_per_tick: usize,
    ) {
        if blocks.is_empty() || self.items.len() >= MAX_PENDING_BLOCKS {
            return;
        }
        let room = MAX_PENDING_BLOCKS - self.items.len();
        blocks.truncate(room);

        blocks.sort_by(|(a, _), (b, _)| cmp_bottom_up(*a, *b));

        let step = period_ticks.max(1);
        let batch = blocks_per_tick.max(1);

        for (idx, (pos, state)) in blocks.into_iter().enumerate() {
            let wave = (idx / batch) as u64;
            let ready_at_tick = current_tick
                .saturating_add(delay_ticks)
                .saturating_add(wave.saturating_mul(step));
            self.items.push_back(PendingBlock {
                world,
                pos,
                state,
                ready_at_tick,
            });
        }

        // Maintain global ordering by ready_at_tick, then bottom-up position.
        let mut sorted: Vec<PendingBlock> = self.items.drain(..).collect();
        sorted.sort_by(|a, b| {
            a.ready_at_tick
                .cmp(&b.ready_at_tick)
                .then_with(|| cmp_bottom_up(a.pos, b.pos))
        });
        self.items = sorted.into_iter().collect();
    }

    /// Pops up to `max_count` blocks that are ready at or before `current_tick`.
    pub fn pop_ready(&mut self, current_tick: u64, max_count: usize) -> Vec<PendingBlock> {
        let mut out = Vec::new();
        while out.len() < max_count {
            let Some(front) = self.items.front() else {
                break;
            };
            if front.ready_at_tick > current_tick {
                break;
            }
            if let Some(block) = self.items.pop_front() {
                out.push(block);
            }
        }
        out
    }

    /// Pops all pending blocks for a specific world (used when flushing on disable).
    pub fn drain_world(&mut self, world: WorldHandle) -> Vec<PendingBlock> {
        let key = WorldKey::from_handle(world);
        let mut drained = Vec::new();
        let mut remaining = VecDeque::new();
        for item in self.items.drain(..) {
            if WorldKey::from_handle(item.world) == key {
                drained.push(item);
            } else {
                remaining.push_back(item);
            }
        }
        self.items = remaining;
        drained
    }

    /// Pops all pending blocks across all worlds, in bottom-up order.
    pub fn drain_all(&mut self) -> Vec<PendingBlock> {
        self.items.drain(..).collect()
    }

    /// Returns the distinct world keys that currently have queued blocks.
    pub fn worlds(&self) -> Vec<WorldKey> {
        let mut worlds = Vec::new();
        for item in &self.items {
            let key = WorldKey::from_handle(item.world);
            if !worlds.contains(&key) {
                worlds.push(key);
            }
        }
        worlds
    }
}

/// Bottom-up ordering: lowest `y` first, then `x`, then `z`.
pub fn cmp_bottom_up(a: BlockPos, b: BlockPos) -> Ordering {
    a.y.cmp(&b.y)
        .then_with(|| a.x.cmp(&b.x))
        .then_with(|| a.z.cmp(&b.z))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enqueue_explosion_enforces_max_pending_blocks() {
        let mut q = RegenQueue::new();
        let w = WorldHandle {
            index: 1,
            generation: 1,
        };
        let state = BlockState::default();
        let blocks: Vec<(BlockPos, BlockState)> = (0..(MAX_PENDING_BLOCKS + 50))
            .map(|i| {
                (
                    BlockPos {
                        x: i as i32,
                        y: 64,
                        z: 0,
                    },
                    state,
                )
            })
            .collect();
        q.enqueue_explosion(w, blocks, 0, 10, 1, 5);
        assert_eq!(q.len(), MAX_PENDING_BLOCKS);
        // Further explosions are ignored while at capacity.
        q.enqueue_explosion(
            w,
            vec![(BlockPos { x: 0, y: 70, z: 0 }, state)],
            0,
            10,
            1,
            5,
        );
        assert_eq!(q.len(), MAX_PENDING_BLOCKS);
    }
}
