//! Compact, deduplicated, region-blob (`8×8` chunks/row) SQLite WAL storage for BlueMap terrain.
//!
//! Each `region_tiles` row bundles up to `64` chunks (`8×8` chunk region = `128×128` blocks) into
//! a single DEFLATE-compressed blob with a 64-bit presence bitmask and FNV-1a region hash:
//! - `64×` fewer SQLite rows & B-tree index entries (`100,000` chunks ≈ only `1,562` rows!).
//! - Better cross-chunk DEFLATE dictionary compression across adjacent terrain/biomes.
//! - Zero-write skip when a re-rendered chunk matches its stored `1,280`-byte compact slice.
//! - Seamless one-time migration from legacy per-chunk `tiles` rows on database open.
//!
//! Per-chunk compact slice (`1,280` bytes uncompressed):
//! - `256 × i16 LE` surface heights (`512` bytes)
//! - `256 × [R, G, B]` shaded top surface colors (`768` bytes)

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::tiles::{TILE_PIXELS, TerrainTile};

const CODEC_RAW: i64 = 0;
const CODEC_DEFLATE: i64 = 1;
/// Compact per-chunk uncompressed payload size (`256*2 + 256*3 = 1,280` bytes).
pub const COMPACT_TILE_LEN: usize = TILE_PIXELS * 2 + TILE_PIXELS * 3;
/// Region side length in chunks (`8×8 = 64` chunks per SQLite row).
pub const REGION_SIDE: i32 = 8;

/// Maps a chunk coordinate `(cx, cz)` to `(rx, rz, bit_index)` inside an `8×8` region.
#[inline]
#[must_use]
pub const fn chunk_to_region(cx: i32, cz: i32) -> (i32, i32, usize) {
    let rx = cx.div_euclid(REGION_SIDE);
    let rz = cz.div_euclid(REGION_SIDE);
    let lx = cx.rem_euclid(REGION_SIDE) as usize;
    let lz = cz.rem_euclid(REGION_SIDE) as usize;
    (rx, rz, lz * (REGION_SIDE as usize) + lx)
}

#[inline]
const fn region_bit_to_chunk(rx: i32, rz: i32, bit: usize) -> (i32, i32) {
    let lx = (bit % (REGION_SIDE as usize)) as i32;
    let lz = (bit / (REGION_SIDE as usize)) as i32;
    (rx * REGION_SIDE + lx, rz * REGION_SIDE + lz)
}

/// Snapshot of persistent tile storage metrics exposed via `/bluemap storage` and `/api/storage`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TileStorageStats {
    pub storage_mode: String,
    pub db_filename: String,
    pub db_tiles: u64,
    pub region_rows: u64,
    pub db_bytes: u64,
    pub wal_bytes: u64,
    pub raw_bytes: u64,
    pub stored_bytes: u64,
    pub compression_ratio: f64,
    pub db_reads: u64,
    pub db_writes: u64,
    pub skipped_writes: u64,
    pub pruned_rows: u64,
}

/// Thread-safe SQLite WAL tile store packing `8×8` chunks per DEFLATE-compressed region blob.
#[derive(Debug)]
pub struct TileStore {
    path: PathBuf,
    conn: Mutex<Connection>,
    use_compression: bool,
    db_reads: AtomicU64,
    db_writes: AtomicU64,
    skipped_writes: AtomicU64,
    pruned_rows: AtomicU64,
}

impl TileStore {
    /// Opens or creates the SQLite region-blob database and migrates any legacy `tiles` rows.
    pub fn open(path: impl AsRef<Path>, use_compression: bool) -> Result<Self, String> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        }
        let conn = Connection::open(&path).map_err(|e| format!("open {}: {e}", path.display()))?;
        init_schema(&conn).map_err(|e| format!("init schema: {e}"))?;
        let store = Self {
            path,
            conn: Mutex::new(conn),
            use_compression,
            db_reads: AtomicU64::new(0),
            db_writes: AtomicU64::new(0),
            skipped_writes: AtomicU64::new(0),
            pruned_rows: AtomicU64::new(0),
        };
        let _ = store.migrate_legacy_tiles();
        Ok(store)
    }

    /// Opens an in-memory region-blob tile store (for unit tests).
    pub fn open_in_memory(use_compression: bool) -> Result<Self, String> {
        let conn = Connection::open_in_memory().map_err(|e| format!("open mem db: {e}"))?;
        init_schema(&conn).map_err(|e| format!("init schema: {e}"))?;
        Ok(Self {
            path: PathBuf::from(":memory:"),
            conn: Mutex::new(conn),
            use_compression,
            db_reads: AtomicU64::new(0),
            db_writes: AtomicU64::new(0),
            skipped_writes: AtomicU64::new(0),
            pruned_rows: AtomicU64::new(0),
        })
    }

    /// Migrates any legacy per-chunk rows from `tiles` into `region_tiles` and drops `tiles`.
    pub fn migrate_legacy_tiles(&self) -> Result<u64, String> {
        let legacy_exists: bool = {
            let conn = self.conn.lock();
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='tiles')",
                [],
                |r| r.get(0),
            )
            .unwrap_or(false)
        };
        if !legacy_exists {
            return Ok(0);
        }

        #[allow(clippy::type_complexity)]
        let mut grouped: BTreeMap<(String, i32, i32), (u64, BTreeMap<usize, Vec<u8>>, i64)> =
            BTreeMap::new();
        let mut migrated = 0u64;
        {
            let conn = self.conn.lock();
            let mut stmt = conn
                .prepare("SELECT map_id, cx, cz, codec, payload, updated_ms FROM tiles")
                .map_err(|e| format!("scan legacy tiles: {e}"))?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i32>(1)?,
                        r.get::<_, i32>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, Vec<u8>>(4)?,
                        r.get::<_, i64>(5)?,
                    ))
                })
                .map_err(|e| format!("legacy query: {e}"))?;
            for row in rows.flatten() {
                let (map_id, cx, cz, codec, payload, updated_ms) = row;
                let Ok(raw) = decompress_payload(codec, &payload) else {
                    continue;
                };
                if raw.len() != COMPACT_TILE_LEN {
                    continue;
                }
                let (rx, rz, bit) = chunk_to_region(cx, cz);
                let entry = grouped
                    .entry((map_id.to_ascii_lowercase(), rx, rz))
                    .or_insert((0, BTreeMap::new(), 0));
                entry.0 |= 1u64 << bit;
                entry.1.insert(bit, raw);
                entry.2 = entry.2.max(updated_ms);
                migrated += 1;
            }
        }

        let conn = self.conn.lock();
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| format!("migrate tx: {e}"))?;
        for ((map_id, rx, rz), (mask, slices, updated_ms)) in grouped {
            let mut bundle = Vec::with_capacity(slices.len() * COMPACT_TILE_LEN);
            for raw in slices.into_values() {
                bundle.extend_from_slice(&raw);
            }
            let hash = fnv1a_64(&bundle) as i64;
            let (codec, payload) = compress_if_smaller(&bundle, self.use_compression);
            let _ = tx.execute(
                "INSERT OR REPLACE INTO region_tiles(map_id, rx, rz, mask, hash, codec, payload, raw_len, chunk_count, updated_ms) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                params![
                    map_id,
                    rx,
                    rz,
                    mask as i64,
                    hash,
                    codec,
                    payload,
                    bundle.len() as i64,
                    i64::from(mask.count_ones()),
                    updated_ms
                ],
            );
        }
        let _ = tx.execute_batch("DROP TABLE IF EXISTS tiles;");
        tx.commit().map_err(|e| format!("commit migrate: {e}"))?;
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;");
        Ok(migrated)
    }

    /// Writes a tile into its `8×8` region blob only if its `1,280`-byte slice changed.
    /// Returns `true` if the region was rewritten.
    pub fn put_if_changed(&self, map_id: &str, tile: &TerrainTile) -> Result<bool, String> {
        let map_key = map_id.to_ascii_lowercase();
        let raw_chunk = encode_compact(tile);
        let (rx, rz, bit) = chunk_to_region(tile.cx, tile.cz);
        let bit_mask = 1u64 << bit;

        let conn = self.conn.lock();
        let existing: Option<(i64, i64, Vec<u8>)> = conn
            .query_row(
                "SELECT mask, codec, payload FROM region_tiles WHERE map_id=?1 AND rx=?2 AND rz=?3",
                params![&map_key, rx, rz],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("query region: {e}"))?;

        let (mut mask, mut bundle) = if let Some((old_mask, codec, payload)) = existing {
            let old_u64 = old_mask as u64;
            let unpacked = decompress_payload(codec, &payload)?;
            if old_u64 & bit_mask != 0 {
                let slot = slot_index(old_u64, bit);
                let off = slot * COMPACT_TILE_LEN;
                if let Some(prev_slice) = unpacked.get(off..off + COMPACT_TILE_LEN)
                    && prev_slice == raw_chunk.as_slice()
                {
                    self.skipped_writes.fetch_add(1, Ordering::Relaxed);
                    return Ok(false);
                }
            }
            (old_u64, unpacked)
        } else {
            (0u64, Vec::new())
        };

        if mask & bit_mask != 0 {
            let off = slot_index(mask, bit) * COMPACT_TILE_LEN;
            if off + COMPACT_TILE_LEN <= bundle.len() {
                bundle[off..off + COMPACT_TILE_LEN].copy_from_slice(&raw_chunk);
            } else {
                return Err("corrupt region blob offset".to_owned());
            }
        } else {
            let insert_at = slot_index(mask, bit) * COMPACT_TILE_LEN;
            let clamped_at = insert_at.min(bundle.len());
            bundle.splice(clamped_at..clamped_at, raw_chunk);
            mask |= bit_mask;
        }

        let hash = fnv1a_64(&bundle) as i64;
        let (codec, payload) = compress_if_smaller(&bundle, self.use_compression);
        conn.execute(
            "INSERT INTO region_tiles(map_id, rx, rz, mask, hash, codec, payload, raw_len, chunk_count, updated_ms) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10) \
             ON CONFLICT(map_id, rx, rz) DO UPDATE SET \
             mask=excluded.mask, hash=excluded.hash, codec=excluded.codec, \
             payload=excluded.payload, raw_len=excluded.raw_len, \
             chunk_count=excluded.chunk_count, updated_ms=excluded.updated_ms",
            params![
                &map_key,
                rx,
                rz,
                mask as i64,
                hash,
                codec,
                payload,
                bundle.len() as i64,
                i64::from(mask.count_ones()),
                tile.rendered_ms
            ],
        )
        .map_err(|e| format!("upsert region: {e}"))?;
        self.db_writes.fetch_add(1, Ordering::Relaxed);
        Ok(true)
    }

    /// Reads and decodes a single chunk from its `8×8` region blob if present.
    pub fn get(&self, map_id: &str, cx: i32, cz: i32) -> Option<TerrainTile> {
        let map_key = map_id.to_ascii_lowercase();
        let (rx, rz, bit) = chunk_to_region(cx, cz);
        let bit_mask = 1u64 << bit;

        let conn = self.conn.lock();
        let row: Option<(i64, i64, Vec<u8>, i64)> = conn
            .query_row(
                "SELECT mask, codec, payload, updated_ms FROM region_tiles WHERE map_id=?1 AND rx=?2 AND rz=?3",
                params![&map_key, rx, rz],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .ok()?;
        let (mask_i, codec, payload, updated_ms) = row?;
        let mask = mask_i as u64;
        if mask & bit_mask == 0 {
            return None;
        }
        let bundle = decompress_payload(codec, &payload).ok()?;
        let off = slot_index(mask, bit) * COMPACT_TILE_LEN;
        let slice = bundle.get(off..off + COMPACT_TILE_LEN)?;
        let tile = decode_compact(cx, cz, updated_ms, slice)?;
        self.db_reads.fetch_add(1, Ordering::Relaxed);
        Some(tile)
    }

    /// Lists stored `[cx, cz]` coordinates for `map_id` (capped to avoid oversized JSON responses).
    pub fn list_coords(&self, map_id: &str, limit: usize) -> Vec<[i32; 2]> {
        let map_key = map_id.to_ascii_lowercase();
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            "SELECT rx, rz, mask FROM region_tiles WHERE map_id=?1 ORDER BY updated_ms DESC",
        ) else {
            return Vec::new();
        };
        let Ok(iter) = stmt.query_map([&map_key], |r| {
            Ok((r.get::<_, i32>(0)?, r.get::<_, i32>(1)?, r.get::<_, i64>(2)? as u64))
        }) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (rx, rz, mask) in iter.flatten() {
            for bit in 0..64 {
                if mask & (1u64 << bit) != 0 {
                    let (cx, cz) = region_bit_to_chunk(rx, rz, bit);
                    out.push([cx, cz]);
                    if out.len() >= limit {
                        out.sort_unstable();
                        return out;
                    }
                }
            }
        }
        out.sort_unstable();
        out
    }

    /// Lists stored `[cx, cz]` coordinates intersecting chunk window `(min_cx..=max_cx, min_cz..=max_cz)`.
    pub fn list_coords_in_bounds(
        &self,
        map_id: &str,
        min_cx: i32,
        max_cx: i32,
        min_cz: i32,
        max_cz: i32,
        limit: usize,
    ) -> Vec<[i32; 2]> {
        let map_key = map_id.to_ascii_lowercase();
        let min_rx = min_cx.div_euclid(REGION_SIDE);
        let max_rx = max_cx.div_euclid(REGION_SIDE);
        let min_rz = min_cz.div_euclid(REGION_SIDE);
        let max_rz = max_cz.div_euclid(REGION_SIDE);

        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            "SELECT rx, rz, mask FROM region_tiles \
             WHERE map_id=?1 AND rx BETWEEN ?2 AND ?3 AND rz BETWEEN ?4 AND ?5 \
             ORDER BY updated_ms DESC",
        ) else {
            return Vec::new();
        };
        let Ok(iter) = stmt.query_map(
            params![&map_key, min_rx, max_rx, min_rz, max_rz],
            |r| {
                Ok((r.get::<_, i32>(0)?, r.get::<_, i32>(1)?, r.get::<_, i64>(2)? as u64))
            },
        ) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (rx, rz, mask) in iter.flatten() {
            for bit in 0..64 {
                if mask & (1u64 << bit) != 0 {
                    let (cx, cz) = region_bit_to_chunk(rx, rz, bit);
                    if cx >= min_cx && cx <= max_cx && cz >= min_cz && cz <= max_cz {
                        out.push([cx, cz]);
                        if out.len() >= limit {
                            return out;
                        }
                    }
                }
            }
        }
        out
    }

    /// Returns total chunk count stored across all region blobs for `map_id`.
    pub fn count_for_map(&self, map_id: &str) -> u64 {
        let map_key = map_id.to_ascii_lowercase();
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT COALESCE(SUM(chunk_count), 0) FROM region_tiles WHERE map_id=?1",
            [&map_key],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| n.max(0) as u64)
        .unwrap_or(0)
    }

    /// Prunes expired regions (`ttl_days > 0`) and enforces `max_per_map` chunk budget, then
    /// checkpoints WAL and runs incremental vacuum.
    pub fn prune(
        &self,
        max_per_map: usize,
        ttl_days: u32,
        now_ms: i64,
    ) -> Result<u64, String> {
        let conn = self.conn.lock();
        let mut deleted_chunks = 0u64;
        if ttl_days > 0 {
            let cutoff = now_ms.saturating_sub(i64::from(ttl_days) * 86_400_000);
            let old_chunks: i64 = conn
                .query_row(
                    "SELECT COALESCE(SUM(chunk_count), 0) FROM region_tiles WHERE updated_ms < ?1",
                    [cutoff],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            if old_chunks > 0 {
                conn.execute("DELETE FROM region_tiles WHERE updated_ms < ?1", [cutoff])
                    .map_err(|e| format!("prune ttl: {e}"))?;
                deleted_chunks = deleted_chunks.saturating_add(old_chunks as u64);
            }
        }
        if max_per_map > 0 {
            let maps: Vec<String> = {
                let mut s = conn
                    .prepare("SELECT DISTINCT map_id FROM region_tiles")
                    .map_err(|e| format!("list maps: {e}"))?;
                let rows = s
                    .query_map([], |r| r.get::<_, String>(0))
                    .map_err(|e| format!("map rows: {e}"))?;
                rows.filter_map(Result::ok).collect()
            };
            for m in maps {
                let mut total: i64 = conn
                    .query_row(
                        "SELECT COALESCE(SUM(chunk_count), 0) FROM region_tiles WHERE map_id=?1",
                        [&m],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                while total as usize > max_per_map {
                    let oldest: Option<(i32, i32, i64)> = conn
                        .query_row(
                            "SELECT rx, rz, chunk_count FROM region_tiles WHERE map_id=?1 \
                             ORDER BY updated_ms ASC LIMIT 1",
                            [&m],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()
                        .unwrap_or(None);
                    let Some((rx, rz, cc)) = oldest else { break };
                    conn.execute(
                        "DELETE FROM region_tiles WHERE map_id=?1 AND rx=?2 AND rz=?3",
                        params![&m, rx, rz],
                    )
                    .map_err(|e| format!("prune region {m}: {e}"))?;
                    total -= cc;
                    deleted_chunks = deleted_chunks.saturating_add(cc.max(0) as u64);
                }
            }
        }
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);");
        if deleted_chunks > 0 {
            let _ = conn.execute_batch("PRAGMA incremental_vacuum(128);");
            self.pruned_rows.fetch_add(deleted_chunks, Ordering::Relaxed);
        }
        Ok(deleted_chunks)
    }

    /// Removes all cached region blobs for `map_id` (or all maps when `None`) and compacts DB.
    pub fn purge(&self, map_id: Option<&str>) -> Result<u64, String> {
        let conn = self.conn.lock();
        let removed_chunks: i64 = if let Some(id) = map_id {
            let lower = id.to_ascii_lowercase();
            let c = conn
                .query_row(
                    "SELECT COALESCE(SUM(chunk_count), 0) FROM region_tiles WHERE map_id=?1",
                    [&lower],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            conn.execute("DELETE FROM region_tiles WHERE map_id=?1", [&lower])
                .map_err(|e| format!("purge {lower}: {e}"))?;
            c
        } else {
            let c = conn
                .query_row("SELECT COALESCE(SUM(chunk_count), 0) FROM region_tiles", [], |r| r.get(0))
                .unwrap_or(0);
            conn.execute("DELETE FROM region_tiles", [])
                .map_err(|e| format!("purge all: {e}"))?;
            c
        };
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;");
        self.pruned_rows
            .fetch_add(removed_chunks.max(0) as u64, Ordering::Relaxed);
        Ok(removed_chunks.max(0) as u64)
    }

    /// Runs a full `wal_checkpoint(TRUNCATE); VACUUM;` compaction pass.
    pub fn compact(&self) -> Result<(), String> {
        let conn = self.conn.lock();
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;")
            .map_err(|e| format!("compact: {e}"))
    }

    /// Runs a non-blocking WAL checkpoint (`TRUNCATE` on shutdown, `PASSIVE` during runtime).
    pub fn checkpoint(&self, truncate: bool) {
        let mode = if truncate { "TRUNCATE" } else { "PASSIVE" };
        let conn = self.conn.lock();
        let _ = conn.execute_batch(&format!("PRAGMA wal_checkpoint({mode});"));
    }

    /// Computes live storage and compression statistics (exposes basename only, never full path).
    pub fn stats(&self) -> TileStorageStats {
        let (region_rows, db_tiles, raw_bytes, stored_bytes) = {
            let conn = self.conn.lock();
            conn.query_row(
                "SELECT COUNT(*), COALESCE(SUM(chunk_count), 0), COALESCE(SUM(raw_len), 0), COALESCE(SUM(LENGTH(payload)), 0) FROM region_tiles",
                [],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?.max(0) as u64,
                        r.get::<_, i64>(1)?.max(0) as u64,
                        r.get::<_, i64>(2)?.max(0) as u64,
                        r.get::<_, i64>(3)?.max(0) as u64,
                    ))
                },
            )
            .unwrap_or((0, 0, 0, 0))
        };
        let db_bytes = fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        let wal_path = PathBuf::from(format!("{}-wal", self.path.display()));
        let wal_bytes = fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
        let compression_ratio = if stored_bytes > 0 {
            raw_bytes as f64 / stored_bytes as f64
        } else {
            0.0
        };
        let db_filename = self
            .path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("memory")
            .to_owned();
        TileStorageStats {
            storage_mode: "region-8x8".to_owned(),
            db_filename,
            db_tiles,
            region_rows,
            db_bytes,
            wal_bytes,
            raw_bytes,
            stored_bytes,
            compression_ratio,
            db_reads: self.db_reads.load(Ordering::Relaxed),
            db_writes: self.db_writes.load(Ordering::Relaxed),
            skipped_writes: self.skipped_writes.load(Ordering::Relaxed),
            pruned_rows: self.pruned_rows.load(Ordering::Relaxed),
        }
    }
}

#[inline]
fn slot_index(mask: u64, bit: usize) -> usize {
    let lower_bits = if bit == 0 { 0 } else { mask & ((1u64 << bit) - 1) };
    lower_bits.count_ones() as usize
}

fn init_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        r#"
        PRAGMA auto_vacuum = INCREMENTAL;
        PRAGMA journal_mode = WAL;
        PRAGMA journal_size_limit = 1048576;
        PRAGMA synchronous = NORMAL;
        PRAGMA busy_timeout = 5000;

        CREATE TABLE IF NOT EXISTS region_tiles (
            map_id      TEXT NOT NULL,
            rx          INTEGER NOT NULL,
            rz          INTEGER NOT NULL,
            mask        INTEGER NOT NULL,
            hash        INTEGER NOT NULL,
            codec       INTEGER NOT NULL,
            payload     BLOB NOT NULL,
            raw_len     INTEGER NOT NULL,
            chunk_count INTEGER NOT NULL,
            updated_ms  INTEGER NOT NULL,
            PRIMARY KEY (map_id, rx, rz)
        ) WITHOUT ROWID;
        CREATE INDEX IF NOT EXISTS idx_regions_map_updated ON region_tiles(map_id, updated_ms DESC);
        "#,
    )
}

/// Encodes a `16×16` tile into a compact `1,280`-byte array (`256×i16 LE` + `256×RGB`).
pub fn encode_compact(tile: &TerrainTile) -> Vec<u8> {
    let mut out = Vec::with_capacity(COMPACT_TILE_LEN);
    for i in 0..TILE_PIXELS {
        let h = tile
            .heights
            .get(i)
            .copied()
            .unwrap_or(0)
            .clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        out.extend_from_slice(&h.to_le_bytes());
    }
    for i in 0..TILE_PIXELS {
        let c = tile.rgb.get(i).copied().unwrap_or(0);
        out.push(((c >> 16) & 0xff) as u8);
        out.push(((c >> 8) & 0xff) as u8);
        out.push((c & 0xff) as u8);
    }
    out
}

/// Decodes a compact `1,280`-byte payload back into a [`TerrainTile`].
pub fn decode_compact(cx: i32, cz: i32, rendered_ms: i64, raw: &[u8]) -> Option<TerrainTile> {
    if raw.len() != COMPACT_TILE_LEN {
        return None;
    }
    let mut heights = Vec::with_capacity(TILE_PIXELS);
    for i in 0..TILE_PIXELS {
        let off = i * 2;
        heights.push(i32::from(i16::from_le_bytes([raw[off], raw[off + 1]])));
    }
    let mut rgb = Vec::with_capacity(TILE_PIXELS);
    let rgb_off = TILE_PIXELS * 2;
    for i in 0..TILE_PIXELS {
        let off = rgb_off + i * 3;
        let col = (u32::from(raw[off]) << 16)
            | (u32::from(raw[off + 1]) << 8)
            | u32::from(raw[off + 2]);
        rgb.push(col);
    }
    Some(TerrainTile {
        cx,
        cz,
        heights,
        rgb,
        rendered_ms,
    })
}

fn compress_if_smaller(raw: &[u8], use_compression: bool) -> (i64, Vec<u8>) {
    if !use_compression {
        return (CODEC_RAW, raw.to_vec());
    }
    let mut enc = DeflateEncoder::new(Vec::with_capacity(raw.len() / 2), Compression::default());
    if enc.write_all(raw).is_ok()
        && let Ok(compressed) = enc.finish()
        && compressed.len() < raw.len()
    {
        return (CODEC_DEFLATE, compressed);
    }
    (CODEC_RAW, raw.to_vec())
}

fn decompress_payload(codec: i64, payload: &[u8]) -> Result<Vec<u8>, String> {
    match codec {
        CODEC_RAW => Ok(payload.to_vec()),
        CODEC_DEFLATE => {
            let mut dec = DeflateDecoder::new(payload);
            let mut out = Vec::with_capacity(COMPACT_TILE_LEN);
            dec.read_to_end(&mut out)
                .map_err(|e| format!("inflate tile: {e}"))?;
            Ok(out)
        }
        other => Err(format!("unknown tile codec {other}")),
    }
}

/// Fast deterministic 64-bit FNV-1a hash used for content-change deduplication.
#[must_use]
pub fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}
