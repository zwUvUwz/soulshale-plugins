//! Block classification, persistent-leaf filtering, BFS log-distance decay check,
//! and vanilla leaf drop tables.

use std::collections::{HashSet, VecDeque};

use rand::Rng;
use soulshale_plugin::abi::BlockPos;

/// Vanilla maximum Manhattan distance from a log before a non-persistent leaf decays.
pub const MAX_LEAF_DISTANCE: u8 = 7;

/// Six cardinal neighbor offsets for block adjacency traversal.
pub const CARDINAL_OFFSETS: [(i32, i32, i32); 6] = [
    (1, 0, 0),
    (-1, 0, 0),
    (0, 1, 0),
    (0, -1, 0),
    (0, 0, 1),
    (0, 0, -1),
];

/// Returns all 6 cardinal neighbors of `pos` using saturating arithmetic.
pub fn cardinal_neighbors(pos: BlockPos) -> [BlockPos; 6] {
    [
        BlockPos {
            x: pos.x.saturating_add(1),
            y: pos.y,
            z: pos.z,
        },
        BlockPos {
            x: pos.x.saturating_sub(1),
            y: pos.y,
            z: pos.z,
        },
        BlockPos {
            x: pos.x,
            y: pos.y.saturating_add(1),
            z: pos.z,
        },
        BlockPos {
            x: pos.x,
            y: pos.y.saturating_sub(1),
            z: pos.z,
        },
        BlockPos {
            x: pos.x,
            y: pos.y,
            z: pos.z.saturating_add(1),
        },
        BlockPos {
            x: pos.x,
            y: pos.y,
            z: pos.z.saturating_sub(1),
        },
    ]
}

/// Strips the `minecraft:` namespace prefix if present.
pub fn strip_namespace(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

/// Returns `true` if the block key is a Minecraft log/stem/wood block that supports leaves.
pub fn is_log_block(block_key: &str) -> bool {
    let base = strip_namespace(block_key);
    base.ends_with("_log")
        || base.ends_with("_wood")
        || base == "bamboo_block"
        || base == "stripped_bamboo_block"
        || base == "mangrove_roots"
        || base == "muddy_mangrove_roots"
}

/// Returns `true` if the block key is a leaf block (`*_leaves`).
pub fn is_leaf_block(block_key: &str) -> bool {
    strip_namespace(block_key).ends_with("_leaves")
}

/// Classification of a block at a world coordinate for BFS decay checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeafBlockKind {
    /// Log/wood/mangrove root block that anchors leaves (distance 0).
    Log,
    /// Non-persistent leaf block that may decay if unreachable from any log within `MAX_LEAF_DISTANCE`.
    DecayableLeaf,
    /// Player-placed or persistent leaf (`persistent=true`); never decays, still traversed only if needed.
    PersistentLeaf,
    /// Any other block (air, stone, dirt, etc.).
    Other,
}

/// Classifies a block from its key name and optional `persistent` property value.
pub fn classify_block(block_key: &str, persistent_prop: Option<&str>) -> LeafBlockKind {
    if is_log_block(block_key) {
        return LeafBlockKind::Log;
    }
    if is_leaf_block(block_key) {
        if persistent_prop == Some("true") {
            return LeafBlockKind::PersistentLeaf;
        }
        return LeafBlockKind::DecayableLeaf;
    }
    LeafBlockKind::Other
}

/// Determines whether the leaf at `start` should decay by performing a bounded BFS
/// up to [`MAX_LEAF_DISTANCE`] steps to see if any log block is connected through leaves.
///
/// - Persistent leaves (`persistent=true`) NEVER decay.
/// - Non-leaf/non-log blocks cannot bridge log distance.
/// - Returns `true` if `start` is a decayable leaf with no supporting log within `max_distance`.
pub fn should_decay_bfs<F>(start: BlockPos, max_distance: u8, mut lookup: F) -> bool
where
    F: FnMut(BlockPos) -> LeafBlockKind,
{
    if lookup(start) != LeafBlockKind::DecayableLeaf {
        return false;
    }

    let mut visited = HashSet::new();
    let mut queue = VecDeque::new();
    visited.insert((start.x, start.y, start.z));
    queue.push_back((start, 0u8));

    while let Some((pos, dist)) = queue.pop_front() {
        if dist >= max_distance {
            continue;
        }
        let next_dist = dist.saturating_add(1);
        for neighbor in cardinal_neighbors(pos) {
            let key = (neighbor.x, neighbor.y, neighbor.z);
            if !visited.insert(key) {
                continue;
            }
            match lookup(neighbor) {
                LeafBlockKind::Log => return false,
                LeafBlockKind::DecayableLeaf | LeafBlockKind::PersistentLeaf => {
                    if next_dist < max_distance {
                        queue.push_back((neighbor, next_dist));
                    }
                }
                LeafBlockKind::Other => {}
            }
        }
    }

    true
}

/// A single item drop produced by a decaying leaf block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeafDrop {
    /// Namespaced Minecraft item ID (e.g. `"minecraft:oak_sapling"`).
    pub item_id: &'static str,
    /// Item stack count (1 or 2).
    pub count: u32,
}

/// Returns the vanilla sapling/propagule item ID and drop probability for a leaf block key.
///
/// Probabilities match Minecraft Java Edition 1.21 vanilla loot tables (without Fortune).
pub fn sapling_drop_for_leaf(leaf_key: &str) -> Option<(&'static str, f64)> {
    let base = strip_namespace(leaf_key);
    match base {
        "oak_leaves" => Some(("minecraft:oak_sapling", 0.05)),
        "spruce_leaves" => Some(("minecraft:spruce_sapling", 0.05)),
        "birch_leaves" => Some(("minecraft:birch_sapling", 0.05)),
        "jungle_leaves" => Some(("minecraft:jungle_sapling", 0.025)),
        "acacia_leaves" => Some(("minecraft:acacia_sapling", 0.05)),
        "dark_oak_leaves" => Some(("minecraft:dark_oak_sapling", 0.05)),
        "cherry_leaves" => Some(("minecraft:cherry_sapling", 0.05)),
        "pale_oak_leaves" => Some(("minecraft:pale_oak_sapling", 0.05)),
        "mangrove_leaves" => Some(("minecraft:mangrove_propagule", 0.05)),
        "azalea_leaves" => Some(("minecraft:azalea", 0.05)),
        "flowering_azalea_leaves" => Some(("minecraft:flowering_azalea", 0.05)),
        _ => None,
    }
}

/// Rolls vanilla drops (sapling/propagule, sticks, and apples for oak/dark oak) for a decaying leaf.
pub fn roll_vanilla_leaf_drops<R: Rng + ?Sized>(leaf_key: &str, rng: &mut R) -> Vec<LeafDrop> {
    let mut drops = Vec::new();
    let base = strip_namespace(leaf_key);

    if let Some((sapling_id, chance)) = sapling_drop_for_leaf(base)
        && rng.random::<f64>() < chance
    {
        drops.push(LeafDrop {
            item_id: sapling_id,
            count: 1,
        });
    }

    // Vanilla stick drop chance: 2% for 1-2 sticks (except mangrove leaves which still drop sticks).
    if rng.random::<f64>() < 0.02 {
        let count = if rng.random::<bool>() { 2 } else { 1 };
        drops.push(LeafDrop {
            item_id: "minecraft:stick",
            count,
        });
    }

    // Vanilla apple drop chance: 0.5% for oak_leaves and dark_oak_leaves.
    if (base == "oak_leaves" || base == "dark_oak_leaves") && rng.random::<f64>() < 0.005 {
        drops.push(LeafDrop {
            item_id: "minecraft:apple",
            count: 1,
        });
    }

    drops
}
