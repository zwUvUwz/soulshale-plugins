//! Sponge Schematic v2 (`.schem` gzipped NBT) save/load/list/delete engine with JSON fallback.

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use soulshale_plugin::nbt::{Compound, Nbt};

use crate::clipboard::Clipboard;
use crate::error::{RegionEditError, RegionResult};
use crate::geometry::Vec3i;

/// Default Minecraft DataVersion stamped on saved Sponge schematics (1.21.4).
pub const DEFAULT_DATA_VERSION: i32 = 4189;
/// Sponge Schematic v2 format version.
pub const SCHEMATIC_VERSION_V2: i32 = 2;
/// Maximum decompressed schematic NBT payload size (64 MiB).
pub const MAX_SCHEMATIC_NBT_BYTES: u64 = 64 * 1024 * 1024;
/// Maximum schematic volume (`width * height * length`).
pub const MAX_SCHEMATIC_VOLUME: usize = 4_000_000;
/// Maximum schematic palette ID accepted during decoding.
pub const MAX_PALETTE_ID: u32 = 65_535;

/// Validates and sanitizes a schematic name (blocks path traversal).
pub fn sanitize_schem_name(raw: &str) -> RegionResult<String> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_suffix(".schem")
        .or_else(|| trimmed.strip_suffix(".json"))
        .unwrap_or(trimmed);
    if stripped.is_empty()
        || stripped.len() > 64
        || stripped.contains("..")
        || stripped.contains('/')
        || stripped.contains('\\')
        || !stripped
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(RegionEditError::Schematic(format!(
            "Invalid schematic name '{raw}' (use letters, digits, '_' or '-')."
        )));
    }
    Ok(stripped.to_owned())
}

/// Resolves the canonical `.schem` file path under `dir`.
pub fn schematic_path(dir: &Path, name: &str) -> RegionResult<PathBuf> {
    let clean = sanitize_schem_name(name)?;
    Ok(dir.join(format!("{clean}.schem")))
}

/// Encodes a [`Clipboard`] as Sponge Schematic v2 binary NBT bytes (uncompressed).
pub fn encode_sponge_v2_nbt(cb: &Clipboard) -> RegionResult<Vec<u8>> {
    let w = i16::try_from(cb.width)
        .map_err(|_| RegionEditError::Schematic("Schematic width exceeds i16::MAX.".to_owned()))?;
    let h = i16::try_from(cb.height)
        .map_err(|_| RegionEditError::Schematic("Schematic height exceeds i16::MAX.".to_owned()))?;
    let l = i16::try_from(cb.length)
        .map_err(|_| RegionEditError::Schematic("Schematic length exceeds i16::MAX.".to_owned()))?;

    let mut palette = Compound::new();
    for (idx, state) in cb.palette.iter().enumerate() {
        let id = i32::try_from(idx)
            .map_err(|_| RegionEditError::Schematic("Palette exceeds i32::MAX.".to_owned()))?;
        palette.insert(state.clone(), Nbt::Int(id));
    }

    let mut block_data: Vec<i8> = Vec::with_capacity(cb.blocks.len());
    for &idx in &cb.blocks {
        encode_varint_i8(idx, &mut block_data);
    }

    let metadata = Compound::new()
        .with("WEOffsetX", Nbt::Int(cb.offset.x))
        .with("WEOffsetY", Nbt::Int(cb.offset.y))
        .with("WEOffsetZ", Nbt::Int(cb.offset.z));

    let root = Compound::new()
        .with("Version", Nbt::Int(SCHEMATIC_VERSION_V2))
        .with("DataVersion", Nbt::Int(DEFAULT_DATA_VERSION))
        .with("Width", Nbt::Short(w))
        .with("Height", Nbt::Short(h))
        .with("Length", Nbt::Short(l))
        .with("Offset", Nbt::IntArray(vec![0, 0, 0]))
        .with("Metadata", Nbt::Compound(metadata))
        .with("PaletteMax", Nbt::Int(i32::try_from(cb.palette.len()).unwrap_or(0)))
        .with("Palette", Nbt::Compound(palette))
        .with("BlockData", Nbt::ByteArray(block_data));

    Ok(root.to_bytes())
}

/// Decodes a Sponge Schematic v2 or v3 binary NBT payload (uncompressed) into a [`Clipboard`].
pub fn decode_sponge_nbt(nbt_bytes: &[u8]) -> RegionResult<Clipboard> {
    let root = Compound::from_bytes(nbt_bytes)
        .map_err(|e| RegionEditError::Schematic(format!("Invalid schematic NBT: {e}")))?;

    // Sponge v3 wraps everything inside a top-level "Schematic" compound.
    let body = if let Some(inner) = root.get("Schematic").and_then(Nbt::as_compound) {
        inner
    } else {
        &root
    };

    let width = body
        .get("Width")
        .and_then(Nbt::as_i64)
        .and_then(|v| i32::try_from(v).ok())
        .filter(|&v| v > 0)
        .ok_or_else(|| RegionEditError::Schematic("Missing or invalid 'Width'.".to_owned()))?;
    let height = body
        .get("Height")
        .and_then(Nbt::as_i64)
        .and_then(|v| i32::try_from(v).ok())
        .filter(|&v| v > 0)
        .ok_or_else(|| RegionEditError::Schematic("Missing or invalid 'Height'.".to_owned()))?;
    let length = body
        .get("Length")
        .and_then(Nbt::as_i64)
        .and_then(|v| i32::try_from(v).ok())
        .filter(|&v| v > 0)
        .ok_or_else(|| RegionEditError::Schematic("Missing or invalid 'Length'.".to_owned()))?;

    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|v| v.checked_mul(length as usize))
        .ok_or_else(|| RegionEditError::Schematic("Schematic dimensions overflow.".to_owned()))?;
    if expected > MAX_SCHEMATIC_VOLUME {
        return Err(RegionEditError::Schematic(format!(
            "Schematic volume {expected} exceeds maximum allowed {MAX_SCHEMATIC_VOLUME}."
        )));
    }

    // Sponge v3 stores palette + data under `Blocks`, v2 puts them at top-level.
    let (palette_compound, data_bytes) =
        if let Some(blocks_compound) = body.get("Blocks").and_then(Nbt::as_compound) {
            let pal = blocks_compound
                .get("Palette")
                .and_then(Nbt::as_compound)
                .ok_or_else(|| RegionEditError::Schematic("Missing 'Blocks.Palette'.".to_owned()))?;
            let raw = match blocks_compound.get("Data") {
                Some(Nbt::ByteArray(b)) => b.as_slice(),
                _ => {
                    return Err(RegionEditError::Schematic(
                        "Missing 'Blocks.Data' byte array.".to_owned(),
                    ));
                }
            };
            (pal, raw)
        } else {
            let pal = body
                .get("Palette")
                .and_then(Nbt::as_compound)
                .ok_or_else(|| RegionEditError::Schematic("Missing 'Palette'.".to_owned()))?;
            let raw = match body.get("BlockData") {
                Some(Nbt::ByteArray(b)) => b.as_slice(),
                _ => {
                    return Err(RegionEditError::Schematic(
                        "Missing 'BlockData' byte array.".to_owned(),
                    ));
                }
            };
            (pal, raw)
        };

    // Build compact palette remapping any sparse IDs.
    let mut id_to_state: HashMap<u32, String> = HashMap::new();
    let mut max_id = 0u32;
    for (state, val) in palette_compound.iter() {
        let id = val
            .as_i64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| RegionEditError::Schematic(format!("Invalid palette ID for '{state}'.")))?;
        if id > MAX_PALETTE_ID {
            return Err(RegionEditError::Schematic(format!(
                "Palette ID {id} for '{state}' exceeds maximum allowed {MAX_PALETTE_ID}."
            )));
        }
        id_to_state.insert(id, state.to_owned());
        max_id = max_id.max(id);
    }

    let mut palette = vec!["minecraft:air".to_owned(); (max_id as usize) + 1];
    for (id, state) in id_to_state {
        if let Some(slot) = palette.get_mut(id as usize) {
            *slot = state;
        }
    }

    let blocks = decode_varints_i8(data_bytes, expected)?;
    if blocks.len() != expected {
        return Err(RegionEditError::Schematic(format!(
            "BlockData count mismatch: expected {expected}, got {}.",
            blocks.len()
        )));
    }

    let offset = body
        .get("Metadata")
        .and_then(Nbt::as_compound)
        .and_then(|m| {
            let ox = m.get("WEOffsetX").and_then(Nbt::as_i64)? as i32;
            let oy = m.get("WEOffsetY").and_then(Nbt::as_i64)? as i32;
            let oz = m.get("WEOffsetZ").and_then(Nbt::as_i64)? as i32;
            Some(Vec3i::new(ox, oy, oz))
        })
        .unwrap_or_else(|| {
            match body.get("Offset") {
                Some(Nbt::IntArray(arr)) if arr.len() == 3 => {
                    Vec3i::new(arr[0], arr[1], arr[2])
                }
                _ => Vec3i::new(0, 0, 0),
            }
        });

    Ok(Clipboard {
        width,
        height,
        length,
        offset,
        palette,
        blocks,
    })
}

/// Saves a [`Clipboard`] as a gzipped Sponge `.schem` file in `dir`.
pub fn save_schematic(dir: &Path, name: &str, cb: &Clipboard) -> RegionResult<PathBuf> {
    fs::create_dir_all(dir)?;
    let path = schematic_path(dir, name)?;
    let nbt_bytes = encode_sponge_v2_nbt(cb)?;
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&nbt_bytes)?;
    let gz = encoder.finish()?;
    fs::write(&path, gz)?;
    Ok(path)
}

/// Loads a schematic (`.schem` gzipped Sponge v2/v3 NBT, or `.json` fallback) from `dir`.
pub fn load_schematic(dir: &Path, name: &str) -> RegionResult<Clipboard> {
    let clean = sanitize_schem_name(name)?;
    let schem_path = dir.join(format!("{clean}.schem"));
    if schem_path.is_file() {
        let raw = fs::read(&schem_path)?;
        let decoder = GzDecoder::new(raw.as_slice());
        let mut nbt = Vec::new();
        // Accept either gzipped or uncompressed NBT gracefully, capped against zip bombs.
        match decoder.take(MAX_SCHEMATIC_NBT_BYTES + 1).read_to_end(&mut nbt) {
            Ok(_) => {
                if nbt.len() as u64 > MAX_SCHEMATIC_NBT_BYTES {
                    return Err(RegionEditError::Schematic(
                        "Decompressed schematic exceeds maximum allowed size (64 MiB).".to_owned(),
                    ));
                }
                return decode_sponge_nbt(&nbt);
            }
            Err(_) => {
                if raw.len() as u64 > MAX_SCHEMATIC_NBT_BYTES {
                    return Err(RegionEditError::Schematic(
                        "Schematic exceeds maximum allowed size (64 MiB).".to_owned(),
                    ));
                }
                return decode_sponge_nbt(&raw);
            }
        }
    }

    let json_path = dir.join(format!("{clean}.json"));
    if json_path.is_file() {
        let raw = fs::read_to_string(&json_path)?;
        let cb: Clipboard = serde_json::from_str(&raw)?;
        return Ok(cb);
    }

    Err(RegionEditError::Schematic(format!(
        "Schematic '{clean}' not found in {}.",
        dir.display()
    )))
}

/// Lists saved schematic names (`.schem` and `.json`) sorted alphabetically.
pub fn list_schematics(dir: &Path) -> RegionResult<Vec<String>> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut names = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase);
        if matches!(ext.as_deref(), Some("schem" | "json"))
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        {
            names.push(stem.to_owned());
        }
    }
    names.sort();
    names.dedup();
    Ok(names)
}

/// Deletes a schematic file by name (`.schem` or `.json`).
pub fn delete_schematic(dir: &Path, name: &str) -> RegionResult<PathBuf> {
    let clean = sanitize_schem_name(name)?;
    for ext in ["schem", "json"] {
        let p = dir.join(format!("{clean}.{ext}"));
        if p.is_file() {
            fs::remove_file(&p)?;
            return Ok(p);
        }
    }
    Err(RegionEditError::Schematic(format!(
        "Schematic '{clean}' not found."
    )))
}

fn encode_varint_i8(mut value: u32, out: &mut Vec<i8>) {
    loop {
        let mut byte = (value & 0x7F) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        out.push(byte.cast_signed());
        if value == 0 {
            break;
        }
    }
}

fn decode_varints_i8(bytes: &[i8], expected_hint: usize) -> RegionResult<Vec<u32>> {
    let mut out = Vec::with_capacity(expected_hint);
    let mut idx = 0usize;
    while idx < bytes.len() {
        let mut value = 0u32;
        let mut shift = 0u32;
        loop {
            let Some(raw) = bytes.get(idx) else {
                return Err(RegionEditError::Schematic(
                    "Truncated varint in BlockData.".to_owned(),
                ));
            };
            idx += 1;
            let b = raw.cast_unsigned();
            value |= u32::from(b & 0x7F) << shift;
            if (b & 0x80) == 0 {
                break;
            }
            shift += 7;
            if shift > 28 {
                return Err(RegionEditError::Schematic(
                    "Varint overflow in BlockData.".to_owned(),
                ));
            }
        }
        out.push(value);
    }
    Ok(out)
}
