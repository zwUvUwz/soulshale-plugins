//! Compact quantized `.b3m` v1 binary mesh format (`12 B/vertex`, `0 B` index buffer).
//!
//! Header (24 bytes LE):
//! - `magic: [u8; 4]` = `b"B3M1"`
//! - `version: u16` = `1`
//! - `min_y: i16` (world block Y origin for vertical quantization)
//! - `chunk_count: u16`
//! - `opaque_quads: u32`
//! - `cutout_quads: u32`
//! - `translucent_quads: u32`
//! - `tint_count: u16` (number of RGB triples following header; `tint_idx == 0` is implicit white)
//!
//! Body:
//! - `tint_palette`: `tint_count * 3` bytes (`[R, G, B]`)
//! - `opaque_verts`: `opaque_quads * 4` vertices
//! - `cutout_verts`: `cutout_quads * 4` vertices
//! - `translucent_verts`: `translucent_quads * 4` vertices
//!
//! Vertex (exact 12 bytes LE):
//! - `x: u16` (`1/16` block relative to chunk/region X origin)
//! - `y: u16` (`1/16` block relative to `min_y`)
//! - `z: u16` (`1/16` block relative to chunk/region Z origin)
//! - `tile_id: u16` (index in `atlas.json`)
//! - `u: u8` (`1/16` texel local U, `0..=240`)
//! - `v: u8` (`1/16` texel local V, `0..=240`)
//! - `meta: u8` (`dir:3 | ao:2 << 3 | sky:3 << 5`)
//! - `tint_idx: u8` (`0` = `[255,255,255]`, `1..=255` = `tint_palette[idx-1]`)

/// Fixed magic header bytes.
pub const B3M_MAGIC: &[u8; 4] = b"B3M1";
/// Format version number.
pub const B3M_VERSION: u16 = 1;
/// Header size in bytes.
pub const B3M_HEADER_LEN: usize = 24;
/// Exact encoded byte size of one vertex.
pub const B3M_VERTEX_LEN: usize = 12;
/// Fixed vertical offset bias allowing sub-block overhangs below `min_y` (`-64 - 16 = -80`).
pub const B3M_DEFAULT_MIN_Y: i16 = -80;

/// One quantized `.b3m` vertex (`12` bytes on wire).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct B3mVertex {
    pub x: u16,
    pub y: u16,
    pub z: u16,
    pub tile_id: u16,
    pub u: u8,
    pub v: u8,
    pub meta: u8,
    pub tint_idx: u8,
}

impl B3mVertex {
    /// Packs `face_dir` (`0..=5`), `ao` (`0..=3`), and `sky` (`0..=7`) into `meta`.
    #[inline]
    #[must_use]
    pub const fn pack_meta(face_dir: u8, ao: u8, sky: u8) -> u8 {
        (face_dir & 0x07) | ((ao & 0x03) << 3) | ((sky & 0x07) << 5)
    }

    #[inline]
    pub fn write_to(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.x.to_le_bytes());
        out.extend_from_slice(&self.y.to_le_bytes());
        out.extend_from_slice(&self.z.to_le_bytes());
        out.extend_from_slice(&self.tile_id.to_le_bytes());
        out.push(self.u);
        out.push(self.v);
        out.push(self.meta);
        out.push(self.tint_idx);
    }

    #[inline]
    #[must_use]
    pub fn read_from(slice: &[u8]) -> Option<Self> {
        if slice.len() < B3M_VERTEX_LEN {
            return None;
        }
        Some(Self {
            x: u16::from_le_bytes([slice[0], slice[1]]),
            y: u16::from_le_bytes([slice[2], slice[3]]),
            z: u16::from_le_bytes([slice[4], slice[5]]),
            tile_id: u16::from_le_bytes([slice[6], slice[7]]),
            u: slice[8],
            v: slice[9],
            meta: slice[10],
            tint_idx: slice[11],
        })
    }
}

/// Decoded `.b3m` mesh container (for one chunk or one merged `8×8` region).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct B3mMesh {
    pub min_y: i16,
    pub chunk_count: u16,
    /// RGB tint palette entries; index `0` is implicit white `[255, 255, 255]`.
    pub tint_palette: Vec<[u8; 3]>,
    pub opaque: Vec<B3mVertex>,
    pub cutout: Vec<B3mVertex>,
    pub translucent: Vec<B3mVertex>,
}

impl B3mMesh {
    /// Creates an empty mesh anchored at `min_y`.
    #[must_use]
    pub fn new(min_y: i16) -> Self {
        Self {
            min_y,
            chunk_count: 1,
            tint_palette: Vec::new(),
            opaque: Vec::new(),
            cutout: Vec::new(),
            translucent: Vec::new(),
        }
    }

    /// Total quad count across all 3 render buckets.
    #[must_use]
    pub fn quad_count(&self) -> usize {
        (self.opaque.len() + self.cutout.len() + self.translucent.len()) / 4
    }

    /// Returns `true` if no geometry was emitted.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.opaque.is_empty() && self.cutout.is_empty() && self.translucent.is_empty()
    }

    /// Inserts or looks up an RGB tint in the palette (`[255,255,255]` -> `0`).
    /// Caps palette at `255` entries by picking nearest Euclidean RGB color when full.
    pub fn intern_tint(&mut self, rgb: [u8; 3]) -> u8 {
        if rgb == [255, 255, 255] {
            return 0;
        }
        if let Some(pos) = self.tint_palette.iter().position(|&c| c == rgb) {
            return (pos + 1) as u8;
        }
        if self.tint_palette.len() < 255 {
            self.tint_palette.push(rgb);
            return self.tint_palette.len() as u8;
        }
        // Palette full: snap to nearest existing RGB entry.
        let mut best_idx = 0usize;
        let mut best_dist = i32::MAX;
        for (i, c) in self.tint_palette.iter().enumerate() {
            let dr = i32::from(c[0]) - i32::from(rgb[0]);
            let dg = i32::from(c[1]) - i32::from(rgb[1]);
            let db = i32::from(c[2]) - i32::from(rgb[2]);
            let d = dr * dr + dg * dg + db * db;
            if d < best_dist {
                best_dist = d;
                best_idx = i;
            }
        }
        (best_idx + 1) as u8
    }

    /// Encodes the mesh into compact `.b3m` v1 bytes.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let opaque_quads = (self.opaque.len() / 4) as u32;
        let cutout_quads = (self.cutout.len() / 4) as u32;
        let trans_quads = (self.translucent.len() / 4) as u32;
        let tint_count = self.tint_palette.len().min(255) as u16;
        let total_verts =
            (opaque_quads as usize + cutout_quads as usize + trans_quads as usize) * 4;
        let mut out = Vec::with_capacity(
            B3M_HEADER_LEN + usize::from(tint_count) * 3 + total_verts * B3M_VERTEX_LEN,
        );
        out.extend_from_slice(B3M_MAGIC);
        out.extend_from_slice(&B3M_VERSION.to_le_bytes());
        out.extend_from_slice(&self.min_y.to_le_bytes());
        out.extend_from_slice(&self.chunk_count.to_le_bytes());
        out.extend_from_slice(&opaque_quads.to_le_bytes());
        out.extend_from_slice(&cutout_quads.to_le_bytes());
        out.extend_from_slice(&trans_quads.to_le_bytes());
        out.extend_from_slice(&tint_count.to_le_bytes());

        for c in self.tint_palette.iter().take(usize::from(tint_count)) {
            out.extend_from_slice(c);
        }
        for v in self.opaque.iter().take(opaque_quads as usize * 4) {
            v.write_to(&mut out);
        }
        for v in self.cutout.iter().take(cutout_quads as usize * 4) {
            v.write_to(&mut out);
        }
        for v in self.translucent.iter().take(trans_quads as usize * 4) {
            v.write_to(&mut out);
        }
        out
    }

    /// Decodes a `.b3m` v1 byte slice.
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < B3M_HEADER_LEN {
            return Err("b3m truncated header".to_owned());
        }
        if &bytes[0..4] != B3M_MAGIC {
            return Err("b3m bad magic".to_owned());
        }
        let version = u16::from_le_bytes([bytes[4], bytes[5]]);
        if version != B3M_VERSION {
            return Err(format!("b3m unsupported version {version}"));
        }
        let min_y = i16::from_le_bytes([bytes[6], bytes[7]]);
        let chunk_count = u16::from_le_bytes([bytes[8], bytes[9]]);
        let opaque_quads = u32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]) as usize;
        let cutout_quads = u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]) as usize;
        let trans_quads = u32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]) as usize;
        let tint_count = u16::from_le_bytes([bytes[22], bytes[23]]) as usize;

        let mut cursor = B3M_HEADER_LEN;
        let tint_bytes = tint_count.checked_mul(3).ok_or("b3m tint overflow")?;
        if cursor + tint_bytes > bytes.len() {
            return Err("b3m truncated palette".to_owned());
        }
        let mut tint_palette = Vec::with_capacity(tint_count);
        for &c in bytes[cursor..cursor + tint_bytes].as_chunks::<3>().0 {
            tint_palette.push(c);
        }
        cursor += tint_bytes;

        let opaque = read_verts(bytes, &mut cursor, opaque_quads * 4)?;
        let cutout = read_verts(bytes, &mut cursor, cutout_quads * 4)?;
        let translucent = read_verts(bytes, &mut cursor, trans_quads * 4)?;

        Ok(Self {
            min_y,
            chunk_count,
            tint_palette,
            opaque,
            cutout,
            translucent,
        })
    }

    /// Merges a chunk-local mesh shifted by local chunk offset `(lx, lz)` (`0..8`) into `self`.
    pub fn merge_chunk_shifted(&mut self, chunk: &B3mMesh, lx: i32, lz: i32) {
        let dx = (lx.clamp(0, 7) as u16) * 256; // 16 blocks * 16 sub-units
        let dz = (lz.clamp(0, 7) as u16) * 256;
        let dy = i32::from(chunk.min_y) - i32::from(self.min_y);

        // Pre-remap chunk tint palette indices to self's shared palette.
        let mut remap = vec![0u8; chunk.tint_palette.len() + 1];
        for (i, &rgb) in chunk.tint_palette.iter().enumerate() {
            remap[i + 1] = self.intern_tint(rgb);
        }

        let shift_push = |dst: &mut Vec<B3mVertex>, src: &[B3mVertex], remap: &[u8]| {
            dst.reserve(src.len());
            for v in src {
                let ny = (i32::from(v.y) + dy * 16).clamp(0, 65_535) as u16;
                let ti = remap.get(usize::from(v.tint_idx)).copied().unwrap_or(0);
                dst.push(B3mVertex {
                    x: v.x.saturating_add(dx),
                    y: ny,
                    z: v.z.saturating_add(dz),
                    tile_id: v.tile_id,
                    u: v.u,
                    v: v.v,
                    meta: v.meta,
                    tint_idx: ti,
                });
            }
        };

        shift_push(&mut self.opaque, &chunk.opaque, &remap);
        shift_push(&mut self.cutout, &chunk.cutout, &remap);
        shift_push(&mut self.translucent, &chunk.translucent, &remap);
    }
}

fn read_verts(bytes: &[u8], cursor: &mut usize, count: usize) -> Result<Vec<B3mVertex>, String> {
    let need = count.checked_mul(B3M_VERTEX_LEN).ok_or("b3m verts overflow")?;
    let end = cursor.checked_add(need).ok_or("b3m cursor overflow")?;
    if end > bytes.len() {
        return Err("b3m truncated vertices".to_owned());
    }
    let mut out = Vec::with_capacity(count);
    for slice in bytes[*cursor..end].as_chunks::<B3M_VERTEX_LEN>().0 {
        out.push(B3mVertex::read_from(slice).ok_or("b3m vertex decode")?);
    }
    *cursor = end;
    Ok(out)
}
