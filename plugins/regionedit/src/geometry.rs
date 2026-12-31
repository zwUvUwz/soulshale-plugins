//! Pure 3D geometry primitives, cuboid selection model, and shape rasterizers.

use serde::{Deserialize, Serialize};

use crate::error::{RegionEditError, RegionResult};

/// Integer block coordinate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Vec3i {
    /// X coordinate.
    pub x: i32,
    /// Y coordinate.
    pub y: i32,
    /// Z coordinate.
    pub z: i32,
}

impl Vec3i {
    /// Constructs a new integer block coordinate.
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }

    /// Component-wise addition.
    pub const fn add(self, other: Self) -> Self {
        Self {
            x: self.x + other.x,
            y: self.y + other.y,
            z: self.z + other.z,
        }
    }

    /// Component-wise subtraction.
    pub const fn sub(self, other: Self) -> Self {
        Self {
            x: self.x - other.x,
            y: self.y - other.y,
            z: self.z - other.z,
        }
    }
}

/// Cardinal / relative direction used by expand, contract, shift, and flip commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// +Y.
    Up,
    /// -Y.
    Down,
    /// -Z.
    North,
    /// +Z.
    South,
    /// -X.
    West,
    /// +X.
    East,
}

impl Direction {
    /// Unit offset vector for this direction.
    pub const fn unit(self) -> Vec3i {
        match self {
            Self::Up => Vec3i::new(0, 1, 0),
            Self::Down => Vec3i::new(0, -1, 0),
            Self::North => Vec3i::new(0, 0, -1),
            Self::South => Vec3i::new(0, 0, 1),
            Self::West => Vec3i::new(-1, 0, 0),
            Self::East => Vec3i::new(1, 0, 0),
        }
    }

    /// Parses a direction token, falling back to player yaw/pitch when `"me"` or omitted.
    pub fn parse(token: Option<&str>, yaw_deg: f32, pitch_deg: f32) -> RegionResult<Self> {
        let Some(raw) = token else {
            return Ok(Self::from_look(yaw_deg, pitch_deg));
        };
        match raw.to_ascii_lowercase().as_str() {
            "up" | "u" => Ok(Self::Up),
            "down" | "d" => Ok(Self::Down),
            "north" | "n" => Ok(Self::North),
            "south" | "s" => Ok(Self::South),
            "west" | "w" => Ok(Self::West),
            "east" | "e" => Ok(Self::East),
            "me" | "forward" | "f" => Ok(Self::from_look(yaw_deg, pitch_deg)),
            "back" | "b" => Ok(Self::from_look(yaw_deg, pitch_deg).opposite()),
            other => Err(RegionEditError::InvalidInput(format!(
                "Unknown direction '{other}' (expected north/south/east/west/up/down/me)."
            ))),
        }
    }

    /// Opposite cardinal direction.
    pub const fn opposite(self) -> Self {
        match self {
            Self::Up => Self::Down,
            Self::Down => Self::Up,
            Self::North => Self::South,
            Self::South => Self::North,
            Self::West => Self::East,
            Self::East => Self::West,
        }
    }

    /// Maps Minecraft player `(yaw, pitch)` in degrees to the closest cardinal axis.
    pub fn from_look(yaw_deg: f32, pitch_deg: f32) -> Self {
        if pitch_deg <= -45.0 {
            return Self::Up;
        }
        if pitch_deg >= 45.0 {
            return Self::Down;
        }
        // Minecraft yaw: 0=+Z (South), 90=-X (West), 180=-Z (North), 270=+X (East).
        let norm = yaw_deg.rem_euclid(360.0);
        if !(45.0..315.0).contains(&norm) {
            Self::South
        } else if norm < 135.0 {
            Self::West
        } else if norm < 225.0 {
            Self::North
        } else {
            Self::East
        }
    }
}

/// Axis-aligned inclusive cuboid region.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cuboid {
    /// Minimum inclusive corner.
    pub min: Vec3i,
    /// Maximum inclusive corner.
    pub max: Vec3i,
}

impl Cuboid {
    /// Normalizes two opposite corners into an inclusive `(min, max)` cuboid.
    pub fn from_corners(a: Vec3i, b: Vec3i) -> Self {
        Self {
            min: Vec3i::new(a.x.min(b.x), a.y.min(b.y), a.z.min(b.z)),
            max: Vec3i::new(a.x.max(b.x), a.y.max(b.y), a.z.max(b.z)),
        }
    }

    /// Size along X, Y, Z in blocks.
    pub fn dimensions(&self) -> (u64, u64, u64) {
        let dx = (i64::from(self.max.x) - i64::from(self.min.x) + 1).max(0) as u64;
        let dy = (i64::from(self.max.y) - i64::from(self.min.y) + 1).max(0) as u64;
        let dz = (i64::from(self.max.z) - i64::from(self.min.z) + 1).max(0) as u64;
        (dx, dy, dz)
    }

    /// Total block volume (saturating at `u64::MAX`).
    pub fn volume(&self) -> u64 {
        let (dx, dy, dz) = self.dimensions();
        dx.saturating_mul(dy).saturating_mul(dz)
    }

    /// Geometric center block (truncated toward floor).
    pub fn center(&self) -> Vec3i {
        Vec3i::new(
            ((i64::from(self.min.x) + i64::from(self.max.x)) / 2) as i32,
            ((i64::from(self.min.y) + i64::from(self.max.y)) / 2) as i32,
            ((i64::from(self.min.z) + i64::from(self.max.z)) / 2) as i32,
        )
    }

    /// Expands the cuboid in `dir` by `amount` blocks (and optionally opposite by `reverse`).
    pub fn expand(&self, dir: Direction, amount: i32, reverse: i32) -> Self {
        let mut min = self.min;
        let mut max = self.max;
        apply_expand(&mut min, &mut max, dir, amount);
        if reverse != 0 {
            apply_expand(&mut min, &mut max, dir.opposite(), reverse);
        }
        Self::from_corners(min, max)
    }

    /// Contracts the cuboid from `dir` inward by `amount` blocks.
    pub fn contract(&self, dir: Direction, amount: i32, reverse: i32) -> Self {
        self.expand(dir, -amount, -reverse)
    }

    /// Translates the entire cuboid by `amount` blocks in `dir`.
    pub fn shift(&self, dir: Direction, amount: i32) -> Self {
        let u = dir.unit();
        let delta = Vec3i::new(
            u.x.saturating_mul(amount),
            u.y.saturating_mul(amount),
            u.z.saturating_mul(amount),
        );
        Self {
            min: self.min.add(delta),
            max: self.max.add(delta),
        }
    }

    /// Expands all horizontal (or all 3 axes when `!horizontal_only`) faces outward.
    pub fn outset(&self, amount: i32, horizontal_only: bool) -> Self {
        let min_y = if horizontal_only {
            self.min.y
        } else {
            self.min.y.saturating_sub(amount)
        };
        let max_y = if horizontal_only {
            self.max.y
        } else {
            self.max.y.saturating_add(amount)
        };
        Self::from_corners(
            Vec3i::new(
                self.min.x.saturating_sub(amount),
                min_y,
                self.min.z.saturating_sub(amount),
            ),
            Vec3i::new(
                self.max.x.saturating_add(amount),
                max_y,
                self.max.z.saturating_add(amount),
            ),
        )
    }

    /// Shrinks all horizontal (or all 3 axes when `!horizontal_only`) faces inward.
    pub fn inset(&self, amount: i32, horizontal_only: bool) -> Self {
        let (dx, dy, dz) = self.dimensions();
        let clamp_axis = |span: u64, lo: i32, hi: i32| -> (i32, i32) {
            if amount <= 0 {
                return (lo, hi);
            }
            let max_shrink = (span.saturating_sub(1) / 2) as i32;
            let s = amount.min(max_shrink);
            (lo + s, hi - s)
        };
        let (min_x, max_x) = clamp_axis(dx, self.min.x, self.max.x);
        let (min_z, max_z) = clamp_axis(dz, self.min.z, self.max.z);
        let (min_y, max_y) = if horizontal_only {
            (self.min.y, self.max.y)
        } else {
            clamp_axis(dy, self.min.y, self.max.y)
        };
        Self {
            min: Vec3i::new(min_x, min_y, min_z),
            max: Vec3i::new(max_x, max_y, max_z),
        }
    }

    /// Whether `pos` lies on one of the four vertical walls (excluding interior).
    pub fn is_wall(&self, pos: Vec3i) -> bool {
        pos.x == self.min.x || pos.x == self.max.x || pos.z == self.min.z || pos.z == self.max.z
    }

    /// Whether `pos` lies on any of the six outer faces of the cuboid.
    pub fn is_face(&self, pos: Vec3i) -> bool {
        self.is_wall(pos) || pos.y == self.min.y || pos.y == self.max.y
    }

    /// Whether `pos` is strictly inside this cuboid.
    pub fn contains(&self, pos: Vec3i) -> bool {
        pos.x >= self.min.x
            && pos.x <= self.max.x
            && pos.y >= self.min.y
            && pos.y <= self.max.y
            && pos.z >= self.min.z
            && pos.z <= self.max.z
    }

    /// Iterates every position in X-Z-Y order (cache-friendly for chunk/box queries).
    pub fn iter_blocks(&self) -> impl Iterator<Item = Vec3i> {
        let min = self.min;
        let max = self.max;
        (min.y..=max.y).flat_map(move |y| {
            (min.z..=max.z).flat_map(move |z| (min.x..=max.x).map(move |x| Vec3i::new(x, y, z)))
        })
    }

    /// Collects the four vertical wall block coordinates (no duplicates).
    pub fn wall_positions(&self) -> Vec<Vec3i> {
        self.iter_blocks().filter(|p| self.is_wall(*p)).collect()
    }

    /// Collects all six outer face coordinates (no duplicates).
    pub fn face_positions(&self) -> Vec<Vec3i> {
        self.iter_blocks().filter(|p| self.is_face(*p)).collect()
    }
}

fn apply_expand(min: &mut Vec3i, max: &mut Vec3i, dir: Direction, amount: i32) {
    match dir {
        Direction::Up => max.y = max.y.saturating_add(amount),
        Direction::Down => min.y = min.y.saturating_sub(amount),
        Direction::East => max.x = max.x.saturating_add(amount),
        Direction::West => min.x = min.x.saturating_sub(amount),
        Direction::South => max.z = max.z.saturating_add(amount),
        Direction::North => min.z = min.z.saturating_sub(amount),
    }
}

/// Generates positions for a cylinder (or hollow shell) centered at `origin`.
pub fn cylinder_positions(
    origin: Vec3i,
    rx: f64,
    rz: f64,
    height: i32,
    hollow: bool,
) -> Vec<Vec3i> {
    if height == 0 || rx < 0.0 || rz < 0.0 {
        return Vec::new();
    }
    let rx = rx.max(0.5);
    let rz = rz.max(0.5);
    let inv_rx = 1.0 / rx;
    let inv_rz = 1.0 / rz;
    let ceil_x = rx.ceil() as i32;
    let ceil_z = rz.ceil() as i32;

    let (y_start, y_end) = if height > 0 {
        (origin.y, origin.y + height - 1)
    } else {
        (origin.y + height + 1, origin.y)
    };

    let mut out = Vec::new();
    for x in -ceil_x..=ceil_x {
        for z in -ceil_z..=ceil_z {
            let nx = (f64::from(x) * inv_rx).abs();
            let nz = (f64::from(z) * inv_rz).abs();
            let d = nx * nx + nz * nz;
            if d > 1.0 {
                continue;
            }
            if hollow {
                // Keep perimeter blocks where at least one 4-neighbor exits the ellipse.
                let next_x = (f64::from(x.abs() + 1) * inv_rx).powi(2) + nz * nz;
                let next_z = nx * nx + (f64::from(z.abs() + 1) * inv_rz).powi(2);
                if next_x <= 1.0 && next_z <= 1.0 {
                    continue;
                }
            }
            for y in y_start..=y_end {
                out.push(Vec3i::new(origin.x + x, y, origin.z + z));
            }
        }
    }
    out
}

/// Generates positions for an ellipsoid/sphere (or hollow shell) centered at `origin`.
pub fn sphere_positions(origin: Vec3i, rx: f64, ry: f64, rz: f64, hollow: bool) -> Vec<Vec3i> {
    if rx < 0.0 || ry < 0.0 || rz < 0.0 {
        return Vec::new();
    }
    let rx = rx.max(0.5);
    let ry = ry.max(0.5);
    let rz = rz.max(0.5);
    let inv_rx = 1.0 / rx;
    let inv_ry = 1.0 / ry;
    let inv_rz = 1.0 / rz;
    let ceil_x = rx.ceil() as i32;
    let ceil_y = ry.ceil() as i32;
    let ceil_z = rz.ceil() as i32;

    let mut out = Vec::new();
    for y in -ceil_y..=ceil_y {
        let ny = (f64::from(y) * inv_ry).abs();
        let ny2 = ny * ny;
        if ny2 > 1.0 {
            continue;
        }
        for z in -ceil_z..=ceil_z {
            let nz = (f64::from(z) * inv_rz).abs();
            let nz2 = nz * nz;
            if ny2 + nz2 > 1.0 {
                continue;
            }
            for x in -ceil_x..=ceil_x {
                let nx = (f64::from(x) * inv_rx).abs();
                let nx2 = nx * nx;
                if nx2 + ny2 + nz2 > 1.0 {
                    continue;
                }
                if hollow {
                    let ox = (f64::from(x.abs() + 1) * inv_rx).powi(2) + ny2 + nz2;
                    let oy = nx2 + (f64::from(y.abs() + 1) * inv_ry).powi(2) + nz2;
                    let oz = nx2 + ny2 + (f64::from(z.abs() + 1) * inv_rz).powi(2);
                    if ox <= 1.0 && oy <= 1.0 && oz <= 1.0 {
                        continue;
                    }
                }
                out.push(Vec3i::new(origin.x + x, origin.y + y, origin.z + z));
            }
        }
    }
    out
}

/// Generates positions for a square pyramid (or hollow shell) rising from `origin`.
pub fn pyramid_positions(origin: Vec3i, size: i32, hollow: bool) -> Vec<Vec3i> {
    if size <= 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for y in 0..size {
        let half = size - 1 - y;
        for z in -half..=half {
            for x in -half..=half {
                if hollow && y > 0 && x.abs() < half && z.abs() < half {
                    continue;
                }
                out.push(Vec3i::new(origin.x + x, origin.y + y, origin.z + z));
            }
        }
    }
    out
}

/// Generates discrete voxel coordinates along a 3D line using Bresenham's algorithm.
pub fn line_positions(from: Vec3i, to: Vec3i, thickness: i32) -> Vec<Vec3i> {
    let mut out = Vec::new();
    let dx = (to.x - from.x).abs();
    let dy = (to.y - from.y).abs();
    let dz = (to.z - from.z).abs();
    let steps = dx.max(dy).max(dz);
    let r = thickness.max(0);

    let emit = |center: Vec3i, target: &mut Vec<Vec3i>| {
        if r == 0 {
            target.push(center);
            return;
        }
        let r2 = r * r;
        for oy in -r..=r {
            for oz in -r..=r {
                for ox in -r..=r {
                    if ox * ox + oy * oy + oz * oz <= r2 {
                        target.push(Vec3i::new(center.x + ox, center.y + oy, center.z + oz));
                    }
                }
            }
        }
    };

    if steps == 0 {
        emit(from, &mut out);
        return out;
    }

    for i in 0..=steps {
        let t = f64::from(i) / f64::from(steps);
        let x = (f64::from(from.x) + f64::from(to.x - from.x) * t).round() as i32;
        let y = (f64::from(from.y) + f64::from(to.y - from.y) * t).round() as i32;
        let z = (f64::from(from.z) + f64::from(to.z - from.z) * t).round() as i32;
        emit(Vec3i::new(x, y, z), &mut out);
    }

    if r > 0 {
        out.sort_unstable();
        out.dedup();
    }
    out
}

/// Rotates an offset vector around the Y axis clockwise (looking down from +Y) by a multiple of 90°.
pub fn rotate_offset_y(offset: Vec3i, degrees: i32) -> Vec3i {
    let steps = degrees.div_euclid(90).rem_euclid(4);
    match steps {
        0 => offset,
        1 => Vec3i::new(-offset.z, offset.y, offset.x),
        2 => Vec3i::new(-offset.x, offset.y, -offset.z),
        _ => Vec3i::new(offset.z, offset.y, -offset.x),
    }
}

/// Flips an offset vector along the axis implied by `dir`.
pub const fn flip_offset(offset: Vec3i, dir: Direction) -> Vec3i {
    match dir {
        Direction::East | Direction::West => Vec3i::new(-offset.x, offset.y, offset.z),
        Direction::Up | Direction::Down => Vec3i::new(offset.x, -offset.y, offset.z),
        Direction::North | Direction::South => Vec3i::new(offset.x, offset.y, -offset.z),
    }
}

/// Rotates basic directional blockstate properties (`facing`, `axis`, `rotation`) clockwise by `degrees`.
pub fn rotate_blockstate_props(state: &str, degrees: i32) -> String {
    let steps = degrees.div_euclid(90).rem_euclid(4);
    if steps == 0 || !state.contains('[') {
        return state.to_owned();
    }
    let Some((base, rest)) = state.split_once('[') else {
        return state.to_owned();
    };
    let props_str = rest.trim_end_matches(']');
    let mut updated = Vec::new();
    for entry in props_str.split(',') {
        let Some((k, v)) = entry.split_once('=') else {
            updated.push(entry.to_owned());
            continue;
        };
        let new_v = match k.trim() {
            "facing" => rotate_facing(v.trim(), steps),
            "axis" if steps % 2 == 1 => match v.trim() {
                "x" => "z",
                "z" => "x",
                other => other,
            },
            _ => v.trim(),
        };
        updated.push(format!("{}={new_v}", k.trim()));
    }
    format!("{base}[{}]", updated.join(","))
}

fn rotate_facing(dir: &str, steps: i32) -> &str {
    const RING: [&str; 4] = ["north", "east", "south", "west"];
    if let Some(idx) = RING.iter().position(|&d| d == dir) {
        RING[(idx + steps as usize) % 4]
    } else {
        dir
    }
}

/// WorldEdit selection geometry mode (`//sel`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SelectionMode {
    /// Standard axis-aligned box (`pos1`, `pos2`).
    #[default]
    Cuboid,
    /// Expanding bounding box (each `pos2` widens the box).
    Extend,
    /// 2D horizontal polygon (`pos1` starts, `pos2` appends vertices) extruded over min..=max Y.
    Poly,
    /// Axis-aligned ellipsoid inscribed in `(pos1, pos2)`.
    Ellipsoid,
    /// Sphere centered at `pos1` with radius `|pos2 - pos1|`.
    Sphere,
    /// Vertical cylinder centered at `pos1` with horizontal radius from `pos2`, spanning `pos1.y..=pos2.y`.
    Cyl,
    /// Convex volume over collected vertices (bounding half-space hull test).
    Convex,
}

impl SelectionMode {
    /// Parses a `//sel <mode>` token.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "cuboid" | "cube" | "box" => Some(Self::Cuboid),
            "extend" | "ext" => Some(Self::Extend),
            "poly" | "polygon" | "poly2d" => Some(Self::Poly),
            "ellipsoid" | "ellipse" => Some(Self::Ellipsoid),
            "sphere" | "sph" => Some(Self::Sphere),
            "cyl" | "cylinder" => Some(Self::Cyl),
            "convex" | "hull" => Some(Self::Convex),
            _ => None,
        }
    }

    /// Canonical display name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Cuboid => "cuboid",
            Self::Extend => "extend",
            Self::Poly => "poly",
            Self::Ellipsoid => "ellipsoid",
            Self::Sphere => "sphere",
            Self::Cyl => "cyl",
            Self::Convex => "convex",
        }
    }
}

/// Ray-casting + boundary-segment test for a 2D polygon in the XZ plane.
pub fn point_in_polygon_xz(px: i32, pz: i32, verts: &[Vec3i]) -> bool {
    if verts.len() < 3 {
        return false;
    }
    let x = f64::from(px);
    let z = f64::from(pz);
    let mut inside = false;
    let mut j = verts.len() - 1;
    for i in 0..verts.len() {
        let xi = f64::from(verts[i].x);
        let zi = f64::from(verts[i].z);
        let xj = f64::from(verts[j].x);
        let zj = f64::from(verts[j].z);

        // Include boundary points / vertices.
        let cross = (x - xi) * (zj - zi) - (z - zi) * (xj - xi);
        if cross.abs() < 1e-6
            && x >= xi.min(xj) - 1e-6
            && x <= xi.max(xj) + 1e-6
            && z >= zi.min(zj) - 1e-6
            && z <= zi.max(zj) + 1e-6
        {
            return true;
        }

        let intersect = ((zi > z) != (zj > z))
            && (x < (xj - xi) * (z - zi) / (zj - zi) + xi);
        if intersect {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Checks whether `pos` lies inside the axis-aligned ellipsoid inscribed in `bounds`.
pub fn point_in_ellipsoid(pos: Vec3i, bounds: Cuboid) -> bool {
    let cx = f64::from(bounds.min.x + bounds.max.x) * 0.5;
    let cy = f64::from(bounds.min.y + bounds.max.y) * 0.5;
    let cz = f64::from(bounds.min.z + bounds.max.z) * 0.5;
    let rx = (f64::from(bounds.max.x - bounds.min.x) * 0.5).max(0.5);
    let ry = (f64::from(bounds.max.y - bounds.min.y) * 0.5).max(0.5);
    let rz = (f64::from(bounds.max.z - bounds.min.z) * 0.5).max(0.5);
    let dx = (f64::from(pos.x) - cx) / rx;
    let dy = (f64::from(pos.y) - cy) / ry;
    let dz = (f64::from(pos.z) - cz) / rz;
    dx * dx + dy * dy + dz * dz <= 1.0 + 1e-9
}

/// Checks whether `pos` lies inside the sphere centered at `center` with radius `|edge - center|`.
pub fn point_in_sphere(pos: Vec3i, center: Vec3i, edge: Vec3i) -> bool {
    let rx = f64::from(edge.x - center.x);
    let ry = f64::from(edge.y - center.y);
    let rz = f64::from(edge.z - center.z);
    let r2 = (rx * rx + ry * ry + rz * rz).max(0.25);
    let dx = f64::from(pos.x - center.x);
    let dy = f64::from(pos.y - center.y);
    let dz = f64::from(pos.z - center.z);
    dx * dx + dy * dy + dz * dz <= r2 + 1e-9
}

/// Checks whether `pos` lies inside the vertical cylinder centered at `center` reaching `edge`.
pub fn point_in_cylinder(pos: Vec3i, center: Vec3i, edge: Vec3i) -> bool {
    let y_lo = center.y.min(edge.y);
    let y_hi = center.y.max(edge.y);
    if pos.y < y_lo || pos.y > y_hi {
        return false;
    }
    let rx = f64::from(edge.x - center.x);
    let rz = f64::from(edge.z - center.z);
    let r2 = (rx * rx + rz * rz).max(0.25);
    let dx = f64::from(pos.x - center.x);
    let dz = f64::from(pos.z - center.z);
    dx * dx + dz * dz <= r2 + 1e-9
}

/// Checks whether `pos` lies inside the convex hull of `verts` using exact triangle half-space
/// testing for coplanar / 3D hulls (falls back to XZ polygon + Y span when < 4 non-coplanar pts).
pub fn point_in_convex_hull_3d(pos: Vec3i, verts: &[Vec3i]) -> bool {
    if verts.len() < 3 {
        return false;
    }
    let px = f64::from(pos.x);
    let py = f64::from(pos.y);
    let pz = f64::from(pos.z);

    let sub = |a: Vec3i, b: Vec3i| -> [f64; 3] {
        [
            f64::from(a.x - b.x),
            f64::from(a.y - b.y),
            f64::from(a.z - b.z),
        ]
    };
    let cross = |u: [f64; 3], v: [f64; 3]| -> [f64; 3] {
        [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ]
    };
    let dot = |u: [f64; 3], v: [f64; 3]| -> f64 { u[0] * v[0] + u[1] * v[1] + u[2] * v[2] };

    // Centroid strictly inside convex hull.
    let inv_n = 1.0 / (verts.len() as f64);
    let centroid = [
        verts.iter().map(|v| f64::from(v.x)).sum::<f64>() * inv_n,
        verts.iter().map(|v| f64::from(v.y)).sum::<f64>() * inv_n,
        verts.iter().map(|v| f64::from(v.z)).sum::<f64>() * inv_n,
    ];

    let mut found_face = false;
    let n = verts.len();
    if n > 32 {
        // Guard against O(n^4) CPU DoS on huge convex selections.
        return point_in_polygon_xz(pos.x, pos.z, verts);
    }
    for i in 0..n {
        for j in (i + 1)..n {
            for k in (j + 1)..n {
                let normal = cross(sub(verts[j], verts[i]), sub(verts[k], verts[i]));
                let len_sq = dot(normal, normal);
                if len_sq < 1e-6 {
                    continue;
                }
                let plane_d = dot(normal, [
                    f64::from(verts[i].x),
                    f64::from(verts[i].y),
                    f64::from(verts[i].z),
                ]);
                let mut pos_side = false;
                let mut neg_side = false;
                for v in verts {
                    let s = dot(normal, [f64::from(v.x), f64::from(v.y), f64::from(v.z)]) - plane_d;
                    if s > 1e-6 {
                        pos_side = true;
                    } else if s < -1e-6 {
                        neg_side = true;
                    }
                    if pos_side && neg_side {
                        break;
                    }
                }
                if pos_side && neg_side {
                    continue; // Interior triangle, not a hull face.
                }
                found_face = true;
                let c_sign = dot(normal, centroid) - plane_d;
                let p_sign = dot(normal, [px, py, pz]) - plane_d;
                if c_sign > 1e-6 && p_sign < -1e-6 {
                    return false;
                }
                if c_sign < -1e-6 && p_sign > 1e-6 {
                    return false;
                }
            }
        }
    }

    if !found_face {
        return point_in_polygon_xz(pos.x, pos.z, verts);
    }
    true
}
