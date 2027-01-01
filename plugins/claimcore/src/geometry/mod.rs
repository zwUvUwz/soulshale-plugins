//! Unified claim bounds supporting 2D/3D rectangles and orthogonal polygons.

pub mod corridor;
pub mod polygon;
pub mod region;
pub mod scroll;

use serde::{Deserialize, Serialize};

use crate::config::BlockSystem;
use crate::error::{ClaimError, ClaimResult};
use crate::geometry::polygon::{OrthogonalPolygon, Rect2D};
use crate::geometry::region::CellRegion;
use crate::geometry::scroll::FaceDir;

/// Unified shape geometry stored for every claim and subdivision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "shape_kind", rename_all = "snake_case")]
pub enum ClaimBounds {
    Rect2D {
        rect: Rect2D,
    },
    Rect3D {
        rect: Rect2D,
        min_y: i32,
        max_y: i32,
    },
    OrthogonalPolygon2D {
        polygon: OrthogonalPolygon,
    },
    OrthogonalPolygon3D {
        polygon: OrthogonalPolygon,
        min_y: i32,
        max_y: i32,
    },
}

impl ClaimBounds {
    pub fn rect_2d(x1: i32, z1: i32, x2: i32, z2: i32) -> Self {
        Self::Rect2D {
            rect: Rect2D::new(x1, z1, x2, z2),
        }
    }

    pub fn rect_3d(x1: i32, y1: i32, z1: i32, x2: i32, y2: i32, z2: i32) -> Self {
        Self::Rect3D {
            rect: Rect2D::new(x1, z1, x2, z2),
            min_y: y1.min(y2),
            max_y: y1.max(y2),
        }
    }

    pub fn is_3d(&self) -> bool {
        matches!(self, Self::Rect3D { .. } | Self::OrthogonalPolygon3D { .. })
    }

    pub fn is_shaped(&self) -> bool {
        matches!(
            self,
            Self::OrthogonalPolygon2D { .. } | Self::OrthogonalPolygon3D { .. }
        )
    }

    pub fn min_y(&self) -> i32 {
        match self {
            Self::Rect2D { .. } | Self::OrthogonalPolygon2D { .. } => i32::MIN,
            Self::Rect3D { min_y, .. } | Self::OrthogonalPolygon3D { min_y, .. } => *min_y,
        }
    }

    pub fn max_y(&self) -> i32 {
        match self {
            Self::Rect2D { .. } | Self::OrthogonalPolygon2D { .. } => i32::MAX,
            Self::Rect3D { max_y, .. } | Self::OrthogonalPolygon3D { max_y, .. } => *max_y,
        }
    }

    pub fn bounding_box(&self) -> Rect2D {
        match self {
            Self::Rect2D { rect } | Self::Rect3D { rect, .. } => *rect,
            Self::OrthogonalPolygon2D { polygon }
            | Self::OrthogonalPolygon3D { polygon, .. } => polygon.bounding_box(),
        }
    }

    pub fn width_x(&self) -> i64 {
        self.bounding_box().width()
    }

    pub fn length_z(&self) -> i64 {
        self.bounding_box().length()
    }

    pub fn height_y(&self, world_min_y: i32, world_max_y: i32) -> i64 {
        let lo = self.min_y().max(world_min_y);
        let hi = self.max_y().min(world_max_y);
        (i64::from(hi) - i64::from(lo) + 1).max(1)
    }

    pub fn area_2d(&self) -> i64 {
        match self {
            Self::Rect2D { rect } | Self::Rect3D { rect, .. } => rect.area(),
            Self::OrthogonalPolygon2D { polygon }
            | Self::OrthogonalPolygon3D { polygon, .. } => polygon.area(),
        }
    }

    pub fn volume_3d(&self, world_min_y: i32, world_max_y: i32) -> i64 {
        self.area_2d()
            .saturating_mul(self.height_y(world_min_y, world_max_y))
    }

    /// Block cost according to configured [`BlockSystem`].
    pub fn block_cost(&self, system: BlockSystem, world_min_y: i32, world_max_y: i32) -> i64 {
        match system {
            BlockSystem::Area => self.area_2d(),
            BlockSystem::Volume => self.volume_3d(world_min_y, world_max_y),
        }
    }

    pub fn contains_xz(&self, x: i32, z: i32) -> bool {
        let bb = self.bounding_box();
        if !bb.contains(x, z) {
            return false;
        }
        match self {
            Self::Rect2D { rect } | Self::Rect3D { rect, .. } => rect.contains(x, z),
            Self::OrthogonalPolygon2D { polygon }
            | Self::OrthogonalPolygon3D { polygon, .. } => polygon.contains_block(x, z),
        }
    }

    pub fn contains_xyz(&self, x: i32, y: i32, z: i32) -> bool {
        y >= self.min_y() && y <= self.max_y() && self.contains_xz(x, z)
    }

    pub fn y_overlaps(&self, other: &Self) -> bool {
        self.min_y() <= other.max_y() && self.max_y() >= other.min_y()
    }

    pub fn to_cell_region(&self) -> CellRegion {
        match self {
            Self::Rect2D { rect } | Self::Rect3D { rect, .. } => CellRegion::from_rect(rect),
            Self::OrthogonalPolygon2D { polygon }
            | Self::OrthogonalPolygon3D { polygon, .. } => CellRegion::from_polygon(polygon),
        }
    }

    /// Checks exact 3D overlap (with optional horizontal gap in blocks).
    pub fn overlaps(&self, other: &Self, gap: i32) -> bool {
        if !self.y_overlaps(other) {
            return false;
        }
        let bb_a = self.bounding_box();
        let bb_b = other.bounding_box();
        if !bb_a.overlaps(&bb_b, gap) {
            return false;
        }
        match (self, other) {
            (
                Self::Rect2D { rect: a } | Self::Rect3D { rect: a, .. },
                Self::Rect2D { rect: b } | Self::Rect3D { rect: b, .. },
            ) => a.overlaps(b, gap),
            (
                Self::OrthogonalPolygon2D { polygon: a }
                | Self::OrthogonalPolygon3D { polygon: a, .. },
                Self::Rect2D { rect: b } | Self::Rect3D { rect: b, .. },
            ) => a.overlaps_rect(b, gap),
            (
                Self::Rect2D { rect: a } | Self::Rect3D { rect: a, .. },
                Self::OrthogonalPolygon2D { polygon: b }
                | Self::OrthogonalPolygon3D { polygon: b, .. },
            ) => b.overlaps_rect(a, gap),
            (
                Self::OrthogonalPolygon2D { polygon: a }
                | Self::OrthogonalPolygon3D { polygon: a, .. },
                Self::OrthogonalPolygon2D { polygon: b }
                | Self::OrthogonalPolygon3D { polygon: b, .. },
            ) => a.overlaps_polygon(b, gap),
        }
    }

    /// Checks whether `inner` is completely contained inside `self`.
    pub fn contains_bounds(&self, inner: &Self) -> bool {
        if inner.min_y() < self.min_y() || inner.max_y() > self.max_y() {
            return false;
        }
        let outer_bb = self.bounding_box();
        let inner_bb = inner.bounding_box();
        if !outer_bb.contains_rect(&inner_bb) {
            return false;
        }
        match (self, inner) {
            (
                Self::Rect2D { rect: o } | Self::Rect3D { rect: o, .. },
                Self::Rect2D { rect: i } | Self::Rect3D { rect: i, .. },
            ) => o.contains_rect(i),
            _ => {
                let ro = self.to_cell_region();
                let ri = inner.to_cell_region();
                ri.subtract(&ro).is_empty()
            }
        }
    }

    /// Resizes a face outward (positive `delta`) or inward (negative `delta`).
    pub fn resize_face(&self, face: FaceDir, delta: i32, world_min_y: i32, world_max_y: i32) -> ClaimResult<Self> {
        match self {
            Self::Rect2D { rect } => {
                let mut r = *rect;
                match face {
                    FaceDir::North => r.min_z = r.min_z.saturating_sub(delta),
                    FaceDir::South => r.max_z = r.max_z.saturating_add(delta),
                    FaceDir::West => r.min_x = r.min_x.saturating_sub(delta),
                    FaceDir::East => r.max_x = r.max_x.saturating_add(delta),
                    FaceDir::Down | FaceDir::Up => {
                        let new_min = if face == FaceDir::Down {
                            world_min_y.saturating_sub(delta).clamp(world_min_y, world_max_y)
                        } else {
                            world_min_y
                        };
                        let new_max = if face == FaceDir::Up {
                            world_max_y.saturating_add(delta).clamp(world_min_y, world_max_y)
                        } else {
                            world_max_y
                        };
                        if new_max < new_min {
                            return Err(ClaimError::InvalidGeometry("invalid Y bounds".to_owned()));
                        }
                        return Ok(Self::Rect3D {
                            rect: r,
                            min_y: new_min,
                            max_y: new_max,
                        });
                    }
                }
                if r.max_x < r.min_x || r.max_z < r.min_z {
                    return Err(ClaimError::InvalidGeometry("claim collapsed".to_owned()));
                }
                Ok(Self::Rect2D { rect: r })
            }
            Self::Rect3D { rect, min_y, max_y } => {
                let mut r = *rect;
                let (mut y0, mut y1) = (*min_y, *max_y);
                match face {
                    FaceDir::North => r.min_z = r.min_z.saturating_sub(delta),
                    FaceDir::South => r.max_z = r.max_z.saturating_add(delta),
                    FaceDir::West => r.min_x = r.min_x.saturating_sub(delta),
                    FaceDir::East => r.max_x = r.max_x.saturating_add(delta),
                    FaceDir::Down => y0 = y0.saturating_sub(delta).clamp(world_min_y, world_max_y),
                    FaceDir::Up => y1 = y1.saturating_add(delta).clamp(world_min_y, world_max_y),
                }
                if r.max_x < r.min_x || r.max_z < r.min_z || y1 < y0 {
                    return Err(ClaimError::InvalidGeometry("3D claim collapsed".to_owned()));
                }
                Ok(Self::Rect3D {
                    rect: r,
                    min_y: y0,
                    max_y: y1,
                })
            }
            Self::OrthogonalPolygon2D { polygon } => {
                let bb = polygon.bounding_box();
                let rect = Self::Rect2D { rect: bb }.resize_face(face, delta, world_min_y, world_max_y)?;
                Ok(rect)
            }
            Self::OrthogonalPolygon3D {
                polygon,
                min_y,
                max_y,
            } => {
                let (mut y0, mut y1) = (*min_y, *max_y);
                match face {
                    FaceDir::Down => y0 = y0.saturating_sub(delta).clamp(world_min_y, world_max_y),
                    FaceDir::Up => y1 = y1.saturating_add(delta).clamp(world_min_y, world_max_y),
                    _ => return Err(ClaimError::InvalidGeometry(
                        "use edge shift to resize shaped polygon horizontally".to_owned(),
                    )),
                }
                if y1 < y0 {
                    return Err(ClaimError::InvalidGeometry("3D polygon collapsed".to_owned()));
                }
                Ok(Self::OrthogonalPolygon3D {
                    polygon: polygon.clone(),
                    min_y: y0,
                    max_y: y1,
                })
            }
        }
    }

    /// Exports the outer BlueMap `[x, z]` ring.
    pub fn to_bluemap_ring(&self) -> Vec<[f64; 2]> {
        match self {
            Self::Rect2D { rect } | Self::Rect3D { rect, .. } => rect.to_bluemap_ring(),
            Self::OrthogonalPolygon2D { polygon }
            | Self::OrthogonalPolygon3D { polygon, .. } => polygon.to_bluemap_ring(),
        }
    }

    /// Returns a human-readable size string like `"20×20"`.
    pub fn size_label(&self) -> String {
        format!("{}×{}", self.width_x(), self.length_z())
    }

    /// Returns safe default center coordinates `(x, z)` for teleport/labels.
    pub fn center_xz(&self) -> (f64, f64) {
        let bb = self.bounding_box();
        (
            (f64::from(bb.min_x) + f64::from(bb.max_x) + 1.0) * 0.5,
            (f64::from(bb.min_z) + f64::from(bb.max_z) + 1.0) * 0.5,
        )
    }
}
