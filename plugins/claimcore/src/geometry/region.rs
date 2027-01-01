//! Exact rectilinear boolean region engine (`CellRegion`) using compressed X/Z grid bands.
//!
//! Mirrors GP3D v20's band/run algebra for union, subtract, intersect, overlap, connectivity,
//! expansion (for minimum gap checks), and boundary loop extraction without floating-point error.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::geometry::polygon::{OrthogonalPolygon, Point2D, Rect2D, simplify_collinear};

/// Exact rectilinear 2D region represented as a set of axis-aligned half-open rectangles `[x1,x2) x [z1,z2)`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CellRegion {
    xs: Vec<i32>,
    zs: Vec<i32>,
    /// Row-major occupancy grid of size `(zs.len() - 1) * (xs.len() - 1)`.
    cells: Vec<bool>,
}

impl CellRegion {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn from_rect(rect: &Rect2D) -> Self {
        let x2 = rect.max_x.saturating_add(1);
        let z2 = rect.max_z.saturating_add(1);
        if x2 <= rect.min_x || z2 <= rect.min_z {
            return Self::empty();
        }
        Self {
            xs: vec![rect.min_x, x2],
            zs: vec![rect.min_z, z2],
            cells: vec![true],
        }
    }

    pub fn from_polygon(poly: &OrthogonalPolygon) -> Self {
        let mut xs: Vec<i32> = poly.vertices.iter().map(|p| p.x).collect();
        let mut zs: Vec<i32> = poly.vertices.iter().map(|p| p.z).collect();
        xs.sort_unstable();
        xs.dedup();
        zs.sort_unstable();
        zs.dedup();
        if xs.len() < 2 || zs.len() < 2 {
            return Self::empty();
        }
        let cols = xs.len() - 1;
        let rows = zs.len() - 1;
        let mut cells = vec![false; cols * rows];
        for r in 0..rows {
            let cz_odd = i64::from(zs[r]) + i64::from(zs[r + 1]);
            for c in 0..cols {
                let cx_odd = i64::from(xs[c]) + i64::from(xs[c + 1]);
                if point_in_poly_doubled(cx_odd, cz_odd, &poly.vertices) {
                    cells[r * cols + c] = true;
                }
            }
        }
        Self { xs, zs, cells }
    }

    pub fn is_empty(&self) -> bool {
        self.cells.iter().all(|&b| !b)
    }

    pub fn area(&self) -> i64 {
        if self.xs.len() < 2 || self.zs.len() < 2 {
            return 0;
        }
        let cols = self.xs.len() - 1;
        let rows = self.zs.len() - 1;
        let mut total: i64 = 0;
        for r in 0..rows {
            let h = i64::from(self.zs[r + 1]) - i64::from(self.zs[r]);
            for c in 0..cols {
                if self.cells[r * cols + c] {
                    let w = i64::from(self.xs[c + 1]) - i64::from(self.xs[c]);
                    total = total.saturating_add(w.saturating_mul(h));
                }
            }
        }
        total
    }

    pub fn contains_block(&self, x: i32, z: i32) -> bool {
        if self.xs.len() < 2 || self.zs.len() < 2 {
            return false;
        }
        let Ok(c) = self.xs.binary_search(&x).or_else(|i| {
            if i > 0 && i < self.xs.len() {
                Ok(i - 1)
            } else {
                Err(())
            }
        }) else {
            return false;
        };
        let Ok(r) = self.zs.binary_search(&z).or_else(|i| {
            if i > 0 && i < self.zs.len() {
                Ok(i - 1)
            } else {
                Err(())
            }
        }) else {
            return false;
        };
        let cols = self.xs.len() - 1;
        if c >= cols || r >= self.zs.len() - 1 {
            return false;
        }
        self.cells[r * cols + c]
    }

    fn combine(&self, other: &Self, op: impl Fn(bool, bool) -> bool) -> Self {
        let mut xs = Vec::with_capacity(self.xs.len() + other.xs.len());
        xs.extend_from_slice(&self.xs);
        xs.extend_from_slice(&other.xs);
        xs.sort_unstable();
        xs.dedup();
        let mut zs = Vec::with_capacity(self.zs.len() + other.zs.len());
        zs.extend_from_slice(&self.zs);
        zs.extend_from_slice(&other.zs);
        zs.sort_unstable();
        zs.dedup();
        if xs.len() < 2 || zs.len() < 2 {
            return Self::empty();
        }
        let cols = xs.len() - 1;
        let rows = zs.len() - 1;
        let mut cells = vec![false; cols * rows];
        for r in 0..rows {
            let z = zs[r];
            for c in 0..cols {
                let x = xs[c];
                let a = self.contains_block(x, z);
                let b = other.contains_block(x, z);
                cells[r * cols + c] = op(a, b);
            }
        }
        Self { xs, zs, cells }
    }

    pub fn union(&self, other: &Self) -> Self {
        self.combine(other, |a, b| a || b)
    }

    pub fn intersect(&self, other: &Self) -> Self {
        self.combine(other, |a, b| a && b)
    }

    pub fn subtract(&self, other: &Self) -> Self {
        self.combine(other, |a, b| a && !b)
    }

    pub fn overlaps(&self, other: &Self) -> bool {
        !self.intersect(other).is_empty()
    }

    /// Expands every filled cell by `pad` blocks (Minkowski sum with square `[-pad, pad]`) for gap checks.
    pub fn expanded(&self, pad: i32) -> Self {
        let p = pad.max(0);
        if p == 0 || self.is_empty() {
            return self.clone();
        }
        let cols = self.xs.len() - 1;
        let rows = self.zs.len() - 1;
        let mut acc = Self::empty();
        for r in 0..rows {
            for c in 0..cols {
                if self.cells[r * cols + c] {
                    let rect = Rect2D {
                        min_x: self.xs[c].saturating_sub(p),
                        min_z: self.zs[r].saturating_sub(p),
                        max_x: self.xs[c + 1].saturating_sub(1).saturating_add(p),
                        max_z: self.zs[r + 1].saturating_sub(1).saturating_add(p),
                    };
                    acc = acc.union(&Self::from_rect(&rect));
                }
            }
        }
        acc
    }

    /// Returns `true` if all filled cells form a single edge-connected component.
    pub fn is_connected(&self) -> bool {
        if self.xs.len() < 2 || self.zs.len() < 2 {
            return false;
        }
        let cols = self.xs.len() - 1;
        let rows = self.zs.len() - 1;
        let total_filled = self.cells.iter().filter(|&&b| b).count();
        if total_filled == 0 {
            return false;
        }
        let start = self.cells.iter().position(|&b| b).unwrap_or(0);
        let mut visited = vec![false; cols * rows];
        let mut q = VecDeque::new();
        visited[start] = true;
        q.push_back(start);
        let mut seen = 0usize;
        while let Some(idx) = q.pop_front() {
            seen += 1;
            let r = idx / cols;
            let c = idx % cols;
            let neighbors = [
                (r.checked_sub(1), Some(c)),
                (if r + 1 < rows { Some(r + 1) } else { None }, Some(c)),
                (Some(r), c.checked_sub(1)),
                (Some(r), if c + 1 < cols { Some(c + 1) } else { None }),
            ];
            for (nr, nc) in neighbors {
                if let (Some(nr), Some(nc)) = (nr, nc) {
                    let ni = nr * cols + nc;
                    if self.cells[ni] && !visited[ni] {
                        visited[ni] = true;
                        q.push_back(ni);
                    }
                }
            }
        }
        seen == total_filled
    }

    /// Decomposes the region into non-overlapping inclusive rectangles (row-strip runs).
    pub fn to_rects(&self) -> Vec<Rect2D> {
        let mut out = Vec::new();
        if self.xs.len() < 2 || self.zs.len() < 2 {
            return out;
        }
        let cols = self.xs.len() - 1;
        let rows = self.zs.len() - 1;
        for r in 0..rows {
            let mut c = 0;
            while c < cols {
                if !self.cells[r * cols + c] {
                    c += 1;
                    continue;
                }
                let start = c;
                while c < cols && self.cells[r * cols + c] {
                    c += 1;
                }
                out.push(Rect2D {
                    min_x: self.xs[start],
                    min_z: self.zs[r],
                    max_x: self.xs[c].saturating_sub(1),
                    max_z: self.zs[r + 1].saturating_sub(1),
                });
            }
        }
        out
    }

    /// Traces the outer boundary loops of a filled region into simplified orthogonal polygons.
    pub fn extract_loops(&self) -> Vec<Vec<Point2D>> {
        if self.xs.len() < 2 || self.zs.len() < 2 {
            return Vec::new();
        }
        let cols = self.xs.len() - 1;
        let rows = self.zs.len() - 1;
        let filled = |r: isize, c: isize| -> bool {
            if r < 0 || c < 0 || r >= rows as isize || c >= cols as isize {
                return false;
            }
            self.cells[r as usize * cols + c as usize]
        };

        // Directed boundary edges keeping interior on the right side (clockwise outer loop).
        let mut edges: BTreeMap<Point2D, Vec<Point2D>> = BTreeMap::new();
        let mut add_edge = |a: Point2D, b: Point2D| {
            edges.entry(a).or_default().push(b);
        };
        for r in 0..rows {
            for c in 0..cols {
                if !self.cells[r * cols + c] {
                    continue;
                }
                let x0 = self.xs[c];
                let x1 = self.xs[c + 1];
                let z0 = self.zs[r];
                let z1 = self.zs[r + 1];
                if !filled(r as isize - 1, c as isize) {
                    add_edge(Point2D::new(x0, z0), Point2D::new(x1, z0));
                }
                if !filled(r as isize, c as isize + 1) {
                    add_edge(Point2D::new(x1, z0), Point2D::new(x1, z1));
                }
                if !filled(r as isize + 1, c as isize) {
                    add_edge(Point2D::new(x1, z1), Point2D::new(x0, z1));
                }
                if !filled(r as isize, c as isize - 1) {
                    add_edge(Point2D::new(x0, z1), Point2D::new(x0, z0));
                }
            }
        }

        let mut used: BTreeSet<(Point2D, Point2D)> = BTreeSet::new();
        let mut loops = Vec::new();
        let starts: Vec<(Point2D, Point2D)> = edges
            .iter()
            .flat_map(|(&from, tos)| tos.iter().map(move |&to| (from, to)))
            .collect();

        for (start_a, start_b) in starts {
            if used.contains(&(start_a, start_b)) {
                continue;
            }
            let mut ring = vec![start_a];
            let mut cur_from = start_a;
            let mut cur_to = start_b;
            used.insert((cur_from, cur_to));

            let mut guard = 0usize;
            while cur_to != start_a && guard < 4096 {
                guard += 1;
                ring.push(cur_to);
                let Some(nexts) = edges.get(&cur_to) else {
                    break;
                };
                let next = nexts
                    .iter()
                    .copied()
                    .find(|&n| !used.contains(&(cur_to, n)) && n != cur_from)
                    .or_else(|| nexts.iter().copied().find(|&n| !used.contains(&(cur_to, n))));
                let Some(next_pt) = next else {
                    break;
                };
                used.insert((cur_to, next_pt));
                cur_from = cur_to;
                cur_to = next_pt;
            }
            let simplified = simplify_collinear(&ring);
            if simplified.len() >= 4 {
                loops.push(simplified);
            }
        }
        loops
    }
}

fn point_in_poly_doubled(px2: i64, pz2: i64, verts: &[Point2D]) -> bool {
    let mut inside = false;
    let n = verts.len();
    for i in 0..n {
        let a = verts[i];
        let b = verts[(i + 1) % n];
        if a.x == b.x {
            let ex2 = i64::from(a.x) * 2;
            let z_lo = i64::from(a.z.min(b.z)) * 2;
            let z_hi = i64::from(a.z.max(b.z)) * 2;
            if pz2 > z_lo && pz2 < z_hi && ex2 > px2 {
                inside = !inside;
            }
        }
    }
    inside
}
