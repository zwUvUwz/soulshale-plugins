//! Tick-budgeted chunked world mutation engine with limits, disallowed-block guards, and history.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use dashmap::DashMap;
use parking_lot::Mutex;
use soulshale_plugin::BlockState;
use soulshale_plugin::prelude::*;

use crate::config::{WorldEditConfig, base_block_id, normalize_id};
use crate::error::{RegionEditError, RegionResult};
use crate::geometry::Vec3i;
use crate::session::{BlockChange, EditSession, HistoryEntry};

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

/// Dispatches a planned batch of block edits across `Owner::World` ticks so TPS remains stable.
///
/// Captures `old_state -> new_state` diffs for every block that actually changes, and pushes the
/// resulting [`HistoryEntry`] onto `sessions[player]` (when `record_history` is `true`).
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
    if edits.is_empty() {
        if let Some(p) = player_raw {
            send_player_msg(p, "&dRegionEdit &f- 0 blocks changed.");
        }
        if let Some(cb) = on_done {
            cb(0);
        }
        return Ok(());
    }

    let batch_size = blocks_per_tick.max(1);
    let batches: Vec<Vec<PlannedEdit>> = edits.chunks(batch_size).map(<[PlannedEdit]>::to_vec).collect();
    let remaining = Arc::new(AtomicUsize::new(batches.len()));
    let changed_count = Arc::new(AtomicUsize::new(0));
    let recorded = Arc::new(Mutex::new(Vec::<BlockChange>::new()));
    let on_done_slot = Arc::new(Mutex::new(on_done));
    let started = Instant::now();

    for (tick_idx, batch) in batches.into_iter().enumerate() {
        let rem = Arc::clone(&remaining);
        let changed = Arc::clone(&changed_count);
        let rec = Arc::clone(&recorded);
        let sessions_ref = Arc::clone(&sessions);
        let world_label = world_name.clone();
        let op_label = label.clone();
        let done_ref = Arc::clone(&on_done_slot);

        let delay = u64::try_from(tick_idx).unwrap_or(0);
        let res = scheduler::run_on(Owner::World(world.0), delay, move |ctx| {
            let w = ctx.world(world.0);
            let mut local_changes = Vec::new();
            let mut local_changed = 0usize;

            for edit in &batch {
                let pos = BlockPos {
                    x: edit.pos.x,
                    y: edit.pos.y,
                    z: edit.pos.z,
                };
                let Ok(new_state) = BlockState::parse(&edit.state) else {
                    continue;
                };
                let old_text = w
                    .block(pos)
                    .ok()
                    .and_then(|s| s.text().ok())
                    .unwrap_or_else(|| "minecraft:air".to_owned());
                if old_text == edit.state {
                    continue;
                }
                if w.set_block_quietly(pos, new_state).unwrap_or(false) {
                    local_changed += 1;
                    if record_history {
                        local_changes.push(BlockChange {
                            x: edit.pos.x,
                            y: edit.pos.y,
                            z: edit.pos.z,
                            old_state: old_text,
                            new_state: edit.state.clone(),
                        });
                    }
                }
            }

            changed.fetch_add(local_changed, Ordering::Relaxed);
            if record_history && !local_changes.is_empty() {
                rec.lock().extend(local_changes);
            }

            if rem.fetch_sub(1, Ordering::SeqCst) == 1 {
                let total = changed.load(Ordering::Relaxed);
                let elapsed = started.elapsed().as_secs_f64();
                if record_history {
                    let changes = std::mem::take(&mut *rec.lock());
                    if !changes.is_empty() {
                        let entry_arc = sessions_ref
                            .entry(session_key)
                            .or_insert_with(|| Arc::new(Mutex::new(EditSession::new())))
                            .clone();
                        entry_arc.lock().push_history(
                            HistoryEntry {
                                world: world_label,
                                label: op_label.clone(),
                                changes,
                            },
                            max_history,
                        );
                    }
                }
                if let Some(p) = player_raw {
                    send_player_msg(
                        p,
                        &format!(
                            "&dRegionEdit &f- {total} block(s) changed (&7{op_label}&f, {elapsed:.2}s)."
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

/// Dispatches an undo or redo reversal batch without pushing a duplicate entry onto the undo stack.
#[allow(clippy::too_many_arguments, reason = "explicit parameters for async undo/redo dispatch")]
pub fn dispatch_history_replay(
    world: World,
    player_raw: Option<Uuid>,
    changes: Vec<BlockChange>,
    undo_mode: bool,
    blocks_per_tick: usize,
    label: &str,
) -> RegionResult<()> {
    let batch_size = blocks_per_tick.max(1);
    let mut ordered = changes;
    if undo_mode {
        ordered.reverse();
    }
    let batches: Vec<Vec<BlockChange>> = ordered.chunks(batch_size).map(<[BlockChange]>::to_vec).collect();
    let remaining = Arc::new(AtomicUsize::new(batches.len()));
    let changed_count = Arc::new(AtomicUsize::new(0));
    let verb = if undo_mode { "Undid" } else { "Redid" };
    let op_label = label.to_owned();

    if batches.is_empty() {
        if let Some(p) = player_raw {
            send_player_msg(p, &format!("&dRegionEdit &f- {verb} 0 block(s)."));
        }
        return Ok(());
    }

    for (tick_idx, batch) in batches.into_iter().enumerate() {
        let rem = Arc::clone(&remaining);
        let changed = Arc::clone(&changed_count);
        let label_ref = op_label.clone();
        let delay = u64::try_from(tick_idx).unwrap_or(0);

        let res = scheduler::run_on(Owner::World(world.0), delay, move |ctx| {
            let w = ctx.world(world.0);
            let mut local_ok = 0usize;
            for ch in &batch {
                let target_text = if undo_mode {
                    &ch.old_state
                } else {
                    &ch.new_state
                };
                if let Ok(state) = BlockState::parse(target_text)
                    && w.set_block_quietly(
                        BlockPos {
                            x: ch.x,
                            y: ch.y,
                            z: ch.z,
                        },
                        state,
                    )
                    .unwrap_or(false)
                {
                    local_ok += 1;
                }
            }
            changed.fetch_add(local_ok, Ordering::Relaxed);
            if rem.fetch_sub(1, Ordering::SeqCst) == 1
                && let Some(p) = player_raw
            {
                let total = changed.load(Ordering::Relaxed);
                send_player_msg(
                    p,
                    &format!("&dRegionEdit &f- {verb} {total} block(s) (&7{label_ref}&f)."),
                );
            }
            Ok(())
        });

        if res.is_err() && remaining.fetch_sub(1, Ordering::SeqCst) == 1 {
            break;
        }
    }

    Ok(())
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
