//! Geometric selection shapes matching Chunky 1.5 (all 9 shapes).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// All 9 pre-generation selection shapes supported by Chunky.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    #[default]
    Square,
    Circle,
    Rectangle,
    Triangle,
    Diamond,
    Star,
    Ellipse,
    Pentagon,
    Hexagon,
}

impl Shape {
    /// All supported shapes in canonical display order.
    pub const ALL: [Shape; 9] = [
        Shape::Square,
        Shape::Circle,
        Shape::Rectangle,
        Shape::Triangle,
        Shape::Diamond,
        Shape::Star,
        Shape::Ellipse,
        Shape::Pentagon,
        Shape::Hexagon,
    ];

    /// Canonical lowercase CLI name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Shape::Square => "square",
            Shape::Circle => "circle",
            Shape::Rectangle => "rectangle",
            Shape::Triangle => "triangle",
            Shape::Diamond => "diamond",
            Shape::Star => "star",
            Shape::Ellipse => "ellipse",
            Shape::Pentagon => "pentagon",
            Shape::Hexagon => "hexagon",
        }
    }

    /// Human-readable display name.
    pub const fn display_name(self) -> &'static str {
        match self {
            Shape::Square => "Square",
            Shape::Circle => "Circle",
            Shape::Rectangle => "Rectangle",
            Shape::Triangle => "Triangle",
            Shape::Diamond => "Diamond",
            Shape::Star => "Star",
            Shape::Ellipse => "Ellipse",
            Shape::Pentagon => "Pentagon",
            Shape::Hexagon => "Hexagon",
        }
    }

    /// Minecraft item id used as the icon in `/chunky gui`.
    pub const fn icon_item(self) -> &'static str {
        match self {
            Shape::Square => "minecraft:grass_block",
            Shape::Circle => "minecraft:slime_ball",
            Shape::Rectangle => "minecraft:stone_brick_slab",
            Shape::Triangle => "minecraft:prismarine_shard",
            Shape::Diamond => "minecraft:diamond",
            Shape::Star => "minecraft:nether_star",
            Shape::Ellipse => "minecraft:egg",
            Shape::Pentagon => "minecraft:scute",
            Shape::Hexagon => "minecraft:honeycomb",
        }
    }

    /// Next shape in cycle order.
    pub const fn next(self) -> Self {
        let idx = self.index();
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    /// Previous shape in cycle order.
    pub const fn prev(self) -> Self {
        let idx = self.index();
        Self::ALL[(idx + Self::ALL.len() - 1) % Self::ALL.len()]
    }

    /// Index into [`Shape::ALL`].
    pub const fn index(self) -> usize {
        match self {
            Shape::Square => 0,
            Shape::Circle => 1,
            Shape::Rectangle => 2,
            Shape::Triangle => 3,
            Shape::Diamond => 4,
            Shape::Star => 5,
            Shape::Ellipse => 6,
            Shape::Pentagon => 7,
            Shape::Hexagon => 8,
        }
    }

    /// Whether this shape uses independent X and Z radii.
    pub const fn is_elliptical_radii(self) -> bool {
        matches!(self, Shape::Rectangle | Shape::Ellipse | Shape::Diamond | Shape::Star)
    }

    /// Tests whether block coordinate `(x, z)` lies inside this shape centered at
    /// `(center_x, center_z)` with radii `(radius_x, radius_z)`.
    pub fn contains_block(
        self,
        x: f64,
        z: f64,
        center_x: f64,
        center_z: f64,
        radius_x: f64,
        radius_z: f64,
    ) -> bool {
        let rx = radius_x.abs();
        let rz = radius_z.abs();
        let dx = x - center_x;
        let dz = z - center_z;

        if rx == 0.0 || rz == 0.0 {
            return dx.abs() <= rx && dz.abs() <= rz;
        }

        match self {
            Shape::Square => {
                let r = rx.max(rz);
                dx.abs() <= r && dz.abs() <= r
            }
            Shape::Rectangle => dx.abs() <= rx && dz.abs() <= rz,
            Shape::Circle => {
                let r = rx.max(rz);
                dx * dx + dz * dz <= r * r
            }
            Shape::Ellipse => {
                let nx = dx / rx;
                let nz = dz / rz;
                nx * nx + nz * nz <= 1.0
            }
            Shape::Diamond => (dx.abs() / rx) + (dz.abs() / rz) <= 1.0,
            Shape::Triangle => {
                // Isosceles triangle with apex at (0, -rz) and base from (-rx, rz) to (rx, rz).
                // Normalized coords: nx = dx / rx, nz = dz / rz.
                // Inside iff -1 <= nz <= 1 and |nx| <= (nz + 1) / 2.
                let nx = dx / rx;
                let nz = dz / rz;
                if !(-1.0..=1.0).contains(&nz) {
                    return false;
                }
                let half_width = (nz + 1.0) * 0.5;
                nx.abs() <= half_width + 1e-12
            }
            Shape::Pentagon => point_in_regular_polygon(dx / rx, dz / rz, 5),
            Shape::Hexagon => point_in_regular_polygon(dx / rx, dz / rz, 6),
            Shape::Star => point_in_five_pointed_star(dx / rx, dz / rz),
        }
    }

    /// Tests whether chunk `(chunk_x, chunk_z)` lies inside this shape centered at block
    /// coordinates `(center_x, center_z)` with block radii `(radius_x, radius_z)`.
    ///
    /// Uses the chunk center `(chunk_x * 16 + 8, chunk_z * 16 + 8)` for consistent isotropic
    /// shape boundaries, while always including the chunk containing `(center_x, center_z)`.
    pub fn contains_chunk(
        self,
        chunk_x: i32,
        chunk_z: i32,
        center_x: f64,
        center_z: f64,
        radius_x: f64,
        radius_z: f64,
    ) -> bool {
        let ccx = (center_x / 16.0).floor() as i32;
        let ccz = (center_z / 16.0).floor() as i32;
        if chunk_x == ccx && chunk_z == ccz {
            return true;
        }
        let bx = (f64::from(chunk_x)) * 16.0 + 8.0;
        let bz = (f64::from(chunk_z)) * 16.0 + 8.0;
        self.contains_block(bx, bz, center_x, center_z, radius_x, radius_z)
    }

    /// Inclusive chunk bounding box `(min_cx, max_cx, min_cz, max_cz)` guaranteed to cover
    /// every chunk contained in the shape.
    pub fn chunk_bounds(
        self,
        center_x: f64,
        center_z: f64,
        radius_x: f64,
        radius_z: f64,
    ) -> (i32, i32, i32, i32) {
        let (rx, rz) = match self {
            Shape::Square | Shape::Circle => {
                let r = radius_x.abs().max(radius_z.abs());
                (r, r)
            }
            _ => (radius_x.abs(), radius_z.abs()),
        };
        let min_cx = ((center_x - rx) / 16.0).floor() as i32;
        let max_cx = ((center_x + rx) / 16.0).floor() as i32;
        let min_cz = ((center_z - rz) / 16.0).floor() as i32;
        let max_cz = ((center_z + rz) / 16.0).floor() as i32;
        (min_cx, max_cx, min_cz, max_cz)
    }
}

impl fmt::Display for Shape {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Shape {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "square" | "sq" => Ok(Shape::Square),
            "circle" | "c" => Ok(Shape::Circle),
            "rectangle" | "rect" => Ok(Shape::Rectangle),
            "triangle" | "tri" => Ok(Shape::Triangle),
            "diamond" | "dia" => Ok(Shape::Diamond),
            "star" => Ok(Shape::Star),
            "ellipse" | "oval" => Ok(Shape::Ellipse),
            "pentagon" | "pent" => Ok(Shape::Pentagon),
            "hexagon" | "hex" => Ok(Shape::Hexagon),
            other => Err(format!(
                "Unknown shape '{other}'. Valid: square, circle, rectangle, triangle, diamond, star, ellipse, pentagon, hexagon"
            )),
        }
    }
}

/// Checks if normalized point `(px, pz)` is inside a unit regular N-gon with top vertex at `(0, -1)`.
fn point_in_regular_polygon(px: f64, pz: f64, sides: usize) -> bool {
    let mut vertices = [(0.0f64, 0.0f64); 6];
    let step = std::f64::consts::TAU / (sides as f64);
    let offset = -std::f64::consts::FRAC_PI_2;
    for (i, v) in vertices.iter_mut().take(sides).enumerate() {
        let angle = offset + step * (i as f64);
        *v = (angle.cos(), angle.sin());
    }
    point_in_polygon(px, pz, &vertices[..sides])
}

/// Checks if normalized point `(px, pz)` is inside a 5-pointed star inscribed in the unit circle.
///
/// Inner radius ratio `sin(18°) / sin(54°) = cos(72°) / cos(36°) ≈ 0.38196601125` matches the
/// canonical regular pentagram outline.
fn point_in_five_pointed_star(px: f64, pz: f64) -> bool {
    const INNER_RATIO: f64 = 0.381_966_011_250_105_1;
    let mut vertices = [(0.0f64, 0.0f64); 10];
    let step = std::f64::consts::TAU / 10.0;
    let offset = -std::f64::consts::FRAC_PI_2;
    for (i, v) in vertices.iter_mut().enumerate() {
        let angle = offset + step * (i as f64);
        let r = if i % 2 == 0 { 1.0 } else { INNER_RATIO };
        *v = (angle.cos() * r, angle.sin() * r);
    }
    point_in_polygon(px, pz, &vertices)
}

/// Ray-casting + boundary-inclusive point-in-polygon check.
fn point_in_polygon(px: f64, pz: f64, vertices: &[(f64, f64)]) -> bool {
    let n = vertices.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let (xi, zi) = vertices[i];
        let (xj, zj) = vertices[j];

        // Treat points directly on an edge as inside.
        let dx = xj - xi;
        let dz = zj - zi;
        let cross = (px - xi) * dz - (pz - zi) * dx;
        if cross.abs() < 1e-10 {
            let min_x = xi.min(xj) - 1e-10;
            let max_x = xi.max(xj) + 1e-10;
            let min_z = zi.min(zj) - 1e-10;
            let max_z = zi.max(zj) + 1e-10;
            if (min_x..=max_x).contains(&px) && (min_z..=max_z).contains(&pz) {
                return true;
            }
        }

        let intersects = ((zi > pz) != (zj > pz))
            && (px < (xj - xi) * (pz - zi) / (zj - zi) + xi);
        if intersects {
            inside = !inside;
        }
        j = i;
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_nine_shapes_parse_and_roundtrip() {
        assert_eq!(Shape::ALL.len(), 9);
        for shape in Shape::ALL {
            let parsed = Shape::from_str(shape.as_str()).expect("shape parses");
            assert_eq!(parsed, shape);
            assert_eq!(shape.to_string(), shape.as_str());
        }
        assert!(Shape::from_str("nonexistent").is_err());
    }

    #[test]
    fn shape_cycler_wraps_both_ways() {
        let mut s = Shape::Square;
        for _ in 0..9 {
            s = s.next();
        }
        assert_eq!(s, Shape::Square);
        for _ in 0..9 {
            s = s.prev();
        }
        assert_eq!(s, Shape::Square);
    }

    #[test]
    fn square_and_rectangle_boundaries() {
        assert!(Shape::Square.contains_block(100.0, -100.0, 0.0, 0.0, 100.0, 100.0));
        assert!(!Shape::Square.contains_block(101.0, 0.0, 0.0, 0.0, 100.0, 100.0));
        assert!(Shape::Rectangle.contains_block(150.0, 40.0, 0.0, 0.0, 150.0, 50.0));
        assert!(!Shape::Rectangle.contains_block(150.0, 51.0, 0.0, 0.0, 150.0, 50.0));
    }

    #[test]
    fn circle_and_ellipse_boundaries() {
        assert!(Shape::Circle.contains_block(60.0, 80.0, 0.0, 0.0, 100.0, 100.0));
        assert!(!Shape::Circle.contains_block(80.0, 80.0, 0.0, 0.0, 100.0, 100.0));
        assert!(Shape::Ellipse.contains_block(200.0, 0.0, 0.0, 0.0, 200.0, 50.0));
        assert!(Shape::Ellipse.contains_block(0.0, 50.0, 0.0, 0.0, 200.0, 50.0));
        assert!(!Shape::Ellipse.contains_block(150.0, 45.0, 0.0, 0.0, 200.0, 50.0));
    }

    #[test]
    fn diamond_and_triangle_boundaries() {
        assert!(Shape::Diamond.contains_block(50.0, 50.0, 0.0, 0.0, 100.0, 100.0));
        assert!(!Shape::Diamond.contains_block(60.0, 60.0, 0.0, 0.0, 100.0, 100.0));
        // Triangle apex at (0, -100), base (-100, 100)..(100, 100)
        assert!(Shape::Triangle.contains_block(0.0, -95.0, 0.0, 0.0, 100.0, 100.0));
        assert!(!Shape::Triangle.contains_block(50.0, -90.0, 0.0, 0.0, 100.0, 100.0));
        assert!(Shape::Triangle.contains_block(-90.0, 95.0, 0.0, 0.0, 100.0, 100.0));
        assert!(!Shape::Triangle.contains_block(0.0, 105.0, 0.0, 0.0, 100.0, 100.0));
    }

    #[test]
    fn pentagon_hexagon_and_star_boundaries() {
        // Center is always inside all three.
        for shape in [Shape::Pentagon, Shape::Hexagon, Shape::Star] {
            assert!(shape.contains_block(0.0, 0.0, 0.0, 0.0, 100.0, 100.0));
            assert!(shape.contains_block(0.0, -99.0, 0.0, 0.0, 100.0, 100.0));
            assert!(!shape.contains_block(0.0, -105.0, 0.0, 0.0, 100.0, 100.0));
            assert!(!shape.contains_block(105.0, 105.0, 0.0, 0.0, 100.0, 100.0));
        }

        // Star concavity: a point between two outer spikes at radius 0.65 must be outside Star
        // while still inside Pentagon and Hexagon.
        let angle = -std::f64::consts::FRAC_PI_2 + std::f64::consts::TAU / 10.0;
        let gx = angle.cos() * 65.0;
        let gz = angle.sin() * 65.0;
        assert!(!Shape::Star.contains_block(gx, gz, 0.0, 0.0, 100.0, 100.0));
        assert!(Shape::Pentagon.contains_block(gx, gz, 0.0, 0.0, 100.0, 100.0));
        assert!(Shape::Hexagon.contains_block(gx, gz, 0.0, 0.0, 100.0, 100.0));

        // Hexagon flat sides: left/right vertex at angle ±30° near radius 0.85 inside, (0.95, 0) outside.
        assert!(Shape::Hexagon.contains_block(80.0, 0.0, 0.0, 0.0, 100.0, 100.0));
        assert!(!Shape::Hexagon.contains_block(95.0, 0.0, 0.0, 0.0, 100.0, 100.0));
    }

    #[test]
    fn contains_chunk_handles_offset_center_and_zero_radius() {
        assert!(Shape::Square.contains_chunk(10, -5, 160.0, -80.0, 0.0, 0.0));
        assert!(!Shape::Square.contains_chunk(11, -5, 160.0, -80.0, 0.0, 0.0));

        let (min_cx, max_cx, min_cz, max_cz) = Shape::Rectangle.chunk_bounds(32.0, -16.0, 64.0, 48.0);
        assert!(min_cx <= 2 && max_cx >= 2);
        assert!(min_cz <= -1 && max_cz >= -1);
    }
}
