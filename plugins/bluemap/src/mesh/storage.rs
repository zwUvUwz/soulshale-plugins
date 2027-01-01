//! Persistent `region_meshes` (`8×8` chunks/row, DEFLATE, FNV-1a dedup, hard `max_db_mb` cap)
//! SQLite WAL store in `bluemap_meshes.db`.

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

use crate::mesh::b3m::{B3M_DEFAULT_MIN_Y, B3mMesh};
use crate::storage::{REGION_SIDE, chunk_to_region, fnv1a_64};

const CODEC_RAW: i64 = 0;
const CODEC_DEFLATE: i64 = 1;

/// Snapshot of persistent `.b3m` mesh storage exposed via `/bluemap storage` and `/api/storage`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MeshStorageStats {
    pub db_filename: String,
    pub max_db_mb: u64,
    pub mesh_chunks: u64,
    pub region_rows: u64,
    pub db_bytes: u64,
    pub wal_bytes: u64,
    pub raw_bytes: u64,
    pub stored_bytes: u64,
    pub compression_ratio: f64,
    pub db_writes: u64,
    pub skipped_writes: u64,
    pub evicted_regions: u64,
}

/// Thread-safe SQLite WAL store packing up to `64` chunk `.b3m` slices per `8×8` region row.
#[derive(Debug)]
pub struct MeshStore {
    path: PathBuf,
    conn: Mutex<Connection>,
    max_db_mb: AtomicU64,
    db_writes: AtomicU64,
    skipped_writes: AtomicU64,
    evicted_regions: AtomicU64,
}

impl MeshStore {
    /// Opens or creates `bluemap_meshes.db` with `auto_vacuum = INCREMENTAL` and `journal_size_limit`.
    pub fn open(path: impl AsRef<Path>, max_db_mb: u64) -> Result<Self, String> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        }
        let conn = Connection::open(&path).map_err(|e| format!("open {}: {e}", path.display()))?;
        init_schema(&conn).map_err(|e| format!("init mesh schema: {e}"))?;
        Ok(Self {
            path,
            conn: Mutex::new(conn),
            max_db_mb: AtomicU64::new(max_db_mb),
            db_writes: AtomicU64::new(0),
            skipped_writes: AtomicU64::new(0),
            evicted_regions: AtomicU64::new(0),
        })
    }

    /// Opens an in-memory mesh store for unit tests.
    pub fn open_in_memory(max_db_mb: u64) -> Result<Self, String> {
        let conn = Connection::open_in_memory().map_err(|e| format!("open mem mesh db: {e}"))?;
        init_schema(&conn).map_err(|e| format!("init mesh schema: {e}"))?;
        Ok(Self {
            path: PathBuf::from(":memory:"),
            conn: Mutex::new(conn),
            max_db_mb: AtomicU64::new(max_db_mb),
            db_writes: AtomicU64::new(0),
            skipped_writes: AtomicU64::new(0),
            evicted_regions: AtomicU64::new(0),
        })
    }

    /// Updates `max_db_mb` dynamically on config reload.
    pub fn set_max_db_mb(&self, max_db_mb: u64) {
        self.max_db_mb.store(max_db_mb, Ordering::Relaxed);
    }

    /// Inserts or inspired by one chunk `.b3m` slice inside its `8×8` region row, skipping write
    /// when the chunk's FNV-1a content hash matches what is already stored.
    /// Returns `true` when written.
    pub fn put_chunk_if_changed(
        &self,
        map_id: &str,
        cx: i32,
        cz: i32,
        mesh: &B3mMesh,
        updated_ms: i64,
    ) -> Result<bool, String> {
        let map_key = map_id.to_ascii_lowercase();
        let encoded = mesh.encode();
        let chunk_hash = fnv1a_64(&encoded);
        let (rx, rz, bit) = chunk_to_region(cx, cz);
        let bit_mask = 1u64 << bit;

        let conn = self.conn.lock();
        let existing: Option<(i64, i64, Vec<u8>)> = conn
            .query_row(
                "SELECT mask, codec, payload FROM region_meshes WHERE map_id=?1 AND rx=?2 AND rz=?3",
                params![&map_key, rx, rz],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("query mesh region: {e}"))?;

        let mut slices: Vec<(u64, Vec<u8>)> = Vec::new();
        let mut mask = 0u64;
        if let Some((old_mask, codec, payload)) = existing {
            mask = old_mask as u64;
            let raw = decompress_payload(codec, &payload)?;
            slices = unpack_slices(mask, &raw)?;
            if mask & bit_mask != 0 {
                let slot = slot_index(mask, bit);
                if let Some((old_hash, _)) = slices.get(slot)
                    && *old_hash == chunk_hash
                {
                    self.skipped_writes.fetch_add(1, Ordering::Relaxed);
                    return Ok(false);
                }
            }
        }

        if mask & bit_mask != 0 {
            let slot = slot_index(mask, bit);
            if slot < slices.len() {
                slices[slot] = (chunk_hash, encoded);
            }
        } else {
            let slot = slot_index(mask, bit).min(slices.len());
            slices.insert(slot, (chunk_hash, encoded));
            mask |= bit_mask;
        }

        let packed = pack_slices(&slices);
        let reg_hash = fnv1a_64(&packed) as i64;
        let (codec, payload) = compress_if_smaller(&packed);
        conn.execute(
            "INSERT INTO region_meshes(map_id, rx, rz, mask, hash, codec, payload, raw_len, chunk_count, updated_ms) \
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
                reg_hash,
                codec,
                payload,
                packed.len() as i64,
                i64::from(mask.count_ones()),
                updated_ms
            ],
        )
        .map_err(|e| format!("upsert mesh region: {e}"))?;
        self.db_writes.fetch_add(1, Ordering::Relaxed);
        Ok(true)
    }

    /// Reads and merges all chunk slices in region `(rx, rz)` into a single `.b3m` v1 byte stream
    /// plus its region ETag hash (`hex64`).
    #[must_use]
    pub fn get_region_b3m(&self, map_id: &str, rx: i32, rz: i32) -> Option<(Vec<u8>, String)> {
        let map_key = map_id.to_ascii_lowercase();
        let conn = self.conn.lock();
        let row: Option<(i64, i64, i64, Vec<u8>)> = conn
            .query_row(
                "SELECT mask, hash, codec, payload FROM region_meshes WHERE map_id=?1 AND rx=?2 AND rz=?3",
                params![&map_key, rx, rz],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .ok()?;
        let (mask_i, hash, codec, payload) = row?;
        let mask = mask_i as u64;
        if mask == 0 {
            return None;
        }
        let raw = decompress_payload(codec, &payload).ok()?;
        let slices = unpack_slices(mask, &raw).ok()?;
        let mut merged = B3mMesh::new(B3M_DEFAULT_MIN_Y);
        let mut count = 0u16;
        let mut slot = 0usize;
        for bit in 0..64 {
            if mask & (1u64 << bit) == 0 {
                continue;
            }
            if let Some((_, chunk_bytes)) = slices.get(slot)
                && let Ok(cm) = B3mMesh::decode(chunk_bytes)
            {
                let lx = (bit % (REGION_SIDE as usize)) as i32;
                let lz = (bit / (REGION_SIDE as usize)) as i32;
                merged.merge_chunk_shifted(&cm, lx, lz);
                count = count.saturating_add(1);
            }
            slot += 1;
        }
        merged.chunk_count = count;
        let etag = format!("\"{:016x}\"", hash as u64);
        Some((merged.encode(), etag))
    }

    /// Lists stored `[rx, rz, chunk_count, hash_hex]` region entries inside optional bounds.
    #[must_use]
    pub fn list_regions(
        &self,
        map_id: &str,
        bounds: Option<(i32, i32, i32, i32)>,
        limit: usize,
    ) -> Vec<(i32, i32, u32, String)> {
        let map_key = map_id.to_ascii_lowercase();
        let conn = self.conn.lock();
        let mut out = Vec::new();
        if let Some((x0, x1, z0, z1)) = bounds {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT rx, rz, chunk_count, hash FROM region_meshes \
                 WHERE map_id=?1 AND rx BETWEEN ?2 AND ?3 AND rz BETWEEN ?4 AND ?5 \
                 ORDER BY updated_ms DESC LIMIT ?6",
            ) && let Ok(iter) = stmt.query_map(
                params![&map_key, x0.min(x1), x0.max(x1), z0.min(z1), z0.max(z1), limit as i64],
                |r| {
                    Ok((
                        r.get::<_, i32>(0)?,
                        r.get::<_, i32>(1)?,
                        r.get::<_, i64>(2)? as u32,
                        format!("{:016x}", r.get::<_, i64>(3)? as u64),
                    ))
                },
            ) {
                for row in iter.flatten() {
                    out.push(row);
                }
            }
        } else if let Ok(mut stmt) = conn.prepare(
            "SELECT rx, rz, chunk_count, hash FROM region_meshes \
             WHERE map_id=?1 ORDER BY updated_ms DESC LIMIT ?2",
        ) && let Ok(iter) = stmt.query_map(params![&map_key, limit as i64], |r| {
            Ok((
                r.get::<_, i32>(0)?,
                r.get::<_, i32>(1)?,
                r.get::<_, i64>(2)? as u32,
                format!("{:016x}", r.get::<_, i64>(3)? as u64),
            ))
        }) {
            for row in iter.flatten() {
                out.push(row);
            }
        }
        out
    }

    /// Prunes expired regions (`ttl_days`) and enforces the `max_db_mb` hard disk cap by evicting
    /// oldest `region_meshes` rows, then runs `PRAGMA incremental_vacuum`.
    pub fn prune(&self, ttl_days: u32, now_ms: i64) -> Result<u64, String> {
        let mut evicted = 0u64;
        let conn = self.conn.lock();
        if ttl_days > 0 {
            let cutoff = now_ms.saturating_sub(i64::from(ttl_days) * 86_400_000);
            evicted += conn
                .execute(
                    "DELETE FROM region_meshes WHERE updated_ms < ?1",
                    params![cutoff],
                )
                .unwrap_or(0) as u64;
        }
        let max_mb = self.max_db_mb.load(Ordering::Relaxed);
        if max_mb > 0 {
            let max_bytes = max_mb.saturating_mul(1024 * 1024);
            let stored_total: u64 = conn
                .query_row(
                    "SELECT COALESCE(SUM(LENGTH(payload)), 0) FROM region_meshes",
                    [],
                    |r| r.get::<_, i64>(0).map(|v| v.max(0) as u64),
                )
                .unwrap_or(0);
            let file_bytes = fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
            let mut effective = stored_total.max(file_bytes);
            if effective > max_bytes {
                let mut stmt = conn
                    .prepare(
                        "SELECT map_id, rx, rz, LENGTH(payload) FROM region_meshes ORDER BY updated_ms ASC",
                    )
                    .map_err(|e| format!("evict scan: {e}"))?;
                let rows: Vec<(String, i32, i32, u64)> = stmt
                    .query_map([], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, i32>(1)?,
                            r.get::<_, i32>(2)?,
                            r.get::<_, i64>(3)?.max(0) as u64,
                        ))
                    })
                    .map_err(|e| format!("evict query: {e}"))?
                    .flatten()
                    .collect();
                drop(stmt);
                for (mid, rx, rz, sz) in rows {
                    if effective <= max_bytes {
                        break;
                    }
                    let _ = conn.execute(
                        "DELETE FROM region_meshes WHERE map_id=?1 AND rx=?2 AND rz=?3",
                        params![mid, rx, rz],
                    );
                    effective = effective.saturating_sub(sz);
                    evicted += 1;
                }
            }
        }
        if evicted > 0 {
            self.evicted_regions.fetch_add(evicted, Ordering::Relaxed);
            let _ = conn.execute_batch("PRAGMA incremental_vacuum; PRAGMA wal_checkpoint(TRUNCATE);");
        }
        Ok(evicted)
    }

    /// Purges stored mesh regions for `map_id` (or all maps if `None`) and compacts DB.
    pub fn purge(&self, map_id: Option<&str>) -> Result<u64, String> {
        let conn = self.conn.lock();
        let removed = match map_id {
            Some(id) => conn
                .execute(
                    "DELETE FROM region_meshes WHERE map_id=?1",
                    params![id.to_ascii_lowercase()],
                )
                .map_err(|e| format!("purge meshes: {e}"))? as u64,
            None => conn
                .execute("DELETE FROM region_meshes", [])
                .map_err(|e| format!("purge all meshes: {e}"))? as u64,
        };
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;");
        Ok(removed)
    }

    /// Checkpoints SQLite WAL (`TRUNCATE` when shutting down).
    pub fn checkpoint(&self, truncate: bool) {
        let conn = self.conn.lock();
        let sql = if truncate {
            "PRAGMA wal_checkpoint(TRUNCATE);"
        } else {
            "PRAGMA wal_checkpoint(PASSIVE);"
        };
        let _ = conn.execute_batch(sql);
    }

    /// Compacts SQLite database (`wal_checkpoint(TRUNCATE); VACUUM;`).
    pub fn compact(&self) -> Result<(), String> {
        let conn = self.conn.lock();
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;")
            .map_err(|e| format!("compact meshes: {e}"))
    }

    /// Collects current storage metrics for `/bluemap storage` and `/api/storage`.
    #[must_use]
    pub fn stats(&self) -> MeshStorageStats {
        let (mesh_chunks, region_rows, raw_bytes, stored_bytes) = {
            let conn = self.conn.lock();
            conn.query_row(
                "SELECT COALESCE(SUM(chunk_count), 0), COUNT(*), COALESCE(SUM(raw_len), 0), COALESCE(SUM(LENGTH(payload)), 0) FROM region_meshes",
                [],
                |r| {
                    Ok((
                        r.get::<_, i64>(0).unwrap_or(0).max(0) as u64,
                        r.get::<_, i64>(1).unwrap_or(0).max(0) as u64,
                        r.get::<_, i64>(2).unwrap_or(0).max(0) as u64,
                        r.get::<_, i64>(3).unwrap_or(0).max(0) as u64,
                    ))
                },
            )
            .unwrap_or((0, 0, 0, 0))
        };
        let db_bytes = fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        let wal_path = self.path.with_extension("db-wal");
        let wal_bytes = fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
        let ratio = if stored_bytes > 0 {
            raw_bytes as f64 / stored_bytes as f64
        } else {
            1.0
        };
        MeshStorageStats {
            db_filename: self
                .path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("bluemap_meshes.db")
                .to_owned(),
            max_db_mb: self.max_db_mb.load(Ordering::Relaxed),
            mesh_chunks,
            region_rows,
            db_bytes,
            wal_bytes,
            raw_bytes,
            stored_bytes,
            compression_ratio: (ratio * 100.0).round() / 100.0,
            db_writes: self.db_writes.load(Ordering::Relaxed),
            skipped_writes: self.skipped_writes.load(Ordering::Relaxed),
            evicted_regions: self.evicted_regions.load(Ordering::Relaxed),
        }
    }
}

fn init_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "PRAGMA auto_vacuum = INCREMENTAL;
         PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA journal_size_limit = 1048576;
         CREATE TABLE IF NOT EXISTS region_meshes (
             map_id      TEXT    NOT NULL,
             rx          INTEGER NOT NULL,
             rz          INTEGER NOT NULL,
             mask        INTEGER NOT NULL,
             hash        INTEGER NOT NULL,
             codec       INTEGER NOT NULL,
             payload     BLOB    NOT NULL,
             raw_len     INTEGER NOT NULL,
             chunk_count INTEGER NOT NULL,
             updated_ms  INTEGER NOT NULL,
             PRIMARY KEY (map_id, rx, rz)
         );
         CREATE INDEX IF NOT EXISTS idx_region_meshes_updated ON region_meshes(updated_ms);",
    )
}

#[inline]
fn slot_index(mask: u64, bit: usize) -> usize {
    if bit == 0 {
        0
    } else {
        (mask & ((1u64 << bit) - 1)).count_ones() as usize
    }
}

fn pack_slices(slices: &[(u64, Vec<u8>)]) -> Vec<u8> {
    let total: usize = slices.iter().map(|(_, b)| 12 + b.len()).sum();
    let mut out = Vec::with_capacity(total);
    for (hash, data) in slices {
        out.extend_from_slice(&hash.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(data);
    }
    out
}

fn unpack_slices(mask: u64, raw: &[u8]) -> Result<Vec<(u64, Vec<u8>)>, String> {
    let count = mask.count_ones() as usize;
    let mut out = Vec::with_capacity(count);
    let mut cursor = 0usize;
    for _ in 0..count {
        if cursor + 12 > raw.len() {
            return Err("corrupt mesh region slice header".to_owned());
        }
        let hash = u64::from_le_bytes([
            raw[cursor],
            raw[cursor + 1],
            raw[cursor + 2],
            raw[cursor + 3],
            raw[cursor + 4],
            raw[cursor + 5],
            raw[cursor + 6],
            raw[cursor + 7],
        ]);
        let len = u32::from_le_bytes([
            raw[cursor + 8],
            raw[cursor + 9],
            raw[cursor + 10],
            raw[cursor + 11],
        ]) as usize;
        cursor += 12;
        if cursor + len > raw.len() {
            return Err("corrupt mesh region slice payload".to_owned());
        }
        out.push((hash, raw[cursor..cursor + len].to_vec()));
        cursor += len;
    }
    Ok(out)
}

fn compress_if_smaller(raw: &[u8]) -> (i64, Vec<u8>) {
    let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
    if enc.write_all(raw).is_ok()
        && let Ok(comp) = enc.finish()
        && comp.len() < raw.len()
    {
        return (CODEC_DEFLATE, comp);
    }
    (CODEC_RAW, raw.to_vec())
}

fn decompress_payload(codec: i64, payload: &[u8]) -> Result<Vec<u8>, String> {
    match codec {
        CODEC_RAW => Ok(payload.to_vec()),
        CODEC_DEFLATE => {
            let mut dec = DeflateDecoder::new(payload);
            let mut out = Vec::new();
            dec.read_to_end(&mut out)
                .map_err(|e| format!("mesh deflate decode: {e}"))?;
            Ok(out)
        }
        other => Err(format!("unknown mesh codec {other}")),
    }
}
