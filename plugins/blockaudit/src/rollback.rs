//! Rollback, Restore, Preview, Apply, Cancel, and Undo engine with tick-budgeted chunk application.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

use dashmap::DashMap;
use soulshale_plugin::prelude::*;
use soulshale_plugin::BlockState;

use crate::error::{AuditResult, BlockAuditError};
use crate::storage::{AuditStorage, LookupQuery, RollbackBlockEntry};
use crate::schema::{ACTION_BLOCK_BREAK, ACTION_BLOCK_PLACE, ROLLED_BACK_NO, ROLLED_BACK_YES};

/// Identifier for a command sender (player UUID or console).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SenderKey {
    /// Console sender.
    Console,
    /// Online player UUID bytes.
    Player(uuid::Uuid),
}

/// Direction of a rollback/restore operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RollbackMode {
    /// Undo historical actions (`rolled_back`: `0 -> 1`).
    Rollback,
    /// Re-apply rolled-back actions (`rolled_back`: `1 -> 0`).
    Restore,
}

impl RollbackMode {
    /// Whether this operation is a restore (as opposed to a rollback).
    pub fn is_restore(self) -> bool {
        matches!(self, Self::Restore)
    }

    /// Returns the opposite mode for `/co undo`.
    pub fn inverse(self) -> Self {
        match self {
            Self::Rollback => Self::Restore,
            Self::Restore => Self::Rollback,
        }
    }

    /// Target `rolled_back` integer stored in `co_block` once applied.
    pub fn target_rolled_back_flag(self) -> i32 {
        match self {
            Self::Rollback => ROLLED_BACK_YES,
            Self::Restore => ROLLED_BACK_NO,
        }
    }

    /// Display label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Rollback => "Rollback",
            Self::Restore => "Restore",
        }
    }
}

/// A single computed block mutation ready to apply in a world.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedBlockMutation {
    /// SQLite `rowid` in `co_block`.
    pub rowid: i64,
    /// Target world name.
    pub world: String,
    /// Block X coordinate.
    pub x: i32,
    /// Block Y coordinate.
    pub y: i32,
    /// Block Z coordinate.
    pub z: i32,
    /// Resulting Minecraft block state text (e.g. `minecraft:air` or `minecraft:oak_log[axis=y]`).
    pub target_state: String,
}

/// Computes the exact target block state string for a historical `co_block` entry.
///
/// - Rollback (`is_restore = false`):
///   - `BLOCK_PLACE (1)` -> `minecraft:air`
///   - `BLOCK_BREAK (0)` -> historical `material[properties]`
/// - Restore (`is_restore = true`):
///   - `BLOCK_PLACE (1)` -> historical `material[properties]`
///   - `BLOCK_BREAK (0)` -> `minecraft:air`
pub fn compute_target_state(entry: &RollbackBlockEntry, mode: RollbackMode) -> String {
    match (mode, entry.action) {
        (RollbackMode::Rollback, ACTION_BLOCK_PLACE)
        | (RollbackMode::Restore, ACTION_BLOCK_BREAK) => "minecraft:air".to_owned(),
        (RollbackMode::Rollback, ACTION_BLOCK_BREAK)
        | (RollbackMode::Restore, ACTION_BLOCK_PLACE) => entry.full_state_text(),
        _ => entry.full_state_text(),
    }
}

/// Builds an ordered execution plan from raw `co_block` rows.
pub fn build_mutation_plan(
    entries: &[RollbackBlockEntry],
    mode: RollbackMode,
) -> Vec<PlannedBlockMutation> {
    entries
        .iter()
        .filter(|e| e.action == ACTION_BLOCK_BREAK || e.action == ACTION_BLOCK_PLACE)
        .map(|e| PlannedBlockMutation {
            rowid: e.rowid,
            world: e.world.clone(),
            x: e.x,
            y: e.y,
            z: e.z,
            target_state: compute_target_state(e, mode),
        })
        .collect()
}

/// Counts distinct 16x16 chunks touched by a mutation plan.
pub fn count_distinct_chunks(plan: &[PlannedBlockMutation]) -> usize {
    let mut chunks: HashSet<(&str, i32, i32)> = HashSet::new();
    for m in plan {
        chunks.insert((m.world.as_str(), m.x >> 4, m.z >> 4));
    }
    chunks.len()
}

/// Pending `#preview` staged for `/co apply` or `/co cancel`.
#[derive(Clone, Debug)]
pub struct PendingPreview {
    /// Mode (`Rollback` or `Restore`).
    pub mode: RollbackMode,
    /// Human-readable target summary (e.g. user list or scope).
    pub label: String,
    /// Original query used to generate this preview.
    pub query: LookupQuery,
    /// Planned block mutations.
    pub plan: Vec<PlannedBlockMutation>,
    /// Verbose output toggle.
    pub verbose: bool,
    /// Silent output toggle.
    pub silent: bool,
}

/// Record of a sender's most recent completed rollback/restore for `/co undo`.
#[derive(Clone, Debug)]
pub struct CompletedRollback {
    /// Mode that was executed (`undo` runs `mode.inverse()`).
    pub mode: RollbackMode,
    /// Human-readable target label.
    pub label: String,
    /// Exact original entries shared across batches via `Arc` so `/co undo` can cleanly invert them.
    pub entries: Arc<Vec<RollbackBlockEntry>>,
    /// Verbose output toggle.
    pub verbose: bool,
    /// Silent output toggle.
    pub silent: bool,
}

/// Concurrent rollback/restore state manager (previews, undo history, in-flight mutex guard).
#[derive(Debug)]
pub struct RollbackManager {
    in_progress: Arc<AtomicBool>,
    previews: DashMap<SenderKey, PendingPreview>,
    last_completed: DashMap<SenderKey, CompletedRollback>,
    active_tasks: parking_lot::Mutex<Vec<scheduler::TaskId>>,
}

impl Default for RollbackManager {
    fn default() -> Self {
        Self::new()
    }
}

impl RollbackManager {
    /// Creates an empty rollback manager.
    pub fn new() -> Self {
        Self {
            in_progress: Arc::new(AtomicBool::new(false)),
            previews: DashMap::new(),
            last_completed: DashMap::new(),
            active_tasks: parking_lot::Mutex::new(Vec::new()),
        }
    }

    /// Cancels all scheduled rollback/restore batch tasks and clears in-progress state.
    pub fn cancel_all(&self) {
        let tasks: Vec<_> = self.active_tasks.lock().drain(..).collect();
        for task in tasks {
            let _ = task.cancel();
        }
        self.in_progress.store(false, Ordering::SeqCst);
        self.previews.clear();
        self.last_completed.clear();
    }

    /// Removes cached preview/undo state for a disconnecting sender.
    pub fn clear_sender(&self, sender: SenderKey) {
        self.previews.remove(&sender);
        self.last_completed.remove(&sender);
    }

    /// Whether a rollback/restore job is currently executing.
    pub fn is_in_progress(&self) -> bool {
        self.in_progress.load(Ordering::SeqCst)
    }

    /// Stores a pending `#preview` for `sender`.
    pub fn set_preview(&self, sender: SenderKey, preview: PendingPreview) {
        self.previews.insert(sender, preview);
    }

    /// Removes and returns a pending `#preview` for `sender`.
    pub fn take_preview(&self, sender: SenderKey) -> Option<PendingPreview> {
        self.previews.remove(&sender).map(|(_, v)| v)
    }

    /// Records the latest completed rollback/restore for `/co undo`.
    pub fn record_completed(&self, sender: SenderKey, completed: CompletedRollback) {
        self.last_completed.insert(sender, completed);
    }

    /// Removes and returns the latest completed rollback/restore for `/co undo`.
    pub fn take_last_completed(&self, sender: SenderKey) -> Option<CompletedRollback> {
        self.last_completed.remove(&sender).map(|(_, v)| v)
    }

    /// Executes a rollback or restore plan in tick-budgeted batches on each target world's owner,
    /// then updates `rolled_back` in SQLite and sends completion feedback to the sender.
    #[allow(clippy::too_many_arguments, reason = "explicit dispatch parameters for async rollback execution")]
    pub fn dispatch_plan(
        self: &Arc<Self>,
        storage: Arc<AuditStorage>,
        sender_key: SenderKey,
        reply_player: Option<Uuid>,
        mode: RollbackMode,
        label: String,
        entries: Vec<RollbackBlockEntry>,
        blocks_per_tick: usize,
        verbose: bool,
        silent: bool,
    ) -> AuditResult<()> {
        if self
            .in_progress
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(BlockAuditError::Rollback(
                "A rollback/restore is already in progress.".to_owned(),
            ));
        }

        let plan = build_mutation_plan(&entries, mode);
        if plan.is_empty() {
            self.in_progress.store(false, Ordering::SeqCst);
            return Err(BlockAuditError::Rollback(
                "No block changes found to apply.".to_owned(),
            ));
        }

        let chunk_count = count_distinct_chunks(&plan);
        let total_blocks = plan.len();
        let started_at = Instant::now();

        // Group mutations by world name so each world runs on its own Owner::World.
        let mut by_world: BTreeMap<String, Vec<PlannedBlockMutation>> = BTreeMap::new();
        for mutation in plan {
            by_world
                .entry(mutation.world.clone())
                .or_default()
                .push(mutation);
        }

        let batch_cap = blocks_per_tick.max(1);
        let mut scheduled_batches: Vec<(World, Vec<PlannedBlockMutation>)> = Vec::new();
        let mut skipped_worlds: Vec<String> = Vec::new();

        for (world_name, mutations) in by_world {
            if let Ok(world) = World::find(&world_name) {
                for chunk in mutations.chunks(batch_cap) {
                    scheduled_batches.push((world, chunk.to_vec()));
                }
            } else {
                skipped_worlds.push(world_name);
            }
        }

        if scheduled_batches.is_empty() {
            self.in_progress.store(false, Ordering::SeqCst);
            return Err(BlockAuditError::Rollback(format!(
                "None of the target worlds are loaded ({}).",
                skipped_worlds.join(", ")
            )));
        }

        let entries_arc = Arc::new(entries);
        let remaining = Arc::new(AtomicUsize::new(scheduled_batches.len()));
        let applied_blocks = Arc::new(AtomicUsize::new(0));
        let applied_rowids = Arc::new(parking_lot::Mutex::new(Vec::<i64>::with_capacity(
            total_blocks,
        )));

        if !silent {
            send_feedback(
                reply_player,
                &format!(
                    "&3BlockAudit &f- {} started on \"{}\". (&7{} blocks across {} chunks&f)",
                    mode.label(),
                    label,
                    total_blocks,
                    chunk_count
                ),
            );
        }

        let mut new_task_ids = Vec::with_capacity(scheduled_batches.len());
        for (tick_offset, (world, batch)) in scheduled_batches.into_iter().enumerate() {
            let rem = Arc::clone(&remaining);
            let applied = Arc::clone(&applied_blocks);
            let rowids = Arc::clone(&applied_rowids);
            let storage_ref = Arc::clone(&storage);
            let mgr_ref = Arc::clone(self);
            let label_ref = label.clone();
            let entries_ref = Arc::clone(&entries_arc);

            let delay = u64::try_from(tick_offset).unwrap_or(0);
            let sched_res = scheduler::run_on(Owner::World(world.0), delay, move |ctx| {
                let w = ctx.world(world.0);
                let mut local_ids = Vec::with_capacity(batch.len());
                let mut local_ok = 0usize;
                for m in &batch {
                    if let Ok(state) = BlockState::parse(&m.target_state) {
                        let pos = BlockPos {
                            x: m.x,
                            y: m.y,
                            z: m.z,
                        };
                        if w.set_block_quietly(pos, state).is_ok() {
                            local_ok += 1;
                            local_ids.push(m.rowid);
                        }
                    }
                }
                applied.fetch_add(local_ok, Ordering::Relaxed);
                rowids.lock().extend(local_ids);

                // If this was the final tick batch, mark rolled_back in SQLite off-tick.
                if rem.fetch_sub(1, Ordering::SeqCst) == 1 {
                    let ids = std::mem::take(&mut *rowids.lock());
                    let total_applied = applied.load(Ordering::Relaxed);
                    let elapsed = started_at.elapsed().as_secs_f64();
                    let _ = scheduler::run_async(move || {
                        let db_res =
                            storage_ref.mark_rolled_back(&ids, mode.target_rolled_back_flag());
                        mgr_ref.record_completed(
                            sender_key,
                            CompletedRollback {
                                mode,
                                label: label_ref.clone(),
                                entries: entries_ref,
                                verbose,
                                silent,
                            },
                        );
                        mgr_ref.active_tasks.lock().clear();
                        mgr_ref.in_progress.store(false, Ordering::SeqCst);

                        if !silent {
                            match db_res {
                                Ok(_) => {
                                    send_feedback(
                                        reply_player,
                                        &format!(
                                            "&3BlockAudit &f- {} completed for \"{}\".",
                                            mode.label(),
                                            label_ref
                                        ),
                                    );
                                    if verbose {
                                        send_feedback(
                                            reply_player,
                                            &format!(
                                                "&7----- &3Modified {total_applied} blocks &7({chunk_count} chunks) in {elapsed:.2}s"
                                            ),
                                        );
                                    }
                                }
                                Err(e) => {
                                    send_feedback(
                                        reply_player,
                                        &format!(
                                            "&3BlockAudit &c- {} applied {total_applied} blocks, but DB update failed: {e}",
                                            mode.label()
                                        ),
                                    );
                                }
                            }
                        }
                    });
                }
                Ok(())
            });

            match sched_res {
                Ok(tid) => new_task_ids.push(tid),
                Err(_) if remaining.fetch_sub(1, Ordering::SeqCst) == 1 => {
                    let ids = std::mem::take(&mut *applied_rowids.lock());
                    if !ids.is_empty() {
                        let storage_ref = Arc::clone(&storage);
                        let flag = mode.target_rolled_back_flag();
                        let _ = scheduler::run_async(move || {
                            let _ = storage_ref.mark_rolled_back(&ids, flag);
                        });
                    }
                    self.active_tasks.lock().clear();
                    self.in_progress.store(false, Ordering::SeqCst);
                }
                Err(_) => {}
            }
        }
        if !new_task_ids.is_empty() {
            self.active_tasks.lock().extend(new_task_ids);
        }

        Ok(())
    }

    /// Synchronously marks `co_block.rolled_back` in storage (used for deterministic unit tests
    /// and headless verification without requiring a live Minecraft world host).
    pub fn apply_db_only(
        &self,
        storage: &AuditStorage,
        sender: SenderKey,
        mode: RollbackMode,
        label: String,
        entries: Vec<RollbackBlockEntry>,
    ) -> AuditResult<usize> {
        let plan = build_mutation_plan(&entries, mode);
        let ids: Vec<i64> = plan.iter().map(|m| m.rowid).collect();
        let updated = storage.mark_rolled_back(&ids, mode.target_rolled_back_flag())?;
        self.record_completed(
            sender,
            CompletedRollback {
                mode,
                label,
                entries: Arc::new(entries),
                verbose: true,
                silent: false,
            },
        );
        Ok(updated)
    }
}

/// Sends a formatted legacy `&` chat message to an online player or server console log.
pub fn send_feedback(player: Option<Uuid>, legacy_msg: &str) {
    let text = Text::legacy(legacy_msg);
    if let Some(uuid) = player {
        let _ = Player::new(uuid).send(text);
    } else {
        soulshale_plugin::info!("{}", legacy_msg);
    }
}
