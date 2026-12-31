//! Recursive `songs/**/*.nbs` scanner and lightweight Note Block Studio header parser.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Maximum bytes read from a single `.nbs` file header during scanning.
const MAX_HEADER_BYTES: u64 = 128 * 1024;
/// Maximum byte length allowed for any single header string field.
const MAX_HEADER_STRING_BYTES: usize = 64 * 1024;
/// Maximum directory recursion depth when scanning `songs/`.
const MAX_SCAN_DEPTH: usize = 8;

/// Metadata for a discovered `.nbs` song file.
#[derive(Clone, Debug, PartialEq)]
pub struct SongEntry {
    /// 1-based numeric index assigned after deterministic sorting.
    pub index: usize,
    /// Stable relative key (POSIX-style relative path without `.nbs` extension).
    pub key: String,
    /// Absolute or resolved filesystem path to the `.nbs` file.
    pub path: PathBuf,
    /// Display title (falls back to file stem when NBS header title is blank).
    pub title: String,
    /// Song author from NBS header (if non-empty).
    pub author: Option<String>,
    /// Original author from NBS header (if non-empty).
    pub original_author: Option<String>,
    /// Description from NBS header (if non-empty).
    pub description: Option<String>,
    /// Song length in NBS ticks.
    pub length_ticks: u16,
    /// Song tempo in ticks per second (`raw_tempo / 100.0`).
    pub tempo_tps: f32,
}

impl SongEntry {
    /// Approximate song duration in whole seconds.
    #[must_use]
    pub fn duration_secs(&self) -> u32 {
        if self.tempo_tps <= 0.0 {
            return 0;
        }
        (f32::from(self.length_ticks) / self.tempo_tps).round() as u32
    }

    /// Formats duration as `MM:SS`.
    #[must_use]
    pub fn duration_display(&self) -> String {
        let secs = self.duration_secs();
        format!("{:02}:{:02}", secs / 60, secs % 60)
    }
}

/// Recursively scans `songs_dir` for `*.nbs` files, sorted lexicographically by key.
#[must_use]
pub fn scan_songs(songs_dir: &Path) -> Vec<SongEntry> {
    if !songs_dir.is_dir() {
        return Vec::new();
    }
    let Ok(canon_root) = fs::canonicalize(songs_dir) else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    collect_nbs_files(songs_dir, &canon_root, 0, &mut paths);
    paths.sort_by(|a, b| {
        let ka = song_key(songs_dir, a).to_ascii_lowercase();
        let kb = song_key(songs_dir, b).to_ascii_lowercase();
        ka.cmp(&kb)
    });

    paths
        .into_iter()
        .enumerate()
        .map(|(i, path)| {
            let key = song_key(songs_dir, &path);
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Unknown")
                .to_owned();
            let header = read_nbs_header_bounded(&path)
                .and_then(|bytes| parse_nbs_header(&bytes));
            match header {
                Some(h) => SongEntry {
                    index: i + 1,
                    key,
                    path,
                    title: if h.title.trim().is_empty() {
                        stem
                    } else {
                        h.title.trim().to_owned()
                    },
                    author: non_empty(h.author),
                    original_author: non_empty(h.original_author),
                    description: non_empty(h.description),
                    length_ticks: h.length_ticks,
                    tempo_tps: f32::from(h.raw_tempo) / 100.0,
                },
                None => SongEntry {
                    index: i + 1,
                    key,
                    path,
                    title: stem,
                    author: None,
                    original_author: None,
                    description: None,
                    length_ticks: 0,
                    tempo_tps: 0.0,
                },
            }
        })
        .collect()
}

/// Finds a song by 1-based index, exact key, exact title, or case-insensitive prefix/substring.
#[must_use]
pub fn find_song<'a>(songs: &'a [SongEntry], query: &str) -> Option<&'a SongEntry> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    if let Ok(idx) = q.parse::<usize>()
        && let Some(song) = songs.iter().find(|s| s.index == idx)
    {
        return Some(song);
    }
    let q_low = q.to_ascii_lowercase();
    if let Some(song) = songs
        .iter()
        .find(|s| s.key.eq_ignore_ascii_case(q) || s.title.eq_ignore_ascii_case(q))
    {
        return Some(song);
    }
    if let Some(song) = songs.iter().find(|s| {
        s.key.to_ascii_lowercase().starts_with(&q_low)
            || s.title.to_ascii_lowercase().starts_with(&q_low)
    }) {
        return Some(song);
    }
    songs.iter().find(|s| {
        s.key.to_ascii_lowercase().contains(&q_low)
            || s.title.to_ascii_lowercase().contains(&q_low)
    })
}

/// Subset of the NBS binary header (supports classic v0 and OpenNBS v1–v5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NbsHeader {
    /// NBS format version (`0` for classic, `1..=5` for OpenNBS).
    pub version: u8,
    /// Total song length in ticks.
    pub length_ticks: u16,
    /// Song height (layer count).
    pub height: u16,
    /// Song title.
    pub title: String,
    /// Song author.
    pub author: String,
    /// Original author.
    pub original_author: String,
    /// Description.
    pub description: String,
    /// Tempo multiplied by 100 (e.g. `1000` = `10.0` ticks/sec).
    pub raw_tempo: u16,
}

/// Parses an NBS file header from raw bytes.
#[must_use]
pub fn parse_nbs_header(bytes: &[u8]) -> Option<NbsHeader> {
    let mut cur = Cursor::new(bytes);
    let first_u16 = cur.read_u16_le()?;
    let (version, length_ticks) = if first_u16 == 0 {
        // OpenNBS format: 2 zero bytes, u8 version, u8 vanilla_instrument_count, u16 song_length (v3+)
        let ver = cur.read_u8()?;
        let _vanilla_instruments = cur.read_u8()?;
        let len = if ver >= 3 { cur.read_u16_le()? } else { 0 };
        (ver, len)
    } else {
        // Classic NBS v0
        (0, first_u16)
    };
    let height = cur.read_u16_le()?;
    let title = cur.read_nbs_string()?;
    let author = cur.read_nbs_string()?;
    let original_author = cur.read_nbs_string()?;
    let description = cur.read_nbs_string()?;
    let raw_tempo = cur.read_u16_le()?;
    Some(NbsHeader {
        version,
        length_ticks,
        height,
        title,
        author,
        original_author,
        description,
        raw_tempo,
    })
}

fn read_nbs_header_bounded(path: &Path) -> Option<Vec<u8>> {
    let file = File::open(path).ok()?;
    let mut buf = Vec::with_capacity(1024);
    file.take(MAX_HEADER_BYTES).read_to_end(&mut buf).ok()?;
    Some(buf)
}

fn collect_nbs_files(dir: &Path, canon_root: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > MAX_SCAN_DEPTH {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            collect_nbs_files(&path, canon_root, depth + 1, out);
        } else if meta.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("nbs"))
            && let Ok(canon) = fs::canonicalize(&path)
            && canon.starts_with(canon_root)
        {
            out.push(path);
        }
    }
}

fn song_key(root: &Path, file: &Path) -> String {
    let rel = file.strip_prefix(root).unwrap_or(file);
    let without_ext = rel.with_extension("");
    without_ext
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect::<Vec<_>>()
        .join("/")
}

fn non_empty(s: String) -> Option<String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn read_u8(&mut self) -> Option<u8> {
        let b = *self.bytes.get(self.pos)?;
        self.pos += 1;
        Some(b)
    }

    fn read_u16_le(&mut self) -> Option<u16> {
        let end = self.pos.checked_add(2)?;
        let slice = self.bytes.get(self.pos..end)?;
        self.pos = end;
        Some(u16::from_le_bytes([slice[0], slice[1]]))
    }

    fn read_u32_le(&mut self) -> Option<u32> {
        let end = self.pos.checked_add(4)?;
        let slice = self.bytes.get(self.pos..end)?;
        self.pos = end;
        Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
    }

    fn read_nbs_string(&mut self) -> Option<String> {
        let len = usize::try_from(self.read_u32_le()?).ok()?;
        if len > MAX_HEADER_STRING_BYTES {
            return None;
        }
        let end = self.pos.checked_add(len)?;
        let slice = self.bytes.get(self.pos..end)?;
        self.pos = end;
        Some(String::from_utf8_lossy(slice).into_owned())
    }
}
