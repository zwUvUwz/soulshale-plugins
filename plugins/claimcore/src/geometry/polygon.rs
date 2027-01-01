//! Orthogonal (rectilinear) polygon geometry ported and hardened from GP3D v20.
//!
//! Block coordinates are treated inclusively for bounds: a single-block rect `(0,0)..=(4,4)` has
//! width `5`, area `25`, and outer continuous corner ring `(0,0) -> (5,0) -> (5,5) -> (0,5)`.

use serde::{Deserialize, Serialize};

use crate::error::{ClaimError, ClaimResult};
use crate::geometry::region::CellRegion;

/// Integer 2D corner coordinate in block-corner space (half-open `[min, max)` convention).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Point2D {
    pub x: i32,
    pub z: i32,
}

impl Point2D {
    pub const fn new(x: i32, z: i32) -> Self {
        Self { x, z }
    }
}

/// Simple axis-aligned rectangle stored with inclusive block bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rect2D {
    pub min_x: i32,
    pub min_z: i32,
    pub max_x: i32,
    pub max_z: i32,
}

impl Rect2D {
    /// Normalizes corners into inclusive bounds.
    pub fn new(x1: i32, z1: i32, x2: i32, z2: i32) -> Self {
        Self {
            min_x: x1.min(x2),
            min_z: z1.min(z2),
            max_x: x1.max(x2),
            max_z: z1.max(z2),
        }
    }

    pub fn width(&self) -> i64 {
        i64::from(self.max_x) - i64::from(self.min_x) + 1
    }

    pub fn length(&self) -> i64 {
        i64::from(self.max_z) - i64::from(self.min_z) + 1
    }

    pub fn min_side(&self) -> i64 {
        self.width().min(self.length())
    }

    pub fn area(&self) -> i64 {
        self.width().saturating_mul(self.length())
    }

    pub fn contains(&self, x: i32, z: i32) -> bool {
        x >= self.min_x && x <= self.max_x && z >= self.min_z && z <= self.max_z
    }

    pub fn contains_rect(&self, other: &Rect2D) -> bool {
        other.min_x >= self.min_x
            && other.max_x <= self.max_x
            && other.min_z >= self.min_z
            && other.max_z <= self.max_z
    }

    pub fn overlaps(&self, other: &Rect2D, gap: i32) -> bool {
        let g = i64::from(gap.max(0));
        let a_min_x = i64::from(self.min_x) - g;
        let a_max_x = i64::from(self.max_x) + g;
        let a_min_z = i64::from(self.min_z) - g;
        let a_max_z = i64::from(self.max_z) + g;
        a_min_x <= i64::from(other.max_x)
            && a_max_x >= i64::from(other.min_x)
            && a_min_z <= i64::from(other.max_z)
            && a_max_z >= i64::from(other.min_z)
    }

    /// Converts inclusive block rect to half-open corner vertices for BlueMap / `OrthogonalPolygon`.
    pub fn to_corners(&self) -> Vec<Point2D> {
        let x1 = self.min_x;
        let z1 = self.min_z;
        let x2 = self.max_x.saturating_add(1);
        let z2 = self.max_z.saturating_add(1);
        vec![
            Point2D::new(x1, z1),
            Point2D::new(x2, z1),
            Point2D::new(x2, z2),
            Point2D::new(x1, z2),
        ]
    }

    /// Converts to BlueMap `[x, z]` floating-point ring covering full outer block faces.
    pub fn to_bluemap_ring(&self) -> Vec<[f64; 2]> {
        self.to_corners()
            .into_iter()
            .map(|p| [f64::from(p.x), f64::from(p.z)])
            .collect()
    }
}

/// Closed rectilinear (orthogonal) polygon stored in half-open block-corner space `[min, max)`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrthogonalPolygon {
    /// Ordered ring vertices (no duplicate closing point).
    pub vertices: Vec<Point2D>,
}

impl OrthogonalPolygon {
    /// Constructs and validates an orthogonal polygon.
    pub fn new(raw_vertices: Vec<Point2D>, max_vertices: usize) -> ClaimResult<Self> {
        let cleaned = simplify_collinear(&raw_vertices);
        let poly = Self { vertices: cleaned };
        poly.validate(max_vertices)?;
        Ok(poly)
    }

    /// Creates a polygon directly from an inclusive [`Rect2D`].
    pub fn from_rect(rect: &Rect2D) -> Self {
        Self {
            vertices: rect.to_corners(),
        }
    }

    /// Validates vertex count, orthogonality, non-zero area, and absence of self-intersections.
    pub fn validate(&self, max_vertices: usize) -> ClaimResult<()> {
        let n = self.vertices.len();
        if n < 4 || !n.is_multiple_of(2) {
            return Err(ClaimError::InvalidGeometry(format!(
                "orthogonal polygon needs an even vertex count >= 4, got {n}"
            )));
        }
        if n > max_vertices {
            return Err(ClaimError::InvalidGeometry(format!(
                "polygon vertex count {n} exceeds limit {max_vertices}"
            )));
        }
        let mut prev_horizontal: Option<bool> = None;
        for i in 0..n {
            let a = self.vertices[i];
            let b = self.vertices[(i + 1) % n];
            let dx = b.x != a.x;
            let dz = b.z != a.z;
            if dx == dz {
                return Err(ClaimError::InvalidGeometry(format!(
                    "edge {i} ({a:?} -> {b:?}) is not axis-aligned or has zero length"
                )));
            }
            let horiz = dx;
            if let Some(prev) = prev_horizontal
                && prev == horiz
            {
                return Err(ClaimError::InvalidGeometry(format!(
                    "edge {i} is collinear with previous edge"
                )));
            }
            prev_horizontal = Some(horiz);
        }
        // Check non-adjacent edge intersections.
        for i in 0..n {
            let a1 = self.vertices[i];
            let a2 = self.vertices[(i + 1) % n];
            for j in (i + 1)..n {
                if j == i || j == (i + 1) % n || i == (j + 1) % n {
                    continue;
                }
                let b1 = self.vertices[j];
                let b2 = self.vertices[(j + 1) % n];
                if segments_intersect_or_touch(a1, a2, b1, b2) {
                    return Err(ClaimError::InvalidGeometry(format!(
                        "polygon self-intersects between edge {i} and edge {j}"
                    )));
                }
            }
        }
        if self.area() <= 0 {
            return Err(ClaimError::InvalidGeometry(
                "polygon must have positive area".to_owned(),
            ));
        }
        Ok(())
    }

    /// Computes exact unsigned integer area via the shoelace formula.
    pub fn area(&self) -> i64 {
        let n = self.vertices.len();
        if n < 3 {
            return 0;
        }
        let mut sum: i128 = 0;
        for i in 0..n {
            let a = self.vertices[i];
            let b = self.vertices[(i + 1) % n];
            sum += i128::from(a.x) * i128::from(b.z) - i128::from(b.x) * i128::from(a.z);
        }
        i64::try_from(sum.unsigned_abs() / 2).unwrap_or(i64::MAX)
    }

    /// Returns inclusive block bounding box enclosing all blocks inside this polygon.
    pub fn bounding_box(&self) -> Rect2D {
        let mut min_x = i32::MAX;
        let mut max_x = i32::MIN;
        let mut min_z = i32::MAX;
        let mut max_z = i32::MIN;
        for p in &self.vertices {
            min_x = min_x.min(p.x);
            max_x = max_x.max(p.x);
            min_z = min_z.min(p.z);
            max_z = max_z.max(p.z);
        }
        Rect2D {
            min_x,
            min_z,
            max_x: max_x.saturating_sub(1),
            max_z: max_z.saturating_sub(1),
        }
    }

    /// Exact point-in-block test using half-open unit cell `(x + 0.5, z + 0.5)`.
    pub fn contains_block(&self, x: i32, z: i32) -> bool {
        let px = i64::from(x) * 2 + 1;
        let pz = i64::from(z) * 2 + 1;
        let mut inside = false;
        let n = self.vertices.len();
        for i in 0..n {
            let a = self.vertices[i];
            let b = self.vertices[(i + 1) % n];
            if a.x == b.x {
                let ex = i64::from(a.x) * 2;
                let z_lo = i64::from(a.z.min(b.z)) * 2;
                let z_hi = i64::from(a.z.max(b.z)) * 2;
                if pz > z_lo && pz < z_hi && ex > px {
                    inside = !inside;
                }
            }
        }
        inside
    }

    /// Exact overlap test against another polygon (with optional inclusive block gap).
    pub fn overlaps_polygon(&self, other: &OrthogonalPolygon, gap: i32) -> bool {
        let r_a = CellRegion::from_polygon(self);
        let r_b = CellRegion::from_polygon(other);
        if gap <= 0 {
            return r_a.overlaps(&r_b);
        }
        r_a.expanded(gap).overlaps(&r_b)
    }

    /// Exact overlap test against an inclusive [`Rect2D`].
    pub fn overlaps_rect(&self, rect: &Rect2D, gap: i32) -> bool {
        let expanded = Rect2D {
            min_x: rect.min_x.saturating_sub(gap.max(0)),
            min_z: rect.min_z.saturating_sub(gap.max(0)),
            max_x: rect.max_x.saturating_add(gap.max(0)),
            max_z: rect.max_z.saturating_add(gap.max(0)),
        };
        let r_a = CellRegion::from_polygon(self);
        let r_b = CellRegion::from_rect(&expanded);
        r_a.overlaps(&r_b)
    }

    /// Converts polygon ring to BlueMap `[x, z]` floating-point coordinates.
    pub fn to_bluemap_ring(&self) -> Vec<[f64; 2]> {
        self.vertices
            .iter()
            .map(|p| [f64::from(p.x), f64::from(p.z)])
            .collect()
    }

    /// Moves edge `edge_idx` outward/inward by `delta` along its perpendicular axis.
    pub fn shift_edge(&self, edge_idx: usize, delta: i32, max_vertices: usize) -> ClaimResult<Self> {
        let n = self.vertices.len();
        if n < 4 || edge_idx >= n {
            return Err(ClaimError::InvalidGeometry("invalid edge index".to_owned()));
        }
        let mut next = self.vertices.clone();
        let i1 = edge_idx;
        let i2 = (edge_idx + 1) % n;
        let horizontal = next[i1].z == next[i2].z;
        if horizontal {
            next[i1].z = next[i1].z.saturating_add(delta);
            next[i2].z = next[i2].z.saturating_add(delta);
        } else {
            next[i1].x = next[i1].x.saturating_add(delta);
            next[i2].x = next[i2].x.saturating_add(delta);
        }
        Self::new(next, max_vertices)
    }
}

/// Removes duplicate adjacent vertices and collinear midpoints from a closed loop.
pub fn simplify_collinear(input: &[Point2D]) -> Vec<Point2D> {
    let mut pts: Vec<Point2D> = Vec::with_capacity(input.len());
    for &p in input {
        if pts.last().copied() != Some(p) {
            pts.push(p);
        }
    }
    while pts.len() >= 2 && pts.first() == pts.last() {
        pts.pop();
    }
    loop {
        if pts.len() < 4 {
            break;
        }
        let mut removed = false;
        let n = pts.len();
        for i in 0..n {
            let prev = pts[(i + n - 1) % n];
            let curr = pts[i];
            let next = pts[(i + 1) % n];
            if (prev.x == curr.x && curr.x == next.x) || (prev.z == curr.z && curr.z == next.z) {
                pts.remove(i);
                removed = true;
                break;
            }
        }
        if !removed {
            break;
        }
    }
    pts
}

fn segments_intersect_or_touch(a1: Point2D, a2: Point2D, b1: Point2D, b2: Point2D) -> bool {
    let (ax1, ax2) = (a1.x.min(a2.x), a1.x.max(a2.x));
    let (az1, az2) = (a1.z.min(a2.z), a1.z.max(a2.z));
    let (bx1, bx2) = (b1.x.min(b2.x), b1.x.max(b2.x));
    let (bz1, bz2) = (b1.z.min(b2.z), b1.z.max(b2.z));
    ax1 <= bx2 && ax2 >= bx1 && az1 <= bz2 && az2 >= bz1
}
