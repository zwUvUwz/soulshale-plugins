//! Player clipboard storage with palette compression, rotation, flipping, and tiled sampling.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::geometry::{Direction, Vec3i, flip_offset, rotate_blockstate_props, rotate_offset_y};
use crate::pattern::is_air_id;

/// Captured block region relative to a player's copy origin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clipboard {
    /// Width along X.
    pub width: i32,
    /// Height along Y.
    pub height: i32,
    /// Length along Z.
    pub length: i32,
    /// Offset from player origin to the minimum corner (`min - origin`).
    pub offset: Vec3i,
    /// Block state palette mapping integer indices to Minecraft state strings.
    pub palette: Vec<String>,
    /// Flat palette indices ordered X fastest, then Z, then Y (`(y * length + z) * width + x`).
    pub blocks: Vec<u32>,
}

impl Clipboard {
    /// Creates a clipboard from an inclusive cuboid's flattened X-Z-Y block states and copy origin.
    pub fn from_states(
        min: Vec3i,
        width: i32,
        height: i32,
        length: i32,
        origin: Vec3i,
        states: &[String],
    ) -> Self {
        let mut palette = Vec::new();
        let mut index_map: HashMap<String, u32> = HashMap::new();
        let mut blocks = Vec::with_capacity(states.len());

        for state in states {
            let id = if let Some(&existing) = index_map.get(state) {
                existing
            } else {
                let next = u32::try_from(palette.len()).unwrap_or(0);
                palette.push(state.clone());
                index_map.insert(state.clone(), next);
                next
            };
            blocks.push(id);
        }

        Self {
            width,
            height,
            length,
            offset: min.sub(origin),
            palette,
            blocks,
        }
    }

    /// Total block volume held in this clipboard.
    pub fn volume(&self) -> usize {
        self.blocks.len()
    }

    /// Number of distinct block states in the palette.
    pub fn palette_len(&self) -> usize {
        self.palette.len()
    }

    /// Computes the flat index for local `(x, y, z)`.
    #[inline]
    pub fn flat_index(&self, x: i32, y: i32, z: i32) -> Option<usize> {
        if x < 0 || y < 0 || z < 0 || x >= self.width || y >= self.height || z >= self.length {
            return None;
        }
        let idx = ((y as usize) * (self.length as usize) + (z as usize)) * (self.width as usize)
            + (x as usize);
        (idx < self.blocks.len()).then_some(idx)
    }

    /// Reads the block state string at local `(x, y, z)`.
    pub fn get(&self, x: i32, y: i32, z: i32) -> Option<&str> {
        let idx = self.flat_index(x, y, z)?;
        let pal = self.blocks[idx] as usize;
        self.palette.get(pal).map(String::as_str)
    }

    /// Samples the clipboard tiled modulo its dimensions (used by `#clipboard` pattern).
    pub fn sample_tiled(&self, pos: Vec3i) -> Option<&str> {
        if self.width <= 0 || self.height <= 0 || self.length <= 0 {
            return None;
        }
        let lx = pos.x.rem_euclid(self.width);
        let ly = pos.y.rem_euclid(self.height);
        let lz = pos.z.rem_euclid(self.length);
        self.get(lx, ly, lz)
    }

    /// Counts non-air blocks stored in the clipboard.
    pub fn non_air_count(&self) -> usize {
        let air_flags: Vec<bool> = self.palette.iter().map(|s| is_air_id(s)).collect();
        self.blocks
            .iter()
            .filter(|&&idx| !air_flags.get(idx as usize).copied().unwrap_or(true))
            .count()
    }

    /// Rotates the clipboard around the copy origin clockwise (looking from +Y) by a multiple of 90°.
    pub fn rotated(&self, degrees: i32) -> Self {
        let steps = degrees.div_euclid(90).rem_euclid(4);
        if steps == 0 {
            return self.clone();
        }

        let mut min = Vec3i::new(i32::MAX, i32::MAX, i32::MAX);
        let mut max = Vec3i::new(i32::MIN, i32::MIN, i32::MIN);

        // Compute rotated bounding box from the 8 corners relative to origin.
        for dx in [0, self.width - 1] {
            for dy in [0, self.height - 1] {
                for dz in [0, self.length - 1] {
                    let rel = self.offset.add(Vec3i::new(dx, dy, dz));
                    let r = rotate_offset_y(rel, steps * 90);
                    min.x = min.x.min(r.x);
                    min.y = min.y.min(r.y);
                    min.z = min.z.min(r.z);
                    max.x = max.x.max(r.x);
                    max.y = max.y.max(r.y);
                    max.z = max.z.max(r.z);
                }
            }
        }

        let new_w = max.x - min.x + 1;
        let new_h = max.y - min.y + 1;
        let new_l = max.z - min.z + 1;
        let new_palette: Vec<String> = self
            .palette
            .iter()
            .map(|s| rotate_blockstate_props(s, steps * 90))
            .collect();
        let mut new_blocks = vec![0u32; (new_w * new_h * new_l) as usize];

        for y in 0..self.height {
            for z in 0..self.length {
                for x in 0..self.width {
                    if let Some(src_idx) = self.flat_index(x, y, z) {
                        let pal = self.blocks[src_idx];
                        let rel = self.offset.add(Vec3i::new(x, y, z));
                        let r = rotate_offset_y(rel, steps * 90);
                        let nx = r.x - min.x;
                        let ny = r.y - min.y;
                        let nz = r.z - min.z;
                        let dst_idx =
                            ((ny as usize) * (new_l as usize) + (nz as usize)) * (new_w as usize)
                                + (nx as usize);
                        if let Some(slot) = new_blocks.get_mut(dst_idx) {
                            *slot = pal;
                        }
                    }
                }
            }
        }

        Self {
            width: new_w,
            height: new_h,
            length: new_l,
            offset: min,
            palette: new_palette,
            blocks: new_blocks,
        }
    }

    /// Flips the clipboard across the plane perpendicular to `dir` centered on the copy origin.
    pub fn flipped(&self, dir: Direction) -> Self {
        let mut min = Vec3i::new(i32::MAX, i32::MAX, i32::MAX);
        let mut max = Vec3i::new(i32::MIN, i32::MIN, i32::MIN);

        for dx in [0, self.width - 1] {
            for dy in [0, self.height - 1] {
                for dz in [0, self.length - 1] {
                    let rel = self.offset.add(Vec3i::new(dx, dy, dz));
                    let f = flip_offset(rel, dir);
                    min.x = min.x.min(f.x);
                    min.y = min.y.min(f.y);
                    min.z = min.z.min(f.z);
                    max.x = max.x.max(f.x);
                    max.y = max.y.max(f.y);
                    max.z = max.z.max(f.z);
                }
            }
        }

        let new_w = max.x - min.x + 1;
        let new_h = max.y - min.y + 1;
        let new_l = max.z - min.z + 1;
        let mut new_blocks = vec![0u32; (new_w * new_h * new_l) as usize];

        for y in 0..self.height {
            for z in 0..self.length {
                for x in 0..self.width {
                    if let Some(src_idx) = self.flat_index(x, y, z) {
                        let pal = self.blocks[src_idx];
                        let rel = self.offset.add(Vec3i::new(x, y, z));
                        let f = flip_offset(rel, dir);
                        let nx = f.x - min.x;
                        let ny = f.y - min.y;
                        let nz = f.z - min.z;
                        let dst_idx =
                            ((ny as usize) * (new_l as usize) + (nz as usize)) * (new_w as usize)
                                + (nx as usize);
                        if let Some(slot) = new_blocks.get_mut(dst_idx) {
                            *slot = pal;
                        }
                    }
                }
            }
        }

        Self {
            width: new_w,
            height: new_h,
            length: new_l,
            offset: min,
            palette: self.palette.clone(),
            blocks: new_blocks,
        }
    }

    /// Expands this clipboard into world-space `(position, block_state)` placements at `origin`.
    pub fn paste_entries(&self, origin: Vec3i, skip_air: bool) -> Vec<(Vec3i, String)> {
        let mut out = Vec::with_capacity(self.blocks.len());
        let air_flags: Vec<bool> = self.palette.iter().map(|s| is_air_id(s)).collect();
        for y in 0..self.height {
            for z in 0..self.length {
                for x in 0..self.width {
                    let Some(idx) = self.flat_index(x, y, z) else {
                        continue;
                    };
                    let pal = self.blocks[idx] as usize;
                    if skip_air && air_flags.get(pal).copied().unwrap_or(true) {
                        continue;
                    }
                    let Some(state) = self.palette.get(pal) else {
                        continue;
                    };
                    let world_pos = origin.add(self.offset).add(Vec3i::new(x, y, z));
                    out.push((world_pos, state.clone()));
                }
            }
        }
        out
    }
}
