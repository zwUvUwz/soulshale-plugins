//! Pure BFS tree detection, anti-house heuristics, durability/Unbreaking math, and sapling mapping.

use std::collections::{HashSet, VecDeque};

use soulshale_plugin::BlockPos;

use crate::config::{EffectiveScanParams, TreeDef, TreeFellerConfig, normalize_material};

/// Hashable, comparable 3D block coordinate convertible to and from [`BlockPos`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Pos3 {
    /// Block X coordinate.
    pub x: i32,
    /// Block Y coordinate.
    pub y: i32,
    /// Block Z coordinate.
    pub z: i32,
}

impl Pos3 {
    /// Creates a new 3D block coordinate.
    #[must_use]
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }
}

impl From<BlockPos> for Pos3 {
    #[inline]
    fn from(pos: BlockPos) -> Self {
        Self {
            x: pos.x,
            y: pos.y,
            z: pos.z,
        }
    }
}

impl From<Pos3> for BlockPos {
    #[inline]
    fn from(pos: Pos3) -> Self {
        Self {
            x: pos.x,
            y: pos.y,
            z: pos.z,
        }
    }
}

/// Lightweight block snapshot used by the pure BFS detector (easy to unit test without a live world).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockInfo {
    /// Material name normalized to uppercase without `minecraft:` prefix.
    pub material: String,
    /// For `*_LEAVES` blocks: `true` if player-placed (`persistent=true`).
    pub persistent: Option<bool>,
    /// Log axis (`"x"`, `"y"`, `"z"`), if present.
    pub axis: Option<String>,
}

impl BlockInfo {
    /// Parses a Soulshale block state text like `minecraft:oak_leaves[distance=3,persistent=false]`.
    #[must_use]
    pub fn from_state_text(text: &str) -> Self {
        let trimmed = text.trim();
        let (name_part, props_part) = match trimmed.split_once('[') {
            Some((n, rest)) => (n, rest.strip_suffix(']').unwrap_or(rest)),
            None => (trimmed, ""),
        };
        let mut persistent = None;
        let mut axis = None;
        if !props_part.is_empty() {
            for pair in props_part.split(',') {
                if let Some((k, v)) = pair.split_once('=') {
                    match k.trim() {
                        "persistent" => {
                            persistent = match v.trim() {
                                "true" => Some(true),
                                "false" => Some(false),
                                _ => None,
                            };
                        }
                        "axis" => {
                            axis = Some(v.trim().to_ascii_lowercase());
                        }
                        _ => {}
                    }
                }
            }
        }
        Self {
            material: normalize_material(name_part),
            persistent,
            axis,
        }
    }

    /// Returns `true` if this block is considered a natural leaf for the given tree definition.
    #[must_use]
    pub fn is_natural_leaf(&self, allow_player_leaves: bool) -> bool {
        if allow_player_leaves {
            return true;
        }
        // Only vanilla `*_LEAVES` carry the `persistent` property; wart blocks/shroomlights do not.
        if self.material.ends_with("_LEAVES") {
            self.persistent != Some(true)
        } else {
            true
        }
    }
}

/// Result of a tree detection scan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectedTree {
    /// Index of the matching [`TreeDef`].
    pub tree_index: usize,
    /// Log positions belonging to the tree.
    pub logs: Vec<Pos3>,
    /// Leaf positions to break (within `leaf_break_range`).
    pub leaves: Vec<Pos3>,
    /// Lowest Y coordinate among detected logs.
    pub min_y: i32,
    /// Highest Y coordinate among detected logs.
    pub max_y: i32,
    /// Base trunk coordinates (at `min_y`) suitable for sapling replanting.
    pub base_positions: Vec<Pos3>,
    /// Count of vertical logs (`axis == "y"` or stacked vertically).
    pub vertical_logs: usize,
    /// Count of horizontal logs (`axis == "x" | "z"`).
    pub horizontal_logs: usize,
}

/// Reason why a candidate block was rejected as a natural tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RejectReason {
    /// Fewer logs than `required-logs`.
    TooFewLogs { found: usize, required: usize },
    /// More logs than `max-logs`.
    TooManyLogs { found: usize, max: usize },
    /// Fewer natural leaves than `required-leaves`.
    TooFewLeaves { found: usize, required: usize },
    /// Cut block is too high above the base of the trunk.
    CutTooHigh { height: i32, max: i32 },
    /// Contains a banned log block.
    BannedLog(String),
    /// Contains a banned leaf block.
    BannedLeaf(String),
    /// Horizontal pillar of logs exceeds `max-horizontal-trunk-pillar-length` (house wall/beam).
    HorizontalPillarTooLong { length: usize, max: usize },
    /// Too many trunks at the cut level.
    TooManyTrunks { found: usize, max: usize },
    /// Vertical-to-horizontal log ratio below `min-vertical-log-ratio`.
    VerticalRatioTooLow { ratio_pct: i32, min_pct: i32 },
    /// Vertical-to-horizontal log ratio above `max-vertical-log-ratio`.
    VerticalRatioTooHigh { ratio_pct: i32, max_pct: i32 },
}

impl RejectReason {
    /// Maps the rejection to the corresponding TreeFeller `debug-*` message key.
    #[must_use]
    pub fn debug_key(&self) -> &'static str {
        match self {
            Self::TooFewLogs { .. } => "debug-required-logs",
            Self::TooManyLogs { .. } => "debug-max-logs",
            Self::TooFewLeaves { .. } => "debug-required-leaves",
            Self::CutTooHigh { .. } => "debug-max-height",
            Self::BannedLog(_) => "debug-banned-logs",
            Self::BannedLeaf(_) => "debug-banned-leaves",
            Self::HorizontalPillarTooLong { .. } => "debug-max-horizontal-trunk-pillar-length",
            Self::TooManyTrunks { .. } => "debug-max-trunks",
            Self::VerticalRatioTooLow { .. } => "debug-min-vertical-log-ratio",
            Self::VerticalRatioTooHigh { .. } => "debug-max-vertical-log-ratio",
        }
    }
}

/// Scans a tree starting at `origin` using the provided `get_block` closure.
pub fn detect_tree<F>(
    origin: Pos3,
    tree: &TreeDef,
    cfg: &TreeFellerConfig,
    params: &EffectiveScanParams,
    mut get_block: F,
) -> Result<DetectedTree, RejectReason>
where
    F: FnMut(Pos3) -> Option<BlockInfo>,
{
    // 1. BFS logs (26-connected so diagonal branches like Acacia/Dark Oak/Large Oak are caught).
    let mut visited_logs: HashSet<Pos3> = HashSet::new();
    let mut queue: VecDeque<Pos3> = VecDeque::new();
    let mut logs: Vec<Pos3> = Vec::new();
    let mut vertical_logs: usize = 0;
    let mut horizontal_logs: usize = 0;
    let mut min_y = origin.y;
    let mut max_y = origin.y;

    let max_scan = params.scan_distance.max(params.max_logs.saturating_add(1));
    visited_logs.insert(origin);
    queue.push_back(origin);

    while let Some(pos) = queue.pop_front() {
        let Some(info) = get_block(pos) else {
            continue;
        };
        if cfg.banned_logs.contains(&info.material) {
            return Err(RejectReason::BannedLog(info.material));
        }
        if !tree.trunks.contains(&info.material) && !tree.roots.contains(&info.material) {
            continue;
        }
        logs.push(pos);
        if pos.y < min_y {
            min_y = pos.y;
        }
        if pos.y > max_y {
            max_y = pos.y;
        }
        match info.axis.as_deref() {
            Some("x") | Some("z") => horizontal_logs += 1,
            _ => vertical_logs += 1,
        }

        if logs.len() > params.max_logs {
            return Err(RejectReason::TooManyLogs {
                found: logs.len(),
                max: params.max_logs,
            });
        }
        if logs.len() >= max_scan {
            break;
        }

        for dy in -1..=1 {
            for dz in -1..=1 {
                for dx in -1..=1 {
                    if dx == 0 && dy == 0 && dz == 0 {
                        continue;
                    }
                    let next = Pos3 {
                        x: pos.x + dx,
                        y: pos.y + dy,
                        z: pos.z + dz,
                    };
                    if visited_logs.insert(next) {
                        queue.push_back(next);
                    }
                }
            }
        }
    }

    if logs.len() < params.required_logs {
        return Err(RejectReason::TooFewLogs {
            found: logs.len(),
            required: params.required_logs,
        });
    }

    // 2. Cut height check (origin relative to base of trunk).
    if params.max_height > 0 {
        let cut_height = (origin.y - min_y) + 1;
        if cut_height > params.max_height {
            return Err(RejectReason::CutTooHigh {
                height: cut_height,
                max: params.max_height,
            });
        }
    }

    // 3. Anti-house: horizontal pillar length check.
    if let Some(max_pillar) = params.max_horizontal_trunk_pillar_length
        && max_pillar > 0
    {
        let log_set: HashSet<Pos3> = logs.iter().copied().collect();
        let longest = max_horizontal_pillar_length(&log_set);
        if longest > max_pillar {
            return Err(RejectReason::HorizontalPillarTooLong {
                length: longest,
                max: max_pillar,
            });
        }
    }

    // 4. Anti-house: max trunks at cut Y level.
    if let Some(max_trunks) = params.max_trunks
        && max_trunks > 0
    {
        let at_cut = logs.iter().filter(|p| p.y == origin.y).count();
        if at_cut > max_trunks {
            return Err(RejectReason::TooManyTrunks {
                found: at_cut,
                max: max_trunks,
            });
        }
    }

    // 5. Anti-house: vertical-to-horizontal log ratio.
    let v_ratio = if horizontal_logs == 0 {
        f64::INFINITY
    } else {
        vertical_logs as f64 / horizontal_logs as f64
    };
    if let Some(min_r) = params.min_vertical_log_ratio
        && v_ratio < min_r
    {
        return Err(RejectReason::VerticalRatioTooLow {
            ratio_pct: (v_ratio * 100.0) as i32,
            min_pct: (min_r * 100.0) as i32,
        });
    }
    if let Some(max_r) = params.max_vertical_log_ratio
        && horizontal_logs > 0
        && v_ratio > max_r
    {
        return Err(RejectReason::VerticalRatioTooHigh {
            ratio_pct: (v_ratio * 100.0) as i32,
            max_pct: (max_r * 100.0) as i32,
        });
    }

    // 6. BFS leaves from logs within `leaf_detect_range` (Manhattan distance, natural leaves only).
    let mut visited_leaves: HashSet<Pos3> = HashSet::new();
    let mut leaf_queue: VecDeque<(Pos3, usize)> = VecDeque::new();
    let mut detected_leaf_count: usize = 0;
    let mut leaves_to_break: Vec<Pos3> = Vec::new();
    let max_leaf_range = params.leaf_detect_range.max(params.leaf_break_range);

    for &log_pos in &logs {
        leaf_queue.push_back((log_pos, 0));
    }

    while let Some((pos, dist)) = leaf_queue.pop_front() {
        if dist >= max_leaf_range {
            continue;
        }
        let next_dist = dist + 1;
        if params.diagonal_leaves {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    for dx in -1..=1 {
                        if dx == 0 && dy == 0 && dz == 0 {
                            continue;
                        }
                        let np = Pos3 {
                            x: pos.x + dx,
                            y: pos.y + dy,
                            z: pos.z + dz,
                        };
                        if !visited_leaves.insert(np) {
                            continue;
                        }
                        let Some(info) = get_block(np) else {
                            continue;
                        };
                        if cfg.banned_leaves.contains(&info.material) {
                            return Err(RejectReason::BannedLeaf(info.material));
                        }
                        if tree.leaves.contains(&info.material)
                            && info.is_natural_leaf(params.player_leaves)
                        {
                            if next_dist <= params.leaf_detect_range {
                                detected_leaf_count += 1;
                            }
                            if params.leaf_break_range > 0 && next_dist <= params.leaf_break_range {
                                leaves_to_break.push(np);
                            }
                            leaf_queue.push_back((np, next_dist));
                        }
                    }
                }
            }
        } else {
            const CARDINAL: [(i32, i32, i32); 6] = [
                (1, 0, 0),
                (-1, 0, 0),
                (0, 1, 0),
                (0, -1, 0),
                (0, 0, 1),
                (0, 0, -1),
            ];
            for (dx, dy, dz) in CARDINAL {
                let np = Pos3 {
                    x: pos.x + dx,
                    y: pos.y + dy,
                    z: pos.z + dz,
                };
                if !visited_leaves.insert(np) {
                    continue;
                }
                let Some(info) = get_block(np) else {
                    continue;
                };
                if cfg.banned_leaves.contains(&info.material) {
                    return Err(RejectReason::BannedLeaf(info.material));
                }
                if tree.leaves.contains(&info.material)
                    && info.is_natural_leaf(params.player_leaves)
                {
                    if next_dist <= params.leaf_detect_range {
                        detected_leaf_count += 1;
                    }
                    if params.leaf_break_range > 0 && next_dist <= params.leaf_break_range {
                        leaves_to_break.push(np);
                    }
                    leaf_queue.push_back((np, next_dist));
                }
            }
        }
    }

    if detected_leaf_count < params.required_leaves {
        return Err(RejectReason::TooFewLeaves {
            found: detected_leaf_count,
            required: params.required_leaves,
        });
    }

    // 7. Apply leave-stump filter if enabled.
    let final_logs: Vec<Pos3> = if params.leave_stump {
        logs.into_iter().filter(|p| p.y >= origin.y).collect()
    } else {
        logs
    };

    let base_y = final_logs.iter().map(|p| p.y).min().unwrap_or(min_y);
    let base_positions: Vec<Pos3> = final_logs
        .iter()
        .copied()
        .filter(|p| p.y == base_y)
        .collect();

    Ok(DetectedTree {
        tree_index: tree.index,
        logs: final_logs,
        leaves: leaves_to_break,
        min_y,
        max_y,
        base_positions,
        vertical_logs,
        horizontal_logs,
    })
}

/// Computes the longest contiguous horizontal line of log blocks (along X or Z axis).
#[must_use]
pub fn max_horizontal_pillar_length(logs: &HashSet<Pos3>) -> usize {
    let mut best = 0usize;
    for &p in logs {
        // Count along +X only when (x-1, y, z) is absent.
        if !logs.contains(&Pos3 {
            x: p.x - 1,
            y: p.y,
            z: p.z,
        }) {
            let mut len = 0usize;
            let mut cur = p;
            while logs.contains(&cur) {
                len += 1;
                cur.x += 1;
            }
            if len > best {
                best = len;
            }
        }
        // Count along +Z only when (x, y, z-1) is absent.
        if !logs.contains(&Pos3 {
            x: p.x,
            y: p.y,
            z: p.z - 1,
        }) {
            let mut len = 0usize;
            let mut cur = p;
            while logs.contains(&cur) {
                len += 1;
                cur.z += 1;
            }
            if len > best {
                best = len;
            }
        }
    }
    best
}

/// Computes expected durability damage for `blocks_broken` respecting `damage_mult` and Unbreaking.
#[must_use]
pub fn calculate_durability_damage(
    blocks_broken: usize,
    damage_mult: f64,
    unbreaking_level: i32,
    respect_unbreaking: bool,
    rng_rolls: &mut impl FnMut() -> f64,
) -> i32 {
    if blocks_broken == 0 || damage_mult <= 0.0 {
        return 0;
    }
    let raw = (blocks_broken as f64 * damage_mult).round().max(0.0) as usize;
    if !respect_unbreaking || unbreaking_level <= 0 {
        return raw as i32;
    }
    // Vanilla tool Unbreaking formula: chance to take damage = 1 / (level + 1).
    let take_chance = 1.0 / (unbreaking_level as f64 + 1.0);
    let mut total = 0i32;
    for _ in 0..raw {
        if rng_rolls() < take_chance {
            total += 1;
        }
    }
    total
}

/// Returns the deterministic expected durability damage (without RNG), useful for `prevent-breakage`.
#[must_use]
pub fn expected_durability_damage(
    blocks_broken: usize,
    damage_mult: f64,
    unbreaking_level: i32,
    respect_unbreaking: bool,
) -> i32 {
    if blocks_broken == 0 || damage_mult <= 0.0 {
        return 0;
    }
    let raw = blocks_broken as f64 * damage_mult;
    if !respect_unbreaking || unbreaking_level <= 0 {
        return raw.round().max(0.0) as i32;
    }
    (raw / (unbreaking_level as f64 + 1.0)).ceil().max(0.0) as i32
}

/// Maps a log or trunk material to its default vanilla sapling (fallback when `TreeDef.saplings` is empty).
#[must_use]
pub fn sapling_for_log(material: &str) -> Option<&'static str> {
    match normalize_material(material).as_str() {
        "OAK_LOG" | "OAK_WOOD" => Some("OAK_SAPLING"),
        "BIRCH_LOG" | "BIRCH_WOOD" => Some("BIRCH_SAPLING"),
        "SPRUCE_LOG" | "SPRUCE_WOOD" => Some("SPRUCE_SAPLING"),
        "JUNGLE_LOG" | "JUNGLE_WOOD" => Some("JUNGLE_SAPLING"),
        "DARK_OAK_LOG" | "DARK_OAK_WOOD" => Some("DARK_OAK_SAPLING"),
        "ACACIA_LOG" | "ACACIA_WOOD" => Some("ACACIA_SAPLING"),
        "CHERRY_LOG" | "CHERRY_WOOD" => Some("CHERRY_SAPLING"),
        "PALE_OAK_LOG" | "PALE_OAK_WOOD" => Some("PALE_OAK_SAPLING"),
        "MANGROVE_LOG" | "MANGROVE_WOOD" => Some("MANGROVE_PROPAGULE"),
        "CRIMSON_STEM" | "CRIMSON_HYPHAE" => Some("CRIMSON_FUNGUS"),
        "WARPED_STEM" | "WARPED_HYPHAE" => Some("WARPED_FUNGUS"),
        _ => None,
    }
}

/// Extracts the vanilla Unbreaking enchantment level from a `minecraft:enchantments` SNBT component.
#[must_use]
pub fn parse_unbreaking_from_snbt(snbt: &str) -> i32 {
    parse_enchant_level_from_snbt(snbt, "unbreaking")
}

/// Extracts an enchantment level by short name (e.g. `"unbreaking"`, `"efficiency"`) from SNBT.
#[must_use]
pub fn parse_enchant_level_from_snbt(snbt: &str, enchant: &str) -> i32 {
    let lower = snbt.to_ascii_lowercase();
    let needle = enchant.trim().to_ascii_lowercase();
    let needle_full = if needle.contains(':') {
        needle
    } else {
        format!("minecraft:{needle}")
    };
    let short = needle_full
        .strip_prefix("minecraft:")
        .unwrap_or(&needle_full);

    for pat in [needle_full.as_str(), short] {
        for quoted in [format!("\"{pat}\":"), format!("'{pat}':"), format!("{pat}:")] {
            if let Some(pos) = lower.find(&quoted) {
                let after = &lower[pos + quoted.len()..];
                let digits: String = after
                    .trim_start()
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                if let Ok(lvl) = digits.parse::<i32>() {
                    return lvl;
                }
            }
        }
    }
    0
}

/// Returns the default max durability for vanilla axes (used when `minecraft:max_damage` component is absent).
#[must_use]
pub fn default_tool_max_damage(material: &str) -> Option<i32> {
    match normalize_material(material).as_str() {
        "WOODEN_AXE" => Some(59),
        "STONE_AXE" => Some(131),
        "COPPER_AXE" => Some(190),
        "IRON_AXE" => Some(250),
        "GOLDEN_AXE" => Some(32),
        "DIAMOND_AXE" => Some(1561),
        "NETHERITE_AXE" => Some(2031),
        _ => None,
    }
}
