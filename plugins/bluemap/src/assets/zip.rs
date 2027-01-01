//! Pure-Rust ZIP/JAR central-directory reader for resource packs and local Minecraft client JARs.
//!
//! Adapted from `nieko/src/zip_util.rs` with an O(1) path lookup map and strict decompression caps.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read};
use std::path::Path;

use flate2::read::DeflateDecoder;

const SIG_LOCAL_FILE: u32 = 0x0403_4B50;
const SIG_CENTRAL_DIR: u32 = 0x0201_4B50;
const SIG_EOCD: u32 = 0x0605_4B50;

const METHOD_STORED: u16 = 0;
const METHOD_DEFLATE: u16 = 8;
/// Hard per-entry decompression cap (64 MiB) to guard against zip bombs.
const MAX_ENTRY_UNCOMPRESSED: u64 = 64 * 1024 * 1024;
/// Hard central-directory entry count cap.
const MAX_ZIP_ENTRIES: usize = 65_535;

/// Metadata for a single entry inside a ZIP/JAR central directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZipEntry {
    /// Entry path normalized with `/` separators.
    pub name: String,
    /// Compression method (`0` = stored, `8` = deflate).
    pub method: u16,
    /// Compressed payload byte length.
    pub compressed_size: u64,
    /// Uncompressed payload byte length.
    pub uncompressed_size: u64,
    /// Offset of the local file header from byte 0.
    pub local_header_offset: u64,
}

/// Indexed ZIP/JAR archive supporting O(1) entry lookup and bounded decompression.
#[derive(Debug)]
pub struct ZipArchive {
    entries: Vec<ZipEntry>,
    index: HashMap<String, usize>,
    raw_bytes: Vec<u8>,
}

impl ZipArchive {
    /// Reads and indexes a ZIP/JAR archive from disk.
    pub fn open(path: &Path) -> io::Result<Self> {
        let raw_bytes = fs::read(path)?;
        Self::from_bytes(raw_bytes)
    }

    /// Indexes a ZIP/JAR archive from an owned byte buffer.
    pub fn from_bytes(raw_bytes: Vec<u8>) -> io::Result<Self> {
        let eocd_off = find_eocd(&raw_bytes)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "ZIP EOCD not found"))?;
        let entry_count = (read_u16(&raw_bytes, eocd_off + 10)? as usize).min(MAX_ZIP_ENTRIES);
        let cd_size = read_u32(&raw_bytes, eocd_off + 12)? as usize;
        let cd_off = read_u32(&raw_bytes, eocd_off + 16)? as usize;
        let cd_end = cd_off
            .checked_add(cd_size)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "ZIP central dir overflow"))?;
        if cd_end > raw_bytes.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ZIP central directory truncated",
            ));
        }

        let mut entries = Vec::with_capacity(entry_count);
        let mut index = HashMap::with_capacity(entry_count);
        let mut cursor = cd_off;
        for _ in 0..entry_count {
            if cursor + 46 > raw_bytes.len() {
                break;
            }
            if read_u32(&raw_bytes, cursor)? != SIG_CENTRAL_DIR {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid ZIP central directory signature",
                ));
            }
            let method = read_u16(&raw_bytes, cursor + 10)?;
            let compressed_size = u64::from(read_u32(&raw_bytes, cursor + 20)?);
            let uncompressed_size = u64::from(read_u32(&raw_bytes, cursor + 24)?);
            let name_len = read_u16(&raw_bytes, cursor + 28)? as usize;
            let extra_len = read_u16(&raw_bytes, cursor + 30)? as usize;
            let comment_len = read_u16(&raw_bytes, cursor + 32)? as usize;
            let local_header_offset = u64::from(read_u32(&raw_bytes, cursor + 42)?);

            let name_start = cursor + 46;
            let name_end = name_start + name_len;
            if name_end > raw_bytes.len() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ZIP entry name truncated",
                ));
            }
            let name = String::from_utf8_lossy(&raw_bytes[name_start..name_end]).replace('\\', "/");
            if !name.ends_with('/') {
                index.insert(name.clone(), entries.len());
            }
            entries.push(ZipEntry {
                name,
                method,
                compressed_size,
                uncompressed_size,
                local_header_offset,
            });
            cursor = name_end + extra_len + comment_len;
        }

        Ok(Self {
            entries,
            index,
            raw_bytes,
        })
    }

    /// Number of indexed file entries (excluding directory markers).
    #[must_use]
    pub fn file_count(&self) -> usize {
        self.index.len()
    }

    /// Iterates non-directory entry names.
    pub fn file_names(&self) -> impl Iterator<Item = &str> {
        self.index.keys().map(String::as_str)
    }

    /// Returns `true` if `path` exists as a file entry.
    #[must_use]
    pub fn contains(&self, path: &str) -> bool {
        self.index.contains_key(path)
    }

    /// Reads and decompresses a file entry by normalized path.
    pub fn read_by_name(&self, path: &str) -> io::Result<Option<Vec<u8>>> {
        let Some(&idx) = self.index.get(path) else {
            return Ok(None);
        };
        self.read_entry(&self.entries[idx]).map(Some)
    }

    /// Reads and decompresses a single entry by reference.
    pub fn read_entry(&self, entry: &ZipEntry) -> io::Result<Vec<u8>> {
        let off = entry.local_header_offset as usize;
        if off + 30 > self.raw_bytes.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ZIP local header out of bounds",
            ));
        }
        if read_u32(&self.raw_bytes, off)? != SIG_LOCAL_FILE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid ZIP local file header signature",
            ));
        }
        let name_len = read_u16(&self.raw_bytes, off + 26)? as usize;
        let extra_len = read_u16(&self.raw_bytes, off + 28)? as usize;
        let data_start = off + 30 + name_len + extra_len;
        let data_end = data_start
            .checked_add(entry.compressed_size as usize)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "ZIP entry overflow"))?;
        if data_end > self.raw_bytes.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ZIP entry payload truncated",
            ));
        }
        let payload = &self.raw_bytes[data_start..data_end];
        match entry.method {
            METHOD_STORED => {
                if payload.len() as u64 > MAX_ENTRY_UNCOMPRESSED {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "ZIP entry exceeds max size",
                    ));
                }
                Ok(payload.to_vec())
            }
            METHOD_DEFLATE => {
                let decoder = DeflateDecoder::new(payload);
                let mut bounded = decoder.take(MAX_ENTRY_UNCOMPRESSED + 1);
                let cap = entry
                    .uncompressed_size
                    .min(MAX_ENTRY_UNCOMPRESSED)
                    .min(1024 * 1024) as usize;
                let mut out = Vec::with_capacity(cap);
                bounded.read_to_end(&mut out)?;
                if out.len() as u64 > MAX_ENTRY_UNCOMPRESSED {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "ZIP entry decompression exceeded safety cap",
                    ));
                }
                Ok(out)
            }
            other => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("unsupported ZIP method {other}"),
            )),
        }
    }
}

fn find_eocd(data: &[u8]) -> Option<usize> {
    if data.len() < 22 {
        return None;
    }
    let min_off = data.len().saturating_sub(22 + 65_535);
    let mut off = data.len() - 22;
    loop {
        if data[off..off + 4] == SIG_EOCD.to_le_bytes() {
            return Some(off);
        }
        if off <= min_off {
            return None;
        }
        off -= 1;
    }
}

#[inline]
fn read_u16(data: &[u8], off: usize) -> io::Result<u16> {
    let slice = data
        .get(off..off + 2)
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "truncated u16"))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

#[inline]
fn read_u32(data: &[u8], off: usize) -> io::Result<u32> {
    let slice = data
        .get(off..off + 4)
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "truncated u32"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}
