//! Server list favicon (`icons/*.png`) validator and zero-allocation pre-encoded cache.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use soulshale_plugin::Text;

/// Exact 8-byte PNG file signature.
pub const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// Required Minecraft server list icon width & height in pixels.
pub const REQUIRED_ICON_DIM: u32 = 64;

/// Maximum PNG file size accepted for a 64x64 favicon (2 MiB safety guard).
const MAX_PNG_BYTES: usize = 2 * 1024 * 1024;

/// Validation error for a candidate PNG icon file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PngError {
    TooShort(usize),
    TooLarge(usize),
    InvalidSignature,
    InvalidIhdr,
    WrongDimensions { width: u32, height: u32 },
}

impl std::fmt::Display for PngError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooShort(n) => write!(f, "file too short ({n} bytes) to be a valid PNG"),
            Self::TooLarge(n) => write!(f, "file too large ({n} bytes; max {MAX_PNG_BYTES})"),
            Self::InvalidSignature => f.write_str("invalid PNG signature"),
            Self::InvalidIhdr => f.write_str("missing or malformed IHDR chunk"),
            Self::WrongDimensions { width, height } => write!(
                f,
                "invalid PNG dimensions {width}x{height} (Minecraft requires {REQUIRED_ICON_DIM}x{REQUIRED_ICON_DIM})"
            ),
        }
    }
}

impl std::error::Error for PngError {}

/// Validates a PNG byte slice for signature, IHDR header, and exact 64x64 pixel dimensions.
pub fn validate_png_64x64(bytes: &[u8]) -> Result<(u32, u32), PngError> {
    if bytes.len() < 33 {
        return Err(PngError::TooShort(bytes.len()));
    }
    if bytes.len() > MAX_PNG_BYTES {
        return Err(PngError::TooLarge(bytes.len()));
    }
    if bytes.get(0..8) != Some(&PNG_SIGNATURE[..]) {
        return Err(PngError::InvalidSignature);
    }
    let ihdr_len = bytes
        .get(8..12)
        .and_then(|s| <[u8; 4]>::try_from(s).ok())
        .map(u32::from_be_bytes);
    let ihdr_type = bytes.get(12..16);
    if ihdr_len != Some(13) || ihdr_type != Some(b"IHDR") {
        return Err(PngError::InvalidIhdr);
    }
    let width = bytes
        .get(16..20)
        .and_then(|s| <[u8; 4]>::try_from(s).ok())
        .map(u32::from_be_bytes)
        .ok_or(PngError::InvalidIhdr)?;
    let height = bytes
        .get(20..24)
        .and_then(|s| <[u8; 4]>::try_from(s).ok())
        .map(u32::from_be_bytes)
        .ok_or(PngError::InvalidIhdr)?;

    if width != REQUIRED_ICON_DIM || height != REQUIRED_ICON_DIM {
        return Err(PngError::WrongDimensions { width, height });
    }
    Ok((width, height))
}

/// Validates PNG bytes and encodes them into a Minecraft `data:image/png;base64,...` favicon [`Text`].
pub fn encode_favicon_png(bytes: &[u8]) -> Result<Text, PngError> {
    validate_png_64x64(bytes)?;
    let mut url = String::with_capacity("data:image/png;base64,".len() + (bytes.len() * 4) / 3 + 4);
    url.push_str("data:image/png;base64,");
    STANDARD.encode_string(bytes, &mut url);
    Ok(Text::plain(url))
}

/// Pre-encoded server list icon cache.
///
/// Every entry is stored as a ready-to-pass [`Text`] so hot ping lookups perform zero allocations.
#[derive(Clone, Debug, Default)]
pub struct IconCache {
    /// Ordered list of `(stem, pre_encoded_favicon)`.
    icons: Vec<(String, Text)>,
    /// Case-sensitive stem -> index into `icons`.
    by_exact: HashMap<String, usize>,
    /// Lowercase stem -> index into `icons`.
    by_lower: HashMap<String, usize>,
    /// Non-fatal warnings collected while loading `icons/*.png`.
    pub warnings: Vec<String>,
}

impl IconCache {
    /// Loads and validates all `*.png` files from `icons_dir`.
    #[must_use]
    pub fn load_from_dir(icons_dir: &Path) -> Self {
        let mut cache = Self::default();
        let Ok(entries) = fs::read_dir(icons_dir) else {
            return cache;
        };

        let mut paths = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let is_png = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("png"));
            if is_png {
                paths.push(path);
            }
        }
        paths.sort();

        for path in paths {
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let bytes = match fs::read(&path) {
                Ok(b) => b,
                Err(err) => {
                    cache
                        .warnings
                        .push(format!("failed to read icon '{}': {err}", path.display()));
                    continue;
                }
            };
            match encode_favicon_png(&bytes) {
                Ok(encoded) => {
                    let idx = cache.icons.len();
                    let name = stem.to_owned();
                    let lower = name.to_ascii_lowercase();
                    cache.by_exact.insert(name.clone(), idx);
                    cache.by_lower.entry(lower).or_insert(idx);
                    cache.icons.push((name, encoded));
                }
                Err(err) => {
                    cache
                        .warnings
                        .push(format!("skipped icon '{}': {err}", path.display()));
                }
            }
        }
        cache
    }

    /// Number of valid pre-encoded 64x64 icons loaded.
    #[must_use]
    pub fn len(&self) -> usize {
        self.icons.len()
    }

    /// Returns `true` when no valid icons are loaded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.icons.is_empty()
    }

    /// Returns the index of a named icon (exact match first, then case-insensitive; strips `.png`).
    #[must_use]
    pub fn index_of(&self, name: &str) -> Option<usize> {
        let trimmed = name.trim();
        let stem = trimmed
            .strip_suffix(".png")
            .or_else(|| trimmed.strip_suffix(".PNG"))
            .unwrap_or(trimmed);
        self.by_exact
            .get(stem)
            .copied()
            .or_else(|| self.by_lower.get(&stem.to_ascii_lowercase()).copied())
    }

    /// Returns a pre-encoded favicon by index (zero allocation).
    #[inline]
    #[must_use]
    pub fn get_by_index(&self, idx: usize) -> Option<&Text> {
        self.icons.get(idx).map(|(_, text)| text)
    }

    /// Picks a pre-encoded favicon uniformly at random using `rng_u64` (zero allocation).
    #[inline]
    #[must_use]
    pub fn pick_random(&self, rng_u64: u64) -> Option<&Text> {
        if self.icons.is_empty() {
            return None;
        }
        let idx = (rng_u64 as usize) % self.icons.len();
        self.get_by_index(idx)
    }
}

/// Pre-resolved icon selection attached to a compiled MOTD entry for zero-allocation hot pings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompiledIcon {
    /// Leave server default favicon untouched.
    None,
    /// Pick a random icon from `IconCache` on each ping.
    Random,
    /// Use a specific pre-resolved index inside `IconCache`.
    Fixed(usize),
}

impl CompiledIcon {
    /// Resolves this icon selection against `cache` with zero heap allocations.
    #[inline]
    #[must_use]
    pub fn resolve(self, cache: &IconCache, rng_u64: u64) -> Option<&Text> {
        match self {
            Self::None => None,
            Self::Random => cache.pick_random(rng_u64),
            Self::Fixed(idx) => cache.get_by_index(idx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(45);
        bytes.extend_from_slice(&PNG_SIGNATURE);
        bytes.extend_from_slice(&13u32.to_be_bytes());
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0]); // bit depth, RGBA, compression, filter, interlace
        bytes.extend_from_slice(&0u32.to_be_bytes()); // dummy CRC
        bytes.extend_from_slice(&0u32.to_be_bytes());
        bytes.extend_from_slice(b"IEND");
        bytes.extend_from_slice(&0u32.to_be_bytes());
        bytes
    }

    #[test]
    fn validates_64x64_and_rejects_bad_pngs() {
        let good = synthetic_png(64, 64);
        assert_eq!(validate_png_64x64(&good), Ok((64, 64)));
        let encoded = encode_favicon_png(&good).expect("encodes valid png");
        assert!(encoded.as_str().starts_with("data:image/png;base64,iVBORw0KGgo"));

        let wrong_dim = synthetic_png(32, 64);
        assert_eq!(
            validate_png_64x64(&wrong_dim),
            Err(PngError::WrongDimensions {
                width: 32,
                height: 64
            })
        );

        let too_short = vec![0x89, b'P', b'N', b'G'];
        assert_eq!(validate_png_64x64(&too_short), Err(PngError::TooShort(4)));

        let mut bad_sig = synthetic_png(64, 64);
        bad_sig[0] = 0x00;
        assert_eq!(validate_png_64x64(&bad_sig), Err(PngError::InvalidSignature));

        let mut bad_ihdr = synthetic_png(64, 64);
        bad_ihdr[12] = b'X';
        assert_eq!(validate_png_64x64(&bad_ihdr), Err(PngError::InvalidIhdr));
    }

    #[test]
    fn loads_valid_and_warns_on_invalid_icons_in_temp_dir() {
        let tmp = std::env::temp_dir().join(format!(
            "motdping_icons_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).expect("create tmp dir");
        fs::write(tmp.join("logo.png"), synthetic_png(64, 64)).expect("write logo");
        fs::write(tmp.join("bad.png"), synthetic_png(128, 128)).expect("write bad");
        fs::write(tmp.join("notes.txt"), b"ignore me").expect("write txt");

        let cache = IconCache::load_from_dir(&tmp);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.warnings.len(), 1);
        assert_eq!(cache.index_of("logo"), Some(0));
        assert_eq!(cache.index_of("LOGO.png"), Some(0));
        assert_eq!(cache.index_of("missing"), None);
        assert!(cache.pick_random(0).is_some());

        let _ = fs::remove_dir_all(&tmp);
    }
}
