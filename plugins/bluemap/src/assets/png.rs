//! Minimal pure-Rust PNG decoder and RGBA8 encoder using `flate2` (zero extra crates).
//!
//! Decoder supports non-interlaced 8-bit and 16-bit PNGs with color types:
//! - `0` (Grayscale + optional `tRNS`)
//! - `2` (RGB + optional `tRNS`)
//! - `3` (Indexed `PLTE` + optional `tRNS`)
//! - `4` (Grayscale + Alpha)
//! - `6` (RGBA)
//!   and all 5 PNG scanline filters (`None`, `Sub`, `Up`, `Average`, `Paeth`).

use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;

const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
/// Hard pixel buffer limit (16 MiB = 2048×2048 RGBA) to guard against malformed inputs.
const MAX_PIXELS: usize = 2048 * 2048;

/// Decoded RGBA8 image buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    /// Row-major RGBA8 pixels (`width * height * 4` bytes).
    pub data: Vec<u8>,
}

impl RgbaImage {
    /// Creates a solid-filled RGBA8 image.
    #[must_use]
    pub fn filled(width: u32, height: u32, rgba: [u8; 4]) -> Self {
        let count = (width as usize).saturating_mul(height as usize);
        let mut data = Vec::with_capacity(count * 4);
        for _ in 0..count {
            data.extend_from_slice(&rgba);
        }
        Self {
            width,
            height,
            data,
        }
    }

    /// Reads one pixel clamped to image bounds.
    #[inline]
    #[must_use]
    pub fn get_pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let cx = x.min(self.width.saturating_sub(1)) as usize;
        let cy = y.min(self.height.saturating_sub(1)) as usize;
        let off = (cy * self.width as usize + cx) * 4;
        [
            self.data[off],
            self.data[off + 1],
            self.data[off + 2],
            self.data[off + 3],
        ]
    }

    /// Writes one pixel if in bounds.
    #[inline]
    pub fn set_pixel(&mut self, x: u32, y: u32, rgba: [u8; 4]) {
        if x < self.width && y < self.height {
            let off = (y as usize * self.width as usize + x as usize) * 4;
            self.data[off..off + 4].copy_from_slice(&rgba);
        }
    }

    /// If `self` is a vertical Minecraft animation strip (`height > width && height % width == 0`),
    /// returns frame 0 (`width × width`). Otherwise returns a clone.
    #[must_use]
    pub fn first_animation_frame(&self) -> Self {
        if self.height > self.width && self.width > 0 && self.height.is_multiple_of(self.width) {
            let row_bytes = self.width as usize * 4;
            let frame_bytes = row_bytes * self.width as usize;
            Self {
                width: self.width,
                height: self.width,
                data: self.data[..frame_bytes].to_vec(),
            }
        } else {
            self.clone()
        }
    }

    /// Nearest-neighbor resize preserving crisp pixel-art edges.
    #[must_use]
    pub fn resize_nearest(&self, dst_w: u32, dst_h: u32) -> Self {
        if self.width == dst_w && self.height == dst_h {
            return self.clone();
        }
        let mut out = Vec::with_capacity((dst_w * dst_h * 4) as usize);
        let sw = self.width.max(1);
        let sh = self.height.max(1);
        for dy in 0..dst_h {
            let sy = (dy * sh / dst_h.max(1)).min(sh - 1);
            for dx in 0..dst_w {
                let sx = (dx * sw / dst_w.max(1)).min(sw - 1);
                out.extend_from_slice(&self.get_pixel(sx, sy));
            }
        }
        Self {
            width: dst_w,
            height: dst_h,
            data: out,
        }
    }
}

/// Decodes a PNG byte slice into [`RgbaImage`].
pub fn decode_png(bytes: &[u8]) -> Result<RgbaImage, String> {
    if bytes.len() < 8 || &bytes[0..8] != PNG_SIG {
        return Err("invalid PNG signature".to_owned());
    }
    let mut pos = 8usize;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut bit_depth = 0u8;
    let mut color_type = 0u8;
    let mut saw_ihdr = false;
    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut idat: Vec<u8> = Vec::new();

    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
            as usize;
        let ctype = &bytes[pos + 4..pos + 8];
        let data_start = pos + 8;
        let data_end = data_start
            .checked_add(len)
            .ok_or_else(|| "PNG chunk length overflow".to_owned())?;
        if data_end + 4 > bytes.len() {
            return Err("PNG chunk truncated".to_owned());
        }
        let chunk = &bytes[data_start..data_end];
        match ctype {
            b"IHDR" => {
                if chunk.len() != 13 {
                    return Err("invalid IHDR length".to_owned());
                }
                width = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                height = u32::from_be_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
                bit_depth = chunk[8];
                color_type = chunk[9];
                let interlace = chunk[12];
                if width == 0 || height == 0 {
                    return Err("PNG zero dimension".to_owned());
                }
                let px = (width as usize)
                    .checked_mul(height as usize)
                    .ok_or_else(|| "PNG dimension overflow".to_owned())?;
                if px > MAX_PIXELS {
                    return Err(format!("PNG exceeds max pixel cap ({width}x{height})"));
                }
                if interlace != 0 {
                    return Err("interlaced PNG not supported".to_owned());
                }
                saw_ihdr = true;
            }
            b"PLTE" => {
                palette.clear();
                for &[r, g, b] in chunk.as_chunks::<3>().0 {
                    palette.push([r, g, b]);
                }
            }
            b"tRNS" => {
                trns = chunk.to_vec();
            }
            b"IDAT" => {
                idat.extend_from_slice(chunk);
            }
            b"IEND" => break,
            _ => {}
        }
        pos = data_end + 4;
    }

    if !saw_ihdr {
        return Err("PNG missing IHDR".to_owned());
    }
    let channels = match color_type {
        0 | 3 => 1usize,
        2 => 3usize,
        4 => 2usize,
        6 => 4usize,
        other => return Err(format!("unsupported PNG color type {other}")),
    };
    if !matches!(bit_depth, 1 | 2 | 4 | 8 | 16) {
        return Err(format!("unsupported PNG bit depth {bit_depth}"));
    }

    let bits_per_pixel = channels * usize::from(bit_depth);
    let stride = (width as usize * bits_per_pixel).div_ceil(8);
    let bpp = bits_per_pixel.div_ceil(8);
    let expected = (stride + 1) * height as usize;

    let mut raw = Vec::with_capacity(expected);
    ZlibDecoder::new(idat.as_slice())
        .take((expected as u64) + 16)
        .read_to_end(&mut raw)
        .map_err(|e| format!("PNG zlib inflate failed: {e}"))?;
    if raw.len() < expected {
        return Err(format!(
            "PNG scanline data too short ({} < {expected})",
            raw.len()
        ));
    }

    let mut prev = vec![0u8; stride];
    let mut cur = vec![0u8; stride];
    let mut out = vec![0u8; width as usize * height as usize * 4];

    for y in 0..height as usize {
        let row_off = y * (stride + 1);
        let filter = raw[row_off];
        let src = &raw[row_off + 1..row_off + 1 + stride];
        unfilter_row(filter, src, &prev, &mut cur, bpp)?;
        expand_row_rgba(
            color_type,
            bit_depth,
            width as usize,
            &cur,
            &palette,
            &trns,
            &mut out[y * width as usize * 4..(y + 1) * width as usize * 4],
        )?;
        std::mem::swap(&mut prev, &mut cur);
    }

    Ok(RgbaImage {
        width,
        height,
        data: out,
    })
}

fn unfilter_row(
    filter: u8,
    src: &[u8],
    prev: &[u8],
    dst: &mut [u8],
    bpp: usize,
) -> Result<(), String> {
    match filter {
        0 => dst.copy_from_slice(src),
        1 => {
            for i in 0..src.len() {
                let a = if i >= bpp { dst[i - bpp] } else { 0 };
                dst[i] = src[i].wrapping_add(a);
            }
        }
        2 => {
            for i in 0..src.len() {
                dst[i] = src[i].wrapping_add(prev[i]);
            }
        }
        3 => {
            for i in 0..src.len() {
                let a = if i >= bpp { u16::from(dst[i - bpp]) } else { 0 };
                let b = u16::from(prev[i]);
                dst[i] = src[i].wrapping_add(((a + b) / 2) as u8);
            }
        }
        4 => {
            for i in 0..src.len() {
                let a = if i >= bpp { dst[i - bpp] } else { 0 };
                let b = prev[i];
                let c = if i >= bpp { prev[i - bpp] } else { 0 };
                dst[i] = src[i].wrapping_add(paeth(a, b, c));
            }
        }
        other => return Err(format!("unsupported PNG filter {other}")),
    }
    Ok(())
}

#[inline]
fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let ai = i32::from(a);
    let bi = i32::from(b);
    let ci = i32::from(c);
    let p = ai + bi - ci;
    let pa = (p - ai).abs();
    let pb = (p - bi).abs();
    let pc = (p - ci).abs();
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

fn expand_row_rgba(
    color_type: u8,
    bit_depth: u8,
    width: usize,
    row: &[u8],
    palette: &[[u8; 3]],
    trns: &[u8],
    out: &mut [u8],
) -> Result<(), String> {
    match (color_type, bit_depth) {
        (6, 8) => out.copy_from_slice(&row[..width * 4]),
        (6, 16) => {
            for x in 0..width {
                let s = x * 8;
                let d = x * 4;
                out[d] = row[s];
                out[d + 1] = row[s + 2];
                out[d + 2] = row[s + 4];
                out[d + 3] = row[s + 6];
            }
        }
        (2, 8) => {
            let trgb = (trns.len() >= 6).then(|| [trns[1], trns[3], trns[5]]);
            for x in 0..width {
                let rgb = [row[x * 3], row[x * 3 + 1], row[x * 3 + 2]];
                let a = if trgb == Some(rgb) { 0 } else { 255 };
                let d = x * 4;
                out[d] = rgb[0];
                out[d + 1] = rgb[1];
                out[d + 2] = rgb[2];
                out[d + 3] = a;
            }
        }
        (2, 16) => {
            for x in 0..width {
                let s = x * 6;
                let d = x * 4;
                out[d] = row[s];
                out[d + 1] = row[s + 2];
                out[d + 2] = row[s + 4];
                out[d + 3] = 255;
            }
        }
        (4, 8) => {
            for x in 0..width {
                let g = row[x * 2];
                let a = row[x * 2 + 1];
                let d = x * 4;
                out[d] = g;
                out[d + 1] = g;
                out[d + 2] = g;
                out[d + 3] = a;
            }
        }
        (4, 16) => {
            for x in 0..width {
                let g = row[x * 4];
                let a = row[x * 4 + 2];
                let d = x * 4;
                out[d] = g;
                out[d + 1] = g;
                out[d + 2] = g;
                out[d + 3] = a;
            }
        }
        (0, 8) => {
            let tgray = (trns.len() >= 2).then(|| trns[1]);
            for (x, &g) in row.iter().enumerate().take(width) {
                let a = if tgray == Some(g) { 0 } else { 255 };
                let d = x * 4;
                out[d] = g;
                out[d + 1] = g;
                out[d + 2] = g;
                out[d + 3] = a;
            }
        }
        (0, 16) => {
            for x in 0..width {
                let g = row[x * 2];
                let d = x * 4;
                out[d] = g;
                out[d + 1] = g;
                out[d + 2] = g;
                out[d + 3] = 255;
            }
        }
        (0, bd @ (1 | 2 | 4)) => {
            let max_v = ((1u16 << bd) - 1) as u8;
            let mask = max_v;
            let per_byte = 8 / usize::from(bd);
            for x in 0..width {
                let byte = row[x / per_byte];
                let shift = (per_byte - 1 - (x % per_byte)) * usize::from(bd);
                let v = (byte >> shift) & mask;
                let g = ((u16::from(v) * 255) / u16::from(max_v)) as u8;
                let d = x * 4;
                out[d] = g;
                out[d + 1] = g;
                out[d + 2] = g;
                out[d + 3] = 255;
            }
        }
        (3, bd @ (1 | 2 | 4 | 8)) => {
            let mask = (1u8 << bd.min(7))
                .wrapping_sub(1)
                .max(if bd == 8 { 255 } else { 0 });
            let per_byte = 8 / usize::from(bd);
            for x in 0..width {
                let idx = if bd == 8 {
                    usize::from(row[x])
                } else {
                    let byte = row[x / per_byte];
                    let shift = (per_byte - 1 - (x % per_byte)) * usize::from(bd);
                    usize::from((byte >> shift) & mask)
                };
                let rgb = palette.get(idx).copied().unwrap_or([255, 0, 255]);
                let a = trns.get(idx).copied().unwrap_or(255);
                let d = x * 4;
                out[d] = rgb[0];
                out[d + 1] = rgb[1];
                out[d + 2] = rgb[2];
                out[d + 3] = a;
            }
        }
        (ct, bd) => return Err(format!("unsupported PNG format ct={ct} bd={bd}")),
    }
    Ok(())
}

/// Encodes an RGBA8 image into a valid PNG byte vector (compression level 6).
#[must_use]
pub fn encode_png(img: &RgbaImage) -> Vec<u8> {
    let row_bytes = img.width as usize * 4;
    let mut raw = Vec::with_capacity((row_bytes + 1) * img.height as usize);
    for y in 0..img.height as usize {
        raw.push(0); // Filter: None
        raw.extend_from_slice(&img.data[y * row_bytes..(y + 1) * row_bytes]);
    }
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    let _ = enc.write_all(&raw);
    let idat = enc.finish().unwrap_or_default();

    let mut out = Vec::with_capacity(idat.len() + 64);
    out.extend_from_slice(PNG_SIG);

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&img.width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&img.height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 6; // RGBA
    write_chunk(&mut out, b"IHDR", &ihdr);
    write_chunk(&mut out, b"IDAT", &idat);
    write_chunk(&mut out, b"IEND", &[]);
    out
}

fn write_chunk(out: &mut Vec<u8>, ctype: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(ctype);
    out.extend_from_slice(data);
    let crc = crc32_ieee(&out[crc_start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// Standard IEEE 802.3 CRC-32 checksum (PNG chunks).
#[must_use]
pub fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}
