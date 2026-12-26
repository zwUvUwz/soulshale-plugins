//! Activation strategies, vein patterns, and pure 3D geometry collectors.

use std::collections::{HashSet, VecDeque};
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use soulshale_abi::BlockPos;

/// Player activation strategy matching Veinminer modes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ActivationStrategy {
    #[default]
    Sneak,
    Stand,
    Always,
    None,
}

impl ActivationStrategy {
    /// Returns whether veinmining activates for a player given `is_sneaking`.
    pub fn is_active(self, is_sneaking: bool) -> bool {
        match self {
            Self::Sneak => is_sneaking,
            Self::Stand => !is_sneaking,
            Self::Always => true,
            Self::None => false,
        }
    }

    /// Lowercase canonical command name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sneak => "sneak",
            Self::Stand => "stand",
            Self::Always => "always",
            Self::None => "none",
        }
    }
}

impl fmt::Display for ActivationStrategy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ActivationStrategy {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "sneak" | "crouch" => Ok(Self::Sneak),
            "stand" | "no_sneak" | "nosneak" => Ok(Self::Stand),
            "always" | "on" => Ok(Self::Always),
            "none" | "off" | "never" => Ok(Self::None),
            _ => Err(()),
        }
    }
}

/// Vein mining geometry patterns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum VeinPattern {
    #[default]
    #[serde(rename = "veinminer:expansive")]
    Expansive,
    #[serde(rename = "veinminer:tunnel")]
    Tunnel,
    #[serde(rename = "veinminer:staircase_up")]
    StaircaseUp,
    #[serde(rename = "veinminer:staircase_down")]
    StaircaseDown,
}

impl VeinPattern {
    /// Canonical namespaced pattern identifier.
    pub fn id(self) -> &'static str {
        match self {
            Self::Expansive => "veinminer:expansive",
            Self::Tunnel => "veinminer:tunnel",
            Self::StaircaseUp => "veinminer:staircase_up",
            Self::StaircaseDown => "veinminer:staircase_down",
        }
    }

    /// All supported pattern ids.
    pub const ALL_IDS: &[&str] = &[
        "veinminer:expansive",
        "veinminer:tunnel",
        "veinminer:staircase_up",
        "veinminer:staircase_down",
    ];
}

impl fmt::Display for VeinPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.id())
    }
}

impl FromStr for VeinPattern {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "veinminer:expansive" | "expansive" | "default" | "bfs" => Ok(Self::Expansive),
            "veinminer:tunnel" | "tunnel" => Ok(Self::Tunnel),
            "veinminer:staircase_up" | "staircase_up" | "stairup" => Ok(Self::StaircaseUp),
            "veinminer:staircase_down" | "staircase_down" | "stairdown" => Ok(Self::StaircaseDown),
            _ => Err(()),
        }
    }
}

/// Cardinal horizontal facing derived from player yaw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardinalDir {
    South,
    West,
    North,
    East,
}

impl CardinalDir {
    /// Converts Minecraft yaw (degrees, 0 = South, 90 = West, 180 = North, -90 = East) to a cardinal step.
    pub fn from_yaw(yaw: f32) -> Self {
        let norm = yaw.rem_euclid(360.0);
        if (45.0..135.0).contains(&norm) {
            Self::West
        } else if (135.0..225.0).contains(&norm) {
            Self::North
        } else if (225.0..315.0).contains(&norm) {
            Self::East
        } else {
            Self::South
        }
    }

    /// Returns `(dx, dz)` unit step along this direction.
    pub fn step(self) -> (i32, i32) {
        match self {
            Self::South => (0, 1),
            Self::West => (-1, 0),
            Self::North => (0, -1),
            Self::East => (1, 0),
        }
    }
}

/// Dispatches vein block collection for the requested [`VeinPattern`].
///
/// Returns additional block positions to mine (never includes `origin`).
/// The returned length is capped at `max_chain.saturating_sub(1)`.
pub fn collect_vein(
    pattern: VeinPattern,
    origin: BlockPos,
    dir: CardinalDir,
    radius: i32,
    max_chain: usize,
    block_at: impl Fn(BlockPos) -> Option<String>,
    matches_origin: impl Fn(&str) -> bool,
) -> Vec<BlockPos> {
    if max_chain <= 1 {
        return Vec::new();
    }
    let limit = max_chain - 1;
    match pattern {
        VeinPattern::Expansive => {
            collect_vein_expansive(origin, radius, limit, block_at, matches_origin)
        }
        VeinPattern::Tunnel => collect_vein_linear(origin, dir, 0, limit, block_at, matches_origin),
        VeinPattern::StaircaseUp => {
            collect_vein_linear(origin, dir, 1, limit, block_at, matches_origin)
        }
        VeinPattern::StaircaseDown => {
            collect_vein_linear(origin, dir, -1, limit, block_at, matches_origin)
        }
    }
}

/// Collects connected matching blocks using 26-neighbor BFS (when `radius == 1`) or
/// `(2r+1)^3 - 1` neighbor BFS.
pub fn collect_vein_expansive(
    origin: BlockPos,
    radius: i32,
    max_extra: usize,
    block_at: impl Fn(BlockPos) -> Option<String>,
    matches_origin: impl Fn(&str) -> bool,
) -> Vec<BlockPos> {
    if max_extra == 0 {
        return Vec::new();
    }
    let r = radius.clamp(1, 3);
    let mut visited: HashSet<(i32, i32, i32)> = HashSet::new();
    let mut queue: VecDeque<BlockPos> = VecDeque::new();
    let mut result: Vec<BlockPos> = Vec::new();

    visited.insert((origin.x, origin.y, origin.z));
    queue.push_back(origin);

    while let Some(curr) = queue.pop_front() {
        for dx in -r..=r {
            for dy in -r..=r {
                for dz in -r..=r {
                    if dx == 0 && dy == 0 && dz == 0 {
                        continue;
                    }
                    let nx = curr.x.saturating_add(dx);
                    let ny = curr.y.saturating_add(dy);
                    let nz = curr.z.saturating_add(dz);
                    if !visited.insert((nx, ny, nz)) {
                        continue;
                    }
                    let npos = BlockPos {
                        x: nx,
                        y: ny,
                        z: nz,
                    };
                    let Some(block_id) = block_at(npos) else {
                        continue;
                    };
                    if matches_origin(&block_id) {
                        result.push(npos);
                        if result.len() >= max_extra {
                            return result;
                        }
                        queue.push_back(npos);
                    }
                }
            }
        }
    }
    result
}

/// Collects matching blocks along a linear tunnel (`dy = 0`), staircase up (`dy = 1`),
/// or staircase down (`dy = -1`).
pub fn collect_vein_linear(
    origin: BlockPos,
    dir: CardinalDir,
    dy: i32,
    max_extra: usize,
    block_at: impl Fn(BlockPos) -> Option<String>,
    matches_origin: impl Fn(&str) -> bool,
) -> Vec<BlockPos> {
    if max_extra == 0 {
        return Vec::new();
    }
    let (dx, dz) = dir.step();
    let mut result = Vec::new();
    let mut curr = origin;
    while result.len() < max_extra {
        let next = BlockPos {
            x: curr.x.saturating_add(dx),
            y: curr.y.saturating_add(dy),
            z: curr.z.saturating_add(dz),
        };
        let Some(block_id) = block_at(next) else {
            break;
        };
        if !matches_origin(&block_id) {
            break;
        }
        result.push(next);
        curr = next;
    }
    result
}
