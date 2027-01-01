//! Ray-slab face selection for GP3D-style ScrollResize on 3D boxes and 2D rects.

/// Cardinal or vertical face of a claim box selected for interactive resizing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FaceDir {
    North, // -Z
    South, // +Z
    West,  // -X
    East,  // +X
    Down,  // -Y
    Up,    // +Y
}

impl FaceDir {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::North => "north",
            Self::South => "south",
            Self::West => "west",
            Self::East => "east",
            Self::Down => "down",
            Self::Up => "up",
        }
    }
}

/// Picks the closest face of an axis-aligned box `[min, max]` intersected by a ray `(origin, dir)`.
/// Returns `(FaceDir, hit_distance)` if the ray strikes the box within `max_dist`.
pub fn pick_box_face(
    origin: [f64; 3],
    dir: [f64; 3],
    min: [i32; 3],
    max: [i32; 3],
    max_dist: f64,
) -> Option<(FaceDir, f64)> {
    let bmin = [f64::from(min[0]), f64::from(min[1]), f64::from(min[2])];
    let bmax = [
        f64::from(max[0]) + 1.0,
        f64::from(max[1]) + 1.0,
        f64::from(max[2]) + 1.0,
    ];

    let mut tmin = 0.0f64;
    let mut tmax = max_dist;
    let mut hit_face = FaceDir::North;
    let mut hit_any = false;

    let axes = [
        (0, FaceDir::West, FaceDir::East),
        (1, FaceDir::Down, FaceDir::Up),
        (2, FaceDir::North, FaceDir::South),
    ];

    for (axis, neg_face, pos_face) in axes {
        if dir[axis].abs() < 1e-9 {
            if origin[axis] < bmin[axis] || origin[axis] > bmax[axis] {
                return None;
            }
            continue;
        }
        let inv = 1.0 / dir[axis];
        let mut t1 = (bmin[axis] - origin[axis]) * inv;
        let mut t2 = (bmax[axis] - origin[axis]) * inv;
        let mut near_face = neg_face;
        let mut far_face = pos_face;
        if t1 > t2 {
            std::mem::swap(&mut t1, &mut t2);
            std::mem::swap(&mut near_face, &mut far_face);
        }
        if t1 > tmin {
            tmin = t1;
            hit_face = near_face;
            hit_any = true;
        } else if !hit_any && t2 < tmax {
            hit_face = far_face;
        }
        tmax = tmax.min(t2);
        if tmin > tmax {
            return None;
        }
    }

    if tmin > max_dist {
        return None;
    }
    if hit_any {
        return Some((hit_face, tmin));
    }
    // Inside the box: pick the closest exit face!
    let mut exit_t = f64::MAX;
    let mut exit_face = FaceDir::North;
    for (axis, neg_face, pos_face) in axes {
        if dir[axis] > 1e-9 {
            let t = (bmax[axis] - origin[axis]) / dir[axis];
            if t >= 0.0 && t < exit_t {
                exit_t = t;
                exit_face = pos_face;
            }
        } else if dir[axis] < -1e-9 {
            let t = (bmin[axis] - origin[axis]) / dir[axis];
            if t >= 0.0 && t < exit_t {
                exit_t = t;
                exit_face = neg_face;
            }
        }
    }
    (exit_t <= max_dist).then_some((exit_face, exit_t))
}
