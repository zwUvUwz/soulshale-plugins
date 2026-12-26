//! Chunk traversal patterns matching Chunky 1.5 (all 6 patterns) with resumable indexing.

use std::fmt;
use std::path::Path;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::shapes::Shape;

/// All 6 chunk traversal patterns supported by Chunky.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Pattern {
    #[default]
    Concentric,
    Loop,
    Spiral,
    Region,
    World,
    Csv,
}

impl Pattern {
    /// All supported patterns in canonical display order.
    pub const ALL: [Pattern; 6] = [
        Pattern::Concentric,
        Pattern::Loop,
        Pattern::Spiral,
        Pattern::Region,
        Pattern::World,
        Pattern::Csv,
    ];

    /// Canonical lowercase CLI name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Pattern::Concentric => "concentric",
            Pattern::Loop => "loop",
            Pattern::Spiral => "spiral",
            Pattern::Region => "region",
            Pattern::World => "world",
            Pattern::Csv => "csv",
        }
    }

    /// Human-readable display name.
    pub const fn display_name(self) -> &'static str {
        match self {
            Pattern::Concentric => "Concentric",
            Pattern::Loop => "Loop",
            Pattern::Spiral => "Spiral",
            Pattern::Region => "Region",
            Pattern::World => "World",
            Pattern::Csv => "CSV",
        }
    }

    /// Minecraft item id used as the icon in `/chunky gui`.
    pub const fn icon_item(self) -> &'static str {
        match self {
            Pattern::Concentric => "minecraft:target",
            Pattern::Loop => "minecraft:repeater",
            Pattern::Spiral => "minecraft:nautilus_shell",
            Pattern::Region => "minecraft:map",
            Pattern::World => "minecraft:filled_map",
            Pattern::Csv => "minecraft:paper",
        }
    }

    /// Next pattern in cycle order.
    pub const fn next(self) -> Self {
        let idx = self.index();
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    /// Previous pattern in cycle order.
    pub const fn prev(self) -> Self {
        let idx = self.index();
        Self::ALL[(idx + Self::ALL.len() - 1) % Self::ALL.len()]
    }

    /// Index into [`Pattern::ALL`].
    pub const fn index(self) -> usize {
        match self {
            Pattern::Concentric => 0,
            Pattern::Loop => 1,
            Pattern::Spiral => 2,
            Pattern::Region => 3,
            Pattern::World => 4,
            Pattern::Csv => 5,
        }
    }
}

impl fmt::Display for Pattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Pattern {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "concentric" => Ok(Pattern::Concentric),
            "loop" => Ok(Pattern::Loop),
            "spiral" => Ok(Pattern::Spiral),
            "region" => Ok(Pattern::Region),
            "world" => Ok(Pattern::World),
            "csv" => Ok(Pattern::Csv),
            other => Err(format!(
                "Unknown pattern '{other}'. Valid: concentric, loop, spiral, region, world, csv"
            )),
        }
    }
}

/// Complete task selection specification.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Selection {
    pub world: String,
    pub shape: Shape,
    pub pattern: Pattern,
    pub center_x: f64,
    pub center_z: f64,
    pub radius_x: f64,
    pub radius_z: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub csv_path: Option<String>,
}

impl Default for Selection {
    fn default() -> Self {
        Self {
            world: "world".to_owned(),
            shape: Shape::Square,
            pattern: Pattern::Concentric,
            center_x: 0.0,
            center_z: 0.0,
            radius_x: 500.0,
            radius_z: 500.0,
            csv_path: None,
        }
    }
}

impl Selection {
    /// Updates selection center and radii from two block corners `(x1, z1)` and `(x2, z2)`.
    pub fn set_corners(&mut self, x1: f64, z1: f64, x2: f64, z2: f64) {
        self.center_x = (x1 + x2) * 0.5;
        self.center_z = (z1 + z2) * 0.5;
        self.radius_x = (x2 - x1).abs() * 0.5;
        self.radius_z = (z2 - z1).abs() * 0.5;
        if (self.radius_x - self.radius_z).abs() < 1e-9 {
            self.shape = Shape::Square;
        } else {
            self.shape = Shape::Rectangle;
        }
    }

    /// Tests whether chunk `(cx, cz)` lies inside this selection.
    pub fn contains_chunk(&self, cx: i32, cz: i32) -> bool {
        self.shape
            .contains_chunk(cx, cz, self.center_x, self.center_z, self.radius_x, self.radius_z)
    }

    /// Inclusive chunk bounding box `(min_cx, max_cx, min_cz, max_cz)`.
    pub fn chunk_bounds(&self) -> (i32, i32, i32, i32) {
        self.shape
            .chunk_bounds(self.center_x, self.center_z, self.radius_x, self.radius_z)
    }

    /// Exact count of matching chunks inside the selection (bounded fast estimate if huge).
    pub fn count_chunks(&self, csv_len: usize) -> u64 {
        if self.pattern == Pattern::Csv {
            return csv_len as u64;
        }
        let (min_cx, max_cx, min_cz, max_cz) = self.chunk_bounds();
        let width = (i64::from(max_cx) - i64::from(min_cx) + 1).max(0) as u64;
        let height = (i64::from(max_cz) - i64::from(min_cz) + 1).max(0) as u64;
        let bbox_area = width.saturating_mul(height);

        // For square and rectangle shapes the bounding box is exact in O(1).
        if matches!(self.shape, Shape::Square | Shape::Rectangle) {
            return bbox_area;
        }

        // For moderate selections count exact matching chunks.
        if bbox_area <= 250_000 {
            let mut count = 0u64;
            for cz in min_cz..=max_cz {
                for cx in min_cx..=max_cx {
                    if self.contains_chunk(cx, cz) {
                        count += 1;
                    }
                }
            }
            return count;
        }

        // For massive non-rectangular selections use exact area ratio estimate.
        let ratio = match self.shape {
            Shape::Circle | Shape::Ellipse => std::f64::consts::FRAC_PI_4,
            Shape::Diamond | Shape::Triangle => 0.5,
            Shape::Hexagon => 0.649_519_052_8,
            Shape::Pentagon => 0.594_410_322_6,
            Shape::Star => 0.280_75,
            Shape::Square | Shape::Rectangle => 1.0,
        };
        ((bbox_area as f64) * ratio).round().max(1.0) as u64
    }
}

/// Parses a CSV list of chunk coordinates (`x,z` per line).
///
/// Tolerates blank lines, `#` comments, header rows (e.g. `x,z`), whitespace, and ignores
/// malformed lines safely without panicking.
pub fn parse_csv_chunks(content: &str) -> Vec<(i32, i32)> {
    let mut out = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split([',', ';', ' ', '\t']).filter(|p| !p.is_empty());
        let (Some(xs), Some(zs)) = (parts.next(), parts.next()) else {
            continue;
        };
        if let (Ok(cx), Ok(cz)) = (xs.parse::<i32>(), zs.parse::<i32>()) {
            out.push((cx, cz));
        }
    }
    out
}

/// Loads chunk coordinates from a CSV file path.
pub fn load_csv_chunks(path: &Path) -> Result<Vec<(i32, i32)>, String> {
    let content = std::fs::read_to_string(path)
        .map_err(|e| format!("Failed to read CSV '{}': {e}", path.display()))?;
    Ok(parse_csv_chunks(&content))
}

/// Deterministic, resumable chunk coordinate iterator covering all 6 Chunky patterns.
#[derive(Clone, Debug)]
pub struct ChunkIterator {
    selection: Selection,
    pattern: Pattern,
    min_cx: i32,
    max_cx: i32,
    min_cz: i32,
    max_cz: i32,
    center_cx: i32,
    center_cz: i32,
    cursor_index: u64,
    total_chunks: u64,
    /// Precomputed traversal sequence state.
    inner: IterState,
}

#[derive(Clone, Debug)]
enum IterState {
    Loop {
        cx: i32,
        cz: i32,
    },
    Spiral {
        x: i32,
        z: i32,
        dx: i32,
        dz: i32,
        segment_len: i32,
        segment_passed: i32,
        max_steps: u64,
        steps_done: u64,
    },
    Concentric {
        ring: i32,
        side: u8,
        offset: i32,
        max_ring: i32,
        emitted_center: bool,
    },
    Region {
        regions: Vec<(i32, i32)>,
        reg_idx: usize,
        local_idx: u16,
    },
    Csv {
        coords: Vec<(i32, i32)>,
        idx: usize,
    },
}

impl ChunkIterator {
    /// Creates a new iterator starting from `start_index` (number of matching chunks already
    /// yielded/processed).
    pub fn new(
        selection: Selection,
        start_index: u64,
        csv_coords: Vec<(i32, i32)>,
        world_regions: Vec<(i32, i32)>,
    ) -> Self {
        let (min_cx, max_cx, min_cz, max_cz) = selection.chunk_bounds();
        let center_cx = (selection.center_x / 16.0).floor() as i32;
        let center_cz = (selection.center_z / 16.0).floor() as i32;
        let total_chunks = selection.count_chunks(csv_coords.len());
        let pattern = selection.pattern;

        let inner = match pattern {
            Pattern::Loop => IterState::Loop {
                cx: min_cx,
                cz: min_cz,
            },
            Pattern::Spiral => {
                let rad_x = (center_cx - min_cx).abs().max((max_cx - center_cx).abs());
                let rad_z = (center_cz - min_cz).abs().max((max_cz - center_cz).abs());
                let side = (rad_x.max(rad_z) as u64).saturating_mul(2).saturating_add(1);
                IterState::Spiral {
                    x: 0,
                    z: 0,
                    dx: 1,
                    dz: 0,
                    segment_len: 1,
                    segment_passed: 0,
                    max_steps: side.saturating_mul(side),
                    steps_done: 0,
                }
            }
            Pattern::Concentric => {
                let rad_x = (center_cx - min_cx).abs().max((max_cx - center_cx).abs());
                let rad_z = (center_cz - min_cz).abs().max((max_cz - center_cz).abs());
                IterState::Concentric {
                    ring: 1,
                    side: 0,
                    offset: 0,
                    max_ring: rad_x.max(rad_z),
                    emitted_center: false,
                }
            }
            Pattern::Region => {
                let r_min_x = min_cx.div_euclid(32);
                let r_max_x = max_cx.div_euclid(32);
                let r_min_z = min_cz.div_euclid(32);
                let r_max_z = max_cz.div_euclid(32);
                let rc_x = center_cx.div_euclid(32);
                let rc_z = center_cz.div_euclid(32);

                let mut regions = Vec::new();
                for rz in r_min_z..=r_max_z {
                    for rx in r_min_x..=r_max_x {
                        regions.push((rx, rz));
                    }
                }
                // Order regions closest-first (concentric/spiral locality around center region).
                regions.sort_by_key(|&(rx, rz)| {
                    let dx = (rx - rc_x).abs();
                    let dz = (rz - rc_z).abs();
                    (dx.max(dz), dx + dz, rz, rx)
                });
                IterState::Region {
                    regions,
                    reg_idx: 0,
                    local_idx: 0,
                }
            }
            Pattern::World => {
                let r_min_x = min_cx.div_euclid(32);
                let r_max_x = max_cx.div_euclid(32);
                let r_min_z = min_cz.div_euclid(32);
                let r_max_z = max_cz.div_euclid(32);
                let mut regions: Vec<(i32, i32)> = if !world_regions.is_empty() {
                    world_regions
                        .into_iter()
                        .filter(|&(rx, rz)| rx >= r_min_x && rx <= r_max_x && rz >= r_min_z && rz <= r_max_z)
                        .collect()
                } else {
                    let mut all = Vec::new();
                    for rz in r_min_z..=r_max_z {
                        for rx in r_min_x..=r_max_x {
                            all.push((rx, rz));
                        }
                    }
                    all
                };
                regions.sort_by_key(|&(rx, rz)| (rz, rx));
                IterState::Region {
                    regions,
                    reg_idx: 0,
                    local_idx: 0,
                }
            }
            Pattern::Csv => IterState::Csv {
                coords: csv_coords,
                idx: 0,
            },
        };

        let mut it = Self {
            selection,
            pattern,
            min_cx,
            max_cx,
            min_cz,
            max_cz,
            center_cx,
            center_cz,
            cursor_index: 0,
            total_chunks,
            inner,
        };

        // Fast-forward to exact checkpoint index when resuming.
        for _ in 0..start_index {
            if it.next_chunk().is_none() {
                break;
            }
        }
        it
    }

    /// Number of matching chunks yielded so far (persisted resume cursor).
    pub fn index(&self) -> u64 {
        self.cursor_index
    }

    /// Total expected chunks in this selection.
    pub fn total(&self) -> u64 {
        self.total_chunks
    }

    /// Pattern used by this iterator.
    pub fn pattern(&self) -> Pattern {
        self.pattern
    }

    /// Returns the next chunk coordinate `(cx, cz)` inside the selection, or `None` when done.
    pub fn next_chunk(&mut self) -> Option<(i32, i32)> {
        loop {
            let candidate = self.next_raw()?;
            let accept = match self.pattern {
                Pattern::Csv => true,
                _ => {
                    candidate.0 >= self.min_cx
                        && candidate.0 <= self.max_cx
                        && candidate.1 >= self.min_cz
                        && candidate.1 <= self.max_cz
                        && self.selection.contains_chunk(candidate.0, candidate.1)
                }
            };
            if accept {
                self.cursor_index += 1;
                return Some(candidate);
            }
        }
    }

    fn next_raw(&mut self) -> Option<(i32, i32)> {
        match &mut self.inner {
            IterState::Loop { cx, cz } => {
                if *cz > self.max_cz {
                    return None;
                }
                let out = (*cx, *cz);
                if *cx >= self.max_cx {
                    *cx = self.min_cx;
                    *cz += 1;
                } else {
                    *cx += 1;
                }
                Some(out)
            }
            IterState::Spiral {
                x,
                z,
                dx,
                dz,
                segment_len,
                segment_passed,
                max_steps,
                steps_done,
            } => {
                if *steps_done >= *max_steps {
                    return None;
                }
                let out = (
                    self.center_cx.saturating_add(*x),
                    self.center_cz.saturating_add(*z),
                );
                *x += *dx;
                *z += *dz;
                *steps_done += 1;
                *segment_passed += 1;
                if *segment_passed == *segment_len {
                    *segment_passed = 0;
                    // Rotate direction 90 degrees clockwise: (dx, dz) -> (-dz, dx).
                    let tmp = *dx;
                    *dx = -*dz;
                    *dz = tmp;
                    if *dz == 0 {
                        *segment_len += 1;
                    }
                }
                Some(out)
            }
            IterState::Concentric {
                ring,
                side,
                offset,
                max_ring,
                emitted_center,
            } => {
                if !*emitted_center {
                    *emitted_center = true;
                    return Some((self.center_cx, self.center_cz));
                }
                if *ring > *max_ring {
                    return None;
                }
                let r = *ring;
                let off = *offset;
                let (rx, rz) = match *side {
                    0 => (-r + off, -r), // Top edge: left -> right
                    1 => (r, -r + off),  // Right edge: top -> bottom
                    2 => (r - off, r),   // Bottom edge: right -> left
                    _ => (-r, r - off),  // Left edge: bottom -> top
                };
                *offset += 1;
                if *offset >= r * 2 {
                    *offset = 0;
                    *side += 1;
                    if *side >= 4 {
                        *side = 0;
                        *ring += 1;
                    }
                }
                Some((
                    self.center_cx.saturating_add(rx),
                    self.center_cz.saturating_add(rz),
                ))
            }
            IterState::Region {
                regions,
                reg_idx,
                local_idx,
            } => {
                let &(rx, rz) = regions.get(*reg_idx)?;
                let lx = i32::from(*local_idx & 31);
                let lz = i32::from(*local_idx >> 5);
                *local_idx += 1;
                if *local_idx >= 1024 {
                    *local_idx = 0;
                    *reg_idx += 1;
                }
                Some((rx * 32 + lx, rz * 32 + lz))
            }
            IterState::Csv { coords, idx } => {
                let &coord = coords.get(*idx)?;
                *idx += 1;
                Some(coord)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn small_square() -> Selection {
        Selection {
            world: "world".to_owned(),
            shape: Shape::Square,
            pattern: Pattern::Concentric,
            center_x: 0.0,
            center_z: 0.0,
            radius_x: 40.0,
            radius_z: 40.0,
            csv_path: None,
        }
    }

    #[test]
    fn all_six_patterns_parse_and_cover_exact_set() {
        assert_eq!(Pattern::ALL.len(), 6);
        for p in Pattern::ALL {
            assert_eq!(Pattern::from_str(p.as_str()).expect("pattern parses"), p);
        }

        let mut expected = HashSet::new();
        let mut base = small_square();
        base.pattern = Pattern::Loop;
        let mut it = ChunkIterator::new(base, 0, Vec::new(), Vec::new());
        while let Some(c) = it.next_chunk() {
            assert!(expected.insert(c), "duplicate chunk {c:?} in Loop");
        }
        assert_eq!(expected.len() as u64, it.total());

        for p in [Pattern::Concentric, Pattern::Spiral, Pattern::Region, Pattern::World] {
            let mut sel = small_square();
            sel.pattern = p;
            let mut seen = HashSet::new();
            let mut it = ChunkIterator::new(sel, 0, Vec::new(), Vec::new());
            while let Some(c) = it.next_chunk() {
                assert!(seen.insert(c), "duplicate chunk {c:?} in {p:?}");
            }
            assert_eq!(seen, expected, "pattern {p:?} mismatch");
        }
    }

    #[test]
    fn csv_pattern_parses_and_ignores_headers_and_bad_lines() {
        let csv = "# header comment\nx,z\n 0, 0\n1,-2\nbad,line\n\n3;4\n";
        let coords = parse_csv_chunks(csv);
        assert_eq!(coords, vec![(0, 0), (1, -2), (3, 4)]);

        let mut sel = small_square();
        sel.pattern = Pattern::Csv;
        let mut it = ChunkIterator::new(sel, 0, coords.clone(), Vec::new());
        let collected: Vec<_> = std::iter::from_fn(|| it.next_chunk()).collect();
        assert_eq!(collected, coords);
        assert_eq!(it.total(), 3);
    }

    #[test]
    fn all_patterns_resume_deterministically_from_checkpoint() {
        let csv_coords = vec![(0, 0), (1, 0), (2, 0), (2, 1), (3, 5), (-4, -2)];
        for p in Pattern::ALL {
            let mut sel = small_square();
            sel.pattern = p;
            sel.shape = if p == Pattern::Csv { Shape::Square } else { Shape::Circle };

            let mut full = ChunkIterator::new(sel.clone(), 0, csv_coords.clone(), Vec::new());
            let all: Vec<_> = std::iter::from_fn(|| full.next_chunk()).collect();
            assert!(!all.is_empty());

            let split = all.len() / 2;
            let mut resumed = ChunkIterator::new(sel, split as u64, csv_coords.clone(), Vec::new());
            assert_eq!(resumed.index(), split as u64);
            let tail: Vec<_> = std::iter::from_fn(|| resumed.next_chunk()).collect();
            assert_eq!(tail, &all[split..], "resume mismatch for pattern {p:?}");
        }
    }

    #[test]
    fn corners_helper_sets_center_and_radii() {
        let mut sel = Selection::default();
        sel.set_corners(-100.0, -200.0, 300.0, 200.0);
        assert_eq!(sel.center_x, 100.0);
        assert_eq!(sel.center_z, 0.0);
        assert_eq!(sel.radius_x, 200.0);
        assert_eq!(sel.radius_z, 200.0);
        assert_eq!(sel.shape, Shape::Square);

        sel.set_corners(0.0, 0.0, 200.0, 100.0);
        assert_eq!(sel.shape, Shape::Rectangle);
    }

    #[test]
    fn world_pattern_filters_to_provided_regions() {
        let mut sel = small_square();
        sel.pattern = Pattern::World;
        sel.radius_x = 1000.0;
        sel.radius_z = 1000.0;
        let mut it = ChunkIterator::new(sel, 0, Vec::new(), vec![(0, 0)]);
        let chunks: Vec<_> = std::iter::from_fn(|| it.next_chunk()).collect();
        assert!(!chunks.is_empty());
        assert!(chunks.iter().all(|&(cx, cz)| (0..32).contains(&cx) && (0..32).contains(&cz)));
    }
}
