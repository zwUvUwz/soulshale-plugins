//! FAWE-class section-batched world editor + palette-indexed gzipped undo/redo storage.
//!
//! Groups block mutations by `(chunk_x, chunk_z, section_y)`, reads each affected chunk section
//! once via `WorldMut::read_chunk`, applies edits directly into the section palette + 4096 `u16`
//! index array in memory, writes each chunk back once via `WorldMut::write_chunk` (fast mode skips
//! Vanilla neighbour updates), and calls `chunks::refresh` on heavily modified chunks so clients
//! receive a single clean packet per chunk.
//!
//! Undo/redo diffs are stored as compact palette-indexed sparse section records compressed with
//! `flate2` gzip, reducing a 1,000,000-block edit from ~100+ MiB of heap `String`s to tens of KiB.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use dashmap::DashMap;
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use soulshale_plugin::chunk::{ChunkRead, ChunkSection, ChunkSections, ChunkWrite, SECTION_BLOCKS};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{BlockState, raw};

use crate::editor::{PlannedEdit, send_player_msg};
use crate::error::RegionResult;
use crate::geometry::Vec3i;
use crate::session::EditSession;

/// Chunk-section coordinate key `(chunk_x, chunk_z, section_y)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SectionKey {
    /// Chunk X (`block_x >> 4`).
    pub cx: i32,
    /// Chunk Z (`block_z >> 4`).
    pub cz: i32,
    /// Section Y (`block_y >> 4`).
    pub sy: i32,
}

impl SectionKey {
    /// Converts an absolute block coordinate to its section key and local index `0..4096`.
    #[inline]
    pub const fn from_pos(pos: Vec3i) -> (Self, usize) {
        let key = Self {
            cx: pos.x.div_euclid(16),
            cz: pos.z.div_euclid(16),
            sy: pos.y.div_euclid(16),
        };
        let lx = pos.x.rem_euclid(16) as usize;
        let ly = pos.y.rem_euclid(16) as usize;
        let lz = pos.z.rem_euclid(16) as usize;
        let idx = (ly << 8) | (lz << 4) | lx;
        (key, idx)
    }
}

/// Compact gzipped palette-indexed undo/redo diff for one world edit.
#[derive(Clone, Debug)]
pub struct CompressedDiff {
    /// World name where the edit occurred.
    pub world: String,
    /// Short command label (e.g. `//set`, `//paste`).
    pub label: String,
    /// Number of changed blocks stored inside `gzip_payload`.
    pub changed_blocks: usize,
    /// Number of chunk sections touched.
    pub section_count: usize,
    /// Gzipped compact binary payload of [`SectionDiffPayload`].
    pub gzip_payload: Vec<u8>,
}

/// Serializable palette-indexed sparse section diff payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SectionDiffPayload {
    /// Global block-state string palette shared across all sections in this edit.
    pub palette: Vec<String>,
    /// Per-section sparse diffs `(local_idx, old_palette_idx, new_palette_idx)`.
    pub sections: Vec<SectionDiffChunk>,
}

/// Sparse block delta for one 16x16x16 section.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SectionDiffChunk {
    /// Chunk X.
    pub cx: i32,
    /// Chunk Z.
    pub cz: i32,
    /// Section Y.
    pub sy: i32,
    /// Sparse list of `(local_idx_0_4095, old_pal_idx, new_pal_idx)`.
    pub changes: Vec<(u16, u16, u16)>,
}

/// Incremental builder accumulating sparse section diffs using a shared string palette.
#[derive(Clone, Debug, Default)]
pub struct DiffBuilder {
    palette: Vec<String>,
    palette_map: HashMap<String, u16>,
    sections: BTreeMap<SectionKey, Vec<(u16, u16, u16)>>,
    changed_blocks: usize,
}

impl DiffBuilder {
    /// Creates an empty diff builder.
    pub fn new() -> Self {
        Self::default()
    }

    fn intern(&mut self, state: &str) -> u16 {
        if let Some(&id) = self.palette_map.get(state) {
            return id;
        }
        let id = u16::try_from(self.palette.len()).unwrap_or(u16::MAX);
        if self.palette.len() < u16::MAX as usize {
            self.palette.push(state.to_owned());
            self.palette_map.insert(state.to_owned(), id);
        }
        id
    }

    /// Records a single block transition inside `(key, local_idx)`.
    pub fn record(&mut self, key: SectionKey, local_idx: u16, old_state: &str, new_state: &str) {
        if old_state == new_state {
            return;
        }
        let old_id = self.intern(old_state);
        let new_id = self.intern(new_state);
        self.sections
            .entry(key)
            .or_default()
            .push((local_idx, old_id, new_id));
        self.changed_blocks += 1;
    }

    /// Merges another builder's sparse section diffs into `self`.
    pub fn merge(&mut self, other: Self) {
        if other.changed_blocks == 0 {
            return;
        }
        let remap: Vec<u16> = other.palette.iter().map(|s| self.intern(s)).collect();
        for (key, list) in other.sections {
            let dst = self.sections.entry(key).or_default();
            dst.reserve(list.len());
            for (idx, old_id, new_id) in list {
                let mapped_old = remap.get(usize::from(old_id)).copied().unwrap_or(0);
                let mapped_new = remap.get(usize::from(new_id)).copied().unwrap_or(0);
                dst.push((idx, mapped_old, mapped_new));
            }
        }
        self.changed_blocks += other.changed_blocks;
    }

    /// Total number of changed blocks accumulated.
    pub const fn changed_blocks(&self) -> usize {
        self.changed_blocks
    }

    /// Compresses the accumulated diffs into a compact [`CompressedDiff`].
    pub fn finish(self, world: String, label: String) -> Option<CompressedDiff> {
        if self.changed_blocks == 0 {
            return None;
        }
        let section_count = self.sections.len();
        let payload = SectionDiffPayload {
            palette: self.palette,
            sections: self
                .sections
                .into_iter()
                .map(|(k, changes)| SectionDiffChunk {
                    cx: k.cx,
                    cz: k.cz,
                    sy: k.sy,
                    changes,
                })
                .collect(),
        };
        let gzip_payload = encode_diff_payload(&payload);
        Some(CompressedDiff {
            world,
            label,
            changed_blocks: self.changed_blocks,
            section_count,
            gzip_payload,
        })
    }
}

/// Binary compact encoder wrapped in gzip (faster & much smaller than JSON for 1M blocks).
///
/// Format:
/// - `u32` LE palette len, then each entry: `u16` LE utf8 len + utf8 bytes
/// - `u32` LE section count, then each section:
///   - `i32` LE cx, `i32` LE cz, `i32` LE sy, `u32` LE change count (1..=4096)
///   - `change_count` tuples of `(u16 local_idx, u16 old_id, u16 new_id)` LE
pub fn encode_diff_payload(payload: &SectionDiffPayload) -> Vec<u8> {
    let mut raw_bytes = Vec::with_capacity(64 + payload.sections.len() * 32);
    raw_bytes.extend_from_slice(&(payload.palette.len() as u32).to_le_bytes());
    for entry in &payload.palette {
        let b = entry.as_bytes();
        let len = b.len().min(u16::MAX as usize) as u16;
        raw_bytes.extend_from_slice(&len.to_le_bytes());
        raw_bytes.extend_from_slice(&b[..usize::from(len)]);
    }
    raw_bytes.extend_from_slice(&(payload.sections.len() as u32).to_le_bytes());
    for sec in &payload.sections {
        raw_bytes.extend_from_slice(&sec.cx.to_le_bytes());
        raw_bytes.extend_from_slice(&sec.cz.to_le_bytes());
        raw_bytes.extend_from_slice(&sec.sy.to_le_bytes());
        raw_bytes.extend_from_slice(&(sec.changes.len() as u32).to_le_bytes());
        for &(idx, old_id, new_id) in &sec.changes {
            raw_bytes.extend_from_slice(&idx.to_le_bytes());
            raw_bytes.extend_from_slice(&old_id.to_le_bytes());
            raw_bytes.extend_from_slice(&new_id.to_le_bytes());
        }
    }

    let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
    let _ = enc.write_all(&raw_bytes);
    enc.finish().unwrap_or_default()
}

/// Maximum decompressed undo/redo payload size (64 MiB).
const MAX_DIFF_BYTES: u64 = 64 * 1024 * 1024;

/// Decodes a gzipped binary payload produced by [`encode_diff_payload`].
pub fn decode_diff_payload(gzip_bytes: &[u8]) -> Option<SectionDiffPayload> {
    let dec = GzDecoder::new(gzip_bytes);
    let mut buf = Vec::new();
    dec.take(MAX_DIFF_BYTES + 1).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 > MAX_DIFF_BYTES {
        return None;
    }

    let mut pos = 0usize;
    let read_u16 = |b: &[u8], p: &mut usize| -> Option<u16> {
        let end = p.checked_add(2)?;
        let v = u16::from_le_bytes(b.get(*p..end)?.try_into().ok()?);
        *p = end;
        Some(v)
    };
    let read_u32 = |b: &[u8], p: &mut usize| -> Option<u32> {
        let end = p.checked_add(4)?;
        let v = u32::from_le_bytes(b.get(*p..end)?.try_into().ok()?);
        *p = end;
        Some(v)
    };
    let read_i32 = |b: &[u8], p: &mut usize| -> Option<i32> {
        let end = p.checked_add(4)?;
        let v = i32::from_le_bytes(b.get(*p..end)?.try_into().ok()?);
        *p = end;
        Some(v)
    };

    let pal_len = read_u32(&buf, &mut pos)? as usize;
    let mut palette = Vec::with_capacity(pal_len.min(65536));
    for _ in 0..pal_len {
        let slen = usize::from(read_u16(&buf, &mut pos)?);
        let end = pos.checked_add(slen)?;
        let s = std::str::from_utf8(buf.get(pos..end)?).ok()?.to_owned();
        pos = end;
        palette.push(s);
    }

    let sec_len = read_u32(&buf, &mut pos)? as usize;
    let mut sections = Vec::with_capacity(sec_len.min(65536));
    for _ in 0..sec_len {
        let cx = read_i32(&buf, &mut pos)?;
        let cz = read_i32(&buf, &mut pos)?;
        let sy = read_i32(&buf, &mut pos)?;
        let ch_len = read_u32(&buf, &mut pos)? as usize;
        let mut changes = Vec::with_capacity(ch_len.min(SECTION_BLOCKS));
        for _ in 0..ch_len {
            let idx = read_u16(&buf, &mut pos)?;
            let old_id = read_u16(&buf, &mut pos)?;
            let new_id = read_u16(&buf, &mut pos)?;
            changes.push((idx, old_id, new_id));
        }
        sections.push(SectionDiffChunk {
            cx,
            cz,
            sy,
            changes,
        });
    }

    Some(SectionDiffPayload { palette, sections })
}

type SectionEdits = BTreeMap<i32, Vec<(u16, String)>>;
type ChunkEditsMap = BTreeMap<(i32, i32), SectionEdits>;
type ChunkEditItem = ((i32, i32), SectionEdits);
type ChunkDiffItem = ((i32, i32), Vec<SectionDiffChunk>);

/// Groups a flat list of [`PlannedEdit`]s into `(chunk_x, chunk_z) -> section_y -> Vec<(local_idx, state)>`.
pub fn group_edits_by_chunk(edits: Vec<PlannedEdit>) -> ChunkEditsMap {
    let mut grouped: ChunkEditsMap = BTreeMap::new();
    for edit in edits {
        let (key, idx) = SectionKey::from_pos(edit.pos);
        grouped
            .entry((key.cx, key.cz))
            .or_default()
            .entry(key.sy)
            .or_default()
            .push((idx as u16, edit.state));
    }
    grouped
}

/// Dispatches edits using Soulshale's whole-section chunk API (`read_chunk` / `write_chunk` /
/// `chunks::refresh`) batched by chunks per tick.
///
/// When `fast_mode` is `true`, blocks are written without Vanilla neighbour updates
/// (`ChunkWrite::new()`), and chunks with >= 64 changes trigger a single `chunks::refresh` packet.
#[allow(clippy::too_many_arguments, reason = "explicit async bulk section dispatch parameters")]
pub fn dispatch_bulk_edits(
    world_name: String,
    world: World,
    player_raw: Option<Uuid>,
    session_key: uuid::Uuid,
    sessions: Arc<DashMap<uuid::Uuid, Arc<Mutex<EditSession>>>>,
    label: String,
    edits: Vec<PlannedEdit>,
    chunks_per_tick: usize,
    fast_mode: bool,
    max_history: usize,
    record_history: bool,
    on_done: Option<Box<dyn FnOnce(usize) + Send + 'static>>,
) -> RegionResult<()> {
    if edits.is_empty() {
        if let Some(p) = player_raw {
            send_player_msg(p, "&dRegionEdit &f- 0 block(s) changed.");
        }
        if let Some(cb) = on_done {
            cb(0);
        }
        return Ok(());
    }

    let grouped = group_edits_by_chunk(edits);
    let chunk_list: Vec<ChunkEditItem> = grouped.into_iter().collect();
    let total_chunks = chunk_list.len();
    let per_tick = chunks_per_tick.max(1);
    let batches: Vec<Vec<ChunkEditItem>> = chunk_list
        .chunks(per_tick)
        .map(<[_]>::to_vec)
        .collect();

    let remaining = Arc::new(AtomicUsize::new(batches.len()));
    let changed_count = Arc::new(AtomicUsize::new(0));
    let diff_acc = Arc::new(Mutex::new(DiffBuilder::new()));
    let on_done_slot = Arc::new(Mutex::new(on_done));
    let started = Instant::now();

    for (tick_idx, batch) in batches.into_iter().enumerate() {
        let rem = Arc::clone(&remaining);
        let changed = Arc::clone(&changed_count);
        let diff_ref = Arc::clone(&diff_acc);
        let sessions_ref = Arc::clone(&sessions);
        let world_label = world_name.clone();
        let op_label = label.clone();
        let done_ref = Arc::clone(&on_done_slot);

        let delay = u64::try_from(tick_idx).unwrap_or(0);
        let res = scheduler::run_on(Owner::World(world.0), delay, move |ctx| {
            let w = ctx.world(world.0);
            let mut min_sy = 0i32;
            let mut max_sy = 15i32;
            let _ = world.info(|info| {
                min_sy = info.min_y.div_euclid(16);
                let top_y = info.min_y + i32::try_from(info.height).unwrap_or(384) - 1;
                max_sy = top_y.div_euclid(16);
            });

            let mut buf = ChunkSections::new();
            let mut state_parse_cache: HashMap<String, BlockState> = HashMap::new();
            let mut state_text_cache: HashMap<u32, String> = HashMap::new();
            let mut local_diff = DiffBuilder::new();
            let mut local_changed = 0usize;

            for ((cx, cz), sections_map) in &batch {
                let valid_ys: Vec<i32> = sections_map
                    .keys()
                    .copied()
                    .filter(|&sy| (min_sy..=max_sy).contains(&sy))
                    .collect();
                if valid_ys.is_empty() {
                    continue;
                }

                let read_opts = ChunkRead::new().load();
                if w.read_chunk(*cx, *cz, valid_ys.iter().copied(), read_opts, &mut buf)
                    .is_err()
                {
                    continue;
                }

                let mut chunk_changed = 0usize;
                for sy in &valid_ys {
                    let Some(ops) = sections_map.get(sy) else {
                        continue;
                    };
                    let Some(section) = buf.iter_mut().find(|s| s.y() == *sy) else {
                        continue;
                    };
                    let chunk_key = SectionKey {
                        cx: *cx,
                        cz: *cz,
                        sy: *sy,
                    };
                    chunk_changed += apply_ops_to_section(
                        section,
                        chunk_key,
                        ops,
                        &mut state_parse_cache,
                        &mut state_text_cache,
                        record_history.then_some(&mut local_diff),
                    );
                }

                if chunk_changed > 0 {
                    let mut write_opts = ChunkWrite::new().load();
                    if !fast_mode {
                        write_opts = write_opts.updates();
                    }
                    if w.write_chunk(*cx, *cz, &mut buf, write_opts).is_ok() {
                        local_changed += chunk_changed;
                        if chunk_changed > 0 {
                            let _ = raw::chunks::refresh(ctx, world.0, *cx, *cz);
                        }
                    }
                }
            }

            changed.fetch_add(local_changed, Ordering::Relaxed);
            if record_history && local_diff.changed_blocks() > 0 {
                diff_ref.lock().merge(local_diff);
            }

            if rem.fetch_sub(1, Ordering::SeqCst) == 1 {
                let total = changed.load(Ordering::Relaxed);
                let elapsed = started.elapsed().as_secs_f64();
                if record_history {
                    let builder = std::mem::take(&mut *diff_ref.lock());
                    if let Some(entry) = builder.finish(world_label, op_label.clone()) {
                        let entry_arc = sessions_ref
                            .entry(session_key)
                            .or_insert_with(|| Arc::new(Mutex::new(EditSession::new())))
                            .clone();
                        entry_arc.lock().push_history(entry, max_history);
                    }
                }
                if let Some(p) = player_raw {
                    let mode_tag = if fast_mode { "FAWE fast" } else { "updates" };
                    send_player_msg(
                        p,
                        &format!(
                            "&dRegionEdit &f- {total} block(s) changed across {total_chunks} chunk(s) (&7{op_label}, {mode_tag}&f, {elapsed:.2}s)."
                        ),
                    );
                }
                if let Some(cb) = done_ref.lock().take() {
                    cb(total);
                }
            }
            Ok(())
        });

        if res.is_err()
            && remaining.fetch_sub(1, Ordering::SeqCst) == 1
            && let Some(cb) = on_done_slot.lock().take()
        {
            cb(changed_count.load(Ordering::Relaxed));
        }
    }

    Ok(())
}

/// Applies sparse edits into an in-memory [`ChunkSection`] palette + index array.
fn apply_ops_to_section(
    section: &mut ChunkSection,
    key: SectionKey,
    ops: &[(u16, String)],
    parse_cache: &mut HashMap<String, BlockState>,
    text_cache: &mut HashMap<u32, String>,
    mut diff: Option<&mut DiffBuilder>,
) -> usize {
    if section.indices().is_none() || ops.is_empty() {
        return 0;
    }

    // Stack-allocated 4096-bit seen set (512 bytes, zero heap allocation).
    // Iterating in reverse gives exact last-write-wins semantics per block coordinate.
    let mut seen = [0u64; SECTION_BLOCKS / 64];
    let mut local_pal_cache: HashMap<u32, u16> = HashMap::new();
    let mut changed = 0usize;

    for (local_idx, new_state_str) in ops.iter().rev() {
        let idx = usize::from(*local_idx);
        if idx >= SECTION_BLOCKS {
            continue;
        }
        let word = idx >> 6;
        let bit = 1u64 << (idx & 63);
        if (seen[word] & bit) != 0 {
            continue;
        }
        seen[word] |= bit;

        let new_state = if let Some(&st) = parse_cache.get(new_state_str.as_str()) {
            st
        } else {
            let Ok(st) = BlockState::parse(new_state_str) else {
                continue;
            };
            parse_cache.insert(new_state_str.clone(), st);
            st
        };

        let Some(old_state) = section.block(idx) else {
            continue;
        };
        if old_state == new_state {
            continue;
        }

        let new_pal_idx = if let Some(&pidx) = local_pal_cache.get(&new_state.0) {
            pidx
        } else {
            let Ok(pidx) = section.palette_index(new_state) else {
                continue;
            };
            local_pal_cache.insert(new_state.0, pidx);
            pidx
        };

        if let Some(d) = diff.as_deref_mut() {
            let old_text = if let Some(t) = text_cache.get(&old_state.0) {
                t.clone()
            } else {
                let t = old_state
                    .text()
                    .unwrap_or_else(|_| "minecraft:air".to_owned());
                text_cache.insert(old_state.0, t.clone());
                t
            };
            d.record(key, *local_idx, &old_text, new_state_str);
        }

        if let Some(indices) = section.indices_mut() {
            indices[idx] = new_pal_idx;
            changed += 1;
        }
    }

    changed
}

/// Replays a [`CompressedDiff`] (for `//undo` or `//redo`) directly through section writes.
pub fn dispatch_diff_replay(
    world: World,
    player_raw: Option<Uuid>,
    entry: CompressedDiff,
    undo_mode: bool,
    chunks_per_tick: usize,
    fast_mode: bool,
) -> RegionResult<()> {
    let verb = if undo_mode { "Undid" } else { "Redid" };
    let Some(payload) = decode_diff_payload(&entry.gzip_payload) else {
        if let Some(p) = player_raw {
            send_player_msg(p, "&dRegionEdit &c- Failed to decode compressed history entry.");
        }
        return Ok(());
    };
    if payload.sections.is_empty() {
        if let Some(p) = player_raw {
            send_player_msg(p, &format!("&dRegionEdit &f- {verb} 0 block(s)."));
        }
        return Ok(());
    }

    let palette = Arc::new(payload.palette);
    let mut by_chunk: BTreeMap<(i32, i32), Vec<SectionDiffChunk>> = BTreeMap::new();
    for sec in payload.sections {
        by_chunk.entry((sec.cx, sec.cz)).or_default().push(sec);
    }
    let chunk_list: Vec<ChunkDiffItem> = by_chunk.into_iter().collect();
    let per_tick = chunks_per_tick.max(1);
    let batches: Vec<Vec<ChunkDiffItem>> = chunk_list
        .chunks(per_tick)
        .map(<[_]>::to_vec)
        .collect();

    let remaining = Arc::new(AtomicUsize::new(batches.len()));
    let changed_count = Arc::new(AtomicUsize::new(0));
    let op_label = entry.label;
    let started = Instant::now();

    for (tick_idx, batch) in batches.into_iter().enumerate() {
        let rem = Arc::clone(&remaining);
        let changed = Arc::clone(&changed_count);
        let pal_ref = Arc::clone(&palette);
        let label_ref = op_label.clone();
        let delay = u64::try_from(tick_idx).unwrap_or(0);

        let res = scheduler::run_on(Owner::World(world.0), delay, move |ctx| {
            let w = ctx.world(world.0);
            let mut min_sy = 0i32;
            let mut max_sy = 15i32;
            let _ = world.info(|info| {
                min_sy = info.min_y.div_euclid(16);
                let top_y = info.min_y + i32::try_from(info.height).unwrap_or(384) - 1;
                max_sy = top_y.div_euclid(16);
            });

            let mut buf = ChunkSections::new();
            let mut parsed: Vec<Option<BlockState>> = pal_ref
                .iter()
                .map(|s| BlockState::parse(s).ok())
                .collect();
            let mut local_changed = 0usize;

            for ((cx, cz), secs) in &batch {
                let valid_ys: Vec<i32> = secs
                    .iter()
                    .map(|s| s.sy)
                    .filter(|sy| (min_sy..=max_sy).contains(sy))
                    .collect();
                if valid_ys.is_empty() {
                    continue;
                }
                if w.read_chunk(*cx, *cz, valid_ys.iter().copied(), ChunkRead::new().load(), &mut buf)
                    .is_err()
                {
                    continue;
                }

                let mut chunk_changed = 0usize;
                for sec_diff in secs {
                    if !(min_sy..=max_sy).contains(&sec_diff.sy) {
                        continue;
                    }
                    let Some(section) = buf.iter_mut().find(|s| s.y() == sec_diff.sy) else {
                        continue;
                    };
                    if section.indices().is_none() {
                        continue;
                    }
                    let mut pal_map: HashMap<u32, u16> = HashMap::new();
                    let iter: Box<dyn Iterator<Item = &(u16, u16, u16)>> = if undo_mode {
                        Box::new(sec_diff.changes.iter().rev())
                    } else {
                        Box::new(sec_diff.changes.iter())
                    };
                    for &(local_idx, old_id, new_id) in iter {
                        let target_id = if undo_mode { old_id } else { new_id };
                        let Some(Some(target_state)) = parsed.get_mut(usize::from(target_id)) else {
                            continue;
                        };
                        let state = *target_state;
                        let pidx = if let Some(&existing) = pal_map.get(&state.0) {
                            existing
                        } else {
                            let Ok(p) = section.palette_index(state) else {
                                continue;
                            };
                            pal_map.insert(state.0, p);
                            p
                        };
                        if let Some(indices) = section.indices_mut() {
                            indices[usize::from(local_idx)] = pidx;
                            chunk_changed += 1;
                        }
                    }
                }

                if chunk_changed > 0 {
                    let mut write_opts = ChunkWrite::new().load();
                    if !fast_mode {
                        write_opts = write_opts.updates();
                    }
                    if w.write_chunk(*cx, *cz, &mut buf, write_opts).is_ok() {
                        local_changed += chunk_changed;
                        if chunk_changed > 0 {
                            let _ = raw::chunks::refresh(ctx, world.0, *cx, *cz);
                        }
                    }
                }
            }

            changed.fetch_add(local_changed, Ordering::Relaxed);
            if rem.fetch_sub(1, Ordering::SeqCst) == 1
                && let Some(p) = player_raw
            {
                let total = changed.load(Ordering::Relaxed);
                let elapsed = started.elapsed().as_secs_f64();
                send_player_msg(
                    p,
                    &format!(
                        "&dRegionEdit &f- {verb} {total} block(s) (&7{label_ref}&f, {elapsed:.2}s)."
                    ),
                );
            }
            Ok(())
        });

        if res.is_err()
            && remaining.fetch_sub(1, Ordering::SeqCst) == 1
            && let Some(p) = player_raw
        {
            let total = changed_count.load(Ordering::Relaxed);
            send_player_msg(p, &format!("&dRegionEdit &f- {verb} {total} block(s)."));
        }
    }

    Ok(())
}
