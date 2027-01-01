//! Merge corridor builder linking two disjoint claims into one connected rectilinear shape.

use crate::error::{ClaimError, ClaimResult};
use crate::geometry::polygon::{OrthogonalPolygon, Rect2D};
use crate::geometry::region::CellRegion;

/// Result of connecting two claim regions via a minimal rectilinear corridor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeResult {
    pub corridor: Rect2D,
    pub merged_polygon: OrthogonalPolygon,
    pub total_area: i64,
}

/// Computes a minimal axis-aligned corridor connecting `a` and `b` and merges them into a single
/// connected [`OrthogonalPolygon`] (without holes).
pub fn merge_with_corridor(
    a: &CellRegion,
    b: &CellRegion,
    corridor_width: i32,
    max_vertices: usize,
) -> ClaimResult<MergeResult> {
    if a.is_empty() || b.is_empty() {
        return Err(ClaimError::InvalidGeometry(
            "cannot merge empty claim regions".to_owned(),
        ));
    }
    let direct = a.union(b);
    if direct.is_connected() {
        let loops = direct.extract_loops();
        if loops.len() != 1 {
            return Err(ClaimError::InvalidGeometry(
                "merged shape would contain holes".to_owned(),
            ));
        }
        let poly = OrthogonalPolygon::new(loops[0].clone(), max_vertices)?;
        let area = poly.area();
        return Ok(MergeResult {
            corridor: poly.bounding_box(),
            merged_polygon: poly,
            total_area: area,
        });
    }

    let a_rects = a.to_rects();
    let b_rects = b.to_rects();
    let (mut best_ra, mut best_rb) = (a_rects[0], b_rects[0]);
    let mut best_dist = i64::MAX;
    for ra in &a_rects {
        for rb in &b_rects {
            let acx = (i64::from(ra.min_x) + i64::from(ra.max_x)) / 2;
            let acz = (i64::from(ra.min_z) + i64::from(ra.max_z)) / 2;
            let bcx = (i64::from(rb.min_x) + i64::from(rb.max_x)) / 2;
            let bcz = (i64::from(rb.min_z) + i64::from(rb.max_z)) / 2;
            let dist = (acx - bcx).abs() + (acz - bcz).abs();
            if dist < best_dist {
                best_dist = dist;
                best_ra = *ra;
                best_rb = *rb;
            }
        }
    }

    let w = corridor_width.max(1);
    let half = (w - 1) / 2;
    let acx = (best_ra.min_x + best_ra.max_x) / 2;
    let acz = (best_ra.min_z + best_ra.max_z) / 2;
    let bcx = (best_rb.min_x + best_rb.max_x) / 2;
    let bcz = (best_rb.min_z + best_rb.max_z) / 2;

    let corridor = if (best_ra.max_x >= best_rb.min_x) && (best_rb.max_x >= best_ra.min_x) {
        let overlap_min = best_ra.min_x.max(best_rb.min_x);
        let overlap_max = best_ra.max_x.min(best_rb.max_x);
        let cx = (overlap_min + overlap_max) / 2;
        Rect2D::new(cx - half, acz, cx - half + w - 1, bcz)
    } else if (best_ra.max_z >= best_rb.min_z) && (best_rb.max_z >= best_ra.min_z) {
        let overlap_min = best_ra.min_z.max(best_rb.min_z);
        let overlap_max = best_ra.max_z.min(best_rb.max_z);
        let cz = (overlap_min + overlap_max) / 2;
        Rect2D::new(acx, cz - half, bcx, cz - half + w - 1)
    } else {
        // L-shaped: join using two perpendicular corridor segments
        let horiz = Rect2D::new(acx, acz - half, bcx, acz - half + w - 1);
        let vert = Rect2D::new(bcx - half, acz, bcx - half + w - 1, bcz);
        let merged = direct
            .union(&CellRegion::from_rect(&horiz))
            .union(&CellRegion::from_rect(&vert));
        let loops = merged.extract_loops();
        if loops.len() != 1 {
            return Err(ClaimError::InvalidGeometry(
                "L-corridor merge produced disconnected or holed region".to_owned(),
            ));
        }
        let poly = OrthogonalPolygon::new(loops[0].clone(), max_vertices)?;
        let area = poly.area();
        return Ok(MergeResult {
            corridor: horiz,
            merged_polygon: poly,
            total_area: area,
        });
    };

    let merged = direct.union(&CellRegion::from_rect(&corridor));
    let loops = merged.extract_loops();
    if loops.len() != 1 {
        return Err(ClaimError::InvalidGeometry(
            "corridor merge produced disconnected or holed region".to_owned(),
        ));
    }
    let poly = OrthogonalPolygon::new(loops[0].clone(), max_vertices)?;
    let area = poly.area();
    Ok(MergeResult {
        corridor,
        merged_polygon: poly,
        total_area: area,
    })
}
