//! Tick-budgeted chunked world mutation engine with limits, disallowed-block guards, and history.
//!
//! Delegates heavy region writes and undo/redo replay to [`crate::bulk`] (FAWE-class whole-section
//! `read_chunk`/`write_chunk`/`refresh` engine with gzipped palette-indexed diffs).

use std::sync::Arc;

use dashmap::DashMap;
use parking_lot::Mutex;
use soulshale_plugin::prelude::*;

use crate::bulk::{CompressedDiff, dispatch_bulk_edits, dispatch_diff_replay};
use crate::config::{WorldEditConfig, base_block_id, normalize_id};
use crate::error::{RegionEditError, RegionResult};
use crate::geometry::Vec3i;
use crate::session::EditSession;

/// Single planned world block write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedEdit {
    /// Target block coordinate.
    pub pos: Vec3i,
    /// Resulting Minecraft block state text.
    pub state: String,
}

/// Validates a planned operation count against `limits.max-blocks-changed` (unless bypassed).
pub fn check_block_limit(cfg: &WorldEditConfig, count: usize, bypass: bool) -> RegionResult<()> {
    if bypass {
        return Ok(());
    }
    if let Some(limit) = cfg.limits.effective_max_blocks()
        && count > limit
    {
        return Err(RegionEditError::Limit(format!(
            "Operation touches {count} blocks, exceeding max-blocks-changed limit ({limit})."
        )));
    }
    Ok(())
}

/// Validates a list of explicit block IDs against `limits.disallowed-blocks` (unless bypassed).
pub fn check_disallowed_blocks(
    cfg: &WorldEditConfig,
    block_ids: &[&str],
    bypass: bool,
) -> RegionResult<()> {
    if bypass {
        return Ok(());
    }
    let disallowed = cfg.disallowed_set();
    if disallowed.is_empty() {
        return Ok(());
    }
    for raw in block_ids {
        let norm = normalize_id(base_block_id(raw));
        if disallowed.contains(&norm) {
            return Err(RegionEditError::Limit(format!(
                "Block '{norm}' is disallowed in WorldEdit config.yml."
            )));
        }
    }
    Ok(())
}

/// Dispatches a planned batch of block edits through the FAWE-class section bulk engine.
#[allow(clippy::too_many_arguments, reason = "explicit parameters for async tick-budgeted edit dispatch")]
pub fn dispatch_edits(
    world_name: String,
    world: World,
    player_raw: Option<Uuid>,
    session_key: uuid::Uuid,
    sessions: Arc<DashMap<uuid::Uuid, Arc<Mutex<EditSession>>>>,
    label: String,
    edits: Vec<PlannedEdit>,
    blocks_per_tick: usize,
    max_history: usize,
    record_history: bool,
    on_done: Option<Box<dyn FnOnce(usize) + Send + 'static>>,
) -> RegionResult<()> {
    let chunks_per_tick = (blocks_per_tick / 500).clamp(4, 64);
    let fast_mode = sessions
        .get(&session_key)
        .map(|s| s.lock().fast_mode)
        .unwrap_or(true);
    dispatch_bulk_edits(
        world_name,
        world,
        player_raw,
        session_key,
        sessions,
        label,
        edits,
        chunks_per_tick,
        fast_mode,
        max_history,
        record_history,
        on_done,
    )
}

/// Replays a compressed section diff for undo or redo via the bulk section writer.
pub fn dispatch_history_replay(
    world: World,
    player_raw: Option<Uuid>,
    entry: CompressedDiff,
    undo_mode: bool,
    blocks_per_tick: usize,
    fast_mode: bool,
) -> RegionResult<()> {
    let chunks_per_tick = (blocks_per_tick / 500).clamp(4, 64);
    dispatch_diff_replay(world, player_raw, entry, undo_mode, chunks_per_tick, fast_mode)
}

/// Sends a legacy `&`-formatted message to an online player.
pub fn send_player_msg(player: Uuid, legacy_msg: &str) {
    let _ = Player::new(player).send(Text::legacy(legacy_msg));
}

/// Helper converting `soulshale_abi::BlockPos` to `Vec3i`.
pub const fn to_vec3i(pos: BlockPos) -> Vec3i {
    Vec3i::new(pos.x, pos.y, pos.z)
}

/// Helper converting `Vec3i` to `soulshale_abi::BlockPos`.
pub const fn to_block_pos(v: Vec3i) -> BlockPos {
    BlockPos {
        x: v.x,
        y: v.y,
        z: v.z,
    }
}
