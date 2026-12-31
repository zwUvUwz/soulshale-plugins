//! Native `soulshale.trim::Trim` integration supporting both Soulshale and Anvil world formats.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use chrono::Utc;
use soulshale_plugin::abi::trim::{TrimArea, trim_folder, trim_format, trim_keep};
use soulshale_plugin::{World, raw};

use crate::engine::SharedState;
use crate::patterns::Selection;
use crate::storage::{TrimSummaryJson, UndoRunJson};

/// Parameters for a background trim job.
#[derive(Clone, Debug)]
pub struct TrimRequest {
    pub selection: Selection,
    pub max_inhabited_ticks: i64,
    pub inside: bool,
    pub protect_radius: i32,
    pub spawn_radius: i32,
    pub backup_before_trim: bool,
}

/// Checks whether a chunk coordinate `(cx, cz)` lies within any protected [`TrimArea`].
pub fn is_in_protected_area(cx: i32, cz: i32, areas: &[TrimArea]) -> bool {
    areas.iter().any(|a| {
        let dx = (i64::from(cx) - i64::from(a.x)).abs();
        let dz = (i64::from(cz) - i64::from(a.z)).abs();
        dx <= i64::from(a.radius) && dz <= i64::from(a.radius)
    })
}

/// Decides whether a scanned chunk should be queued for removal.
pub fn should_remove_chunk(
    cx: i32,
    cz: i32,
    keep: u32,
    selection: &Selection,
    inside: bool,
    areas: &[TrimArea],
) -> bool {
    if keep != trim_keep::NONE {
        return false;
    }
    if is_in_protected_area(cx, cz, areas) {
        return false;
    }
    let in_selection = selection.contains_chunk(cx, cz);
    if inside { in_selection } else { !in_selection }
}

/// Packs chunk coordinates into Vanilla's `ChunkPos.toLong` representation.
#[inline]
pub fn pack_chunk_pos(cx: i32, cz: i32) -> i64 {
    (i64::from(cx) & 0xFFFF_FFFF) | (i64::from(cz) << 32)
}

/// Human-readable label for [`trim_format`].
pub const fn format_name(format: u32) -> &'static str {
    match format {
        trim_format::SOULSHALE => "SOULSHALE",
        _ => "ANVIL",
    }
}

/// Resolves a world handle by name or dimension key.
pub fn find_world_handle(world_name: &str) -> Option<World> {
    if let Ok(w) = World::find(world_name) {
        return Some(w);
    }
    let all = World::all().ok()?;
    let target = world_name.trim().to_ascii_lowercase();
    for w in all {
        let mut matched = false;
        let _ = w.info(|info| {
            // SAFETY: host strings are valid during the `info` callback.
            let folder = unsafe {
                let s = info.folder;
                if s.len == 0 || s.ptr.is_null() {
                    ""
                } else {
                    std::str::from_utf8(std::slice::from_raw_parts(s.ptr, s.len)).unwrap_or("")
                }
            };
            // SAFETY: host strings are valid during the `info` callback.
            let dim = unsafe {
                let s = info.dimension;
                if s.len == 0 || s.ptr.is_null() {
                    ""
                } else {
                    std::str::from_utf8(std::slice::from_raw_parts(s.ptr, s.len)).unwrap_or("")
                }
            };
            if folder.eq_ignore_ascii_case(&target)
                || dim.eq_ignore_ascii_case(&target)
                || dim
                    .strip_prefix("minecraft:")
                    .is_some_and(|short| short.eq_ignore_ascii_case(&target))
            {
                matched = true;
            }
        });
        if matched {
            return Some(w);
        }
    }
    None
}

/// Queries the world's existing region coordinates from `soulshale.trim` (used by `world` pattern).
pub fn list_world_regions(world_name: &str) -> Vec<(i32, i32)> {
    let Some(world) = find_world_handle(world_name) else {
        return Vec::new();
    };
    let mut regions = Vec::new();
    let _ = raw::trim::regions(world.0, trim_folder::REGION, &mut |r| {
        regions.push((r.x, r.z));
    });
    regions
}

/// Refreshes the cached undo run list for a world from `soulshale.trim`.
pub fn refresh_undo_runs(state: &Arc<SharedState>, world_name: &str) -> Result<Vec<UndoRunJson>, String> {
    let world = find_world_handle(world_name)
        .ok_or_else(|| format!("World '{world_name}' is not loaded"))?;
    let raw_list = raw::trim::runs(world.0).map_err(|e| format!("Failed to list undo runs: {e}"))?;
    let mut runs = Vec::new();
    for line in raw_list.lines() {
        let run_id = line.trim();
        if run_id.is_empty() {
            continue;
        }
        let info = raw::trim::run_info(world.0, run_id).ok();
        runs.push(UndoRunJson {
            world: world_name.to_owned(),
            run_id: run_id.to_owned(),
            created: info.as_ref().map(|i| i.created).unwrap_or(0),
            bytes: info.as_ref().map(|i| i.bytes).unwrap_or(0),
        });
    }
    runs.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| b.run_id.cmp(&a.run_id)));

    {
        let mut guard = state.undo_runs.write();
        guard.retain(|r| r.world != world_name);
        guard.extend(runs.clone());
        guard.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| b.run_id.cmp(&a.run_id)));
    }
    state.write_status_snapshot();
    Ok(runs)
}

/// Spawns a background trim thread using native `soulshale.trim`.
pub fn spawn_trim_job(state: Arc<SharedState>, req: TrimRequest) -> Result<(), String> {
    if state
        .trim_active
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("A trim job is already running.".to_owned());
    }

    let worker_state = Arc::clone(&state);
    let spawn_res = thread::Builder::new()
        .name("chunkforge-trim".into())
        .spawn(move || {
            let outcome = run_trim_blocking(&worker_state, &req);
            worker_state.trim_active.store(false, Ordering::SeqCst);
            worker_state.sync_keep_awake();
            match outcome {
                Ok(summary) => {
                    soulshale_plugin::info!(
                        "[ChunkForge] Trim complete for '{}' ({}): removed {} chunks ({} bytes freed), undo run '{}'",
                        summary.world,
                        summary.format,
                        summary.removed,
                        summary.freed_bytes,
                        summary.run_id
                    );
                    *worker_state.last_trim.write() = Some(summary);
                    let _ = refresh_undo_runs(&worker_state, &req.selection.world);
                }
                Err(err) => {
                    soulshale_plugin::warn!("[ChunkForge] Trim failed for '{}': {err}", req.selection.world);
                    worker_state.write_status_snapshot();
                }
            }
        });

    if let Err(e) = spawn_res {
        state.trim_active.store(false, Ordering::SeqCst);
        return Err(format!("Failed to spawn trim thread: {e}"));
    }
    if let Ok(handle) = spawn_res {
        state
            .trim_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace(handle);
    }
    state.sync_keep_awake();
    Ok(())
}

fn run_trim_blocking(state: &Arc<SharedState>, req: &TrimRequest) -> Result<TrimSummaryJson, String> {
    let world_name = &req.selection.world;
    let world = find_world_handle(world_name)
        .ok_or_else(|| format!("World '{world_name}' is not loaded"))?;

    let info = raw::trim::world(world.0)
        .map_err(|e| format!("soulshale.trim unavailable for '{world_name}': {e}"))?;
    if info.plugin_generator != 0 {
        return Err(format!(
            "World '{world_name}' uses a plugin generator; Soulshale refuses to trim it safely."
        ));
    }

    let fmt_str = format_name(info.format).to_owned();
    if req.backup_before_trim && info.backups != 0 {
        let _ = raw::trim::backup("pre-trim");
    }

    let run_id = raw::trim::run_create(world.0)
        .map_err(|e| format!("Failed to create undo run: {e}"))?;

    let meta = serde_json::json!({
        "plugin": "chunkforge",
        "world": world_name,
        "shape": req.selection.shape.as_str(),
        "center_x": req.selection.center_x,
        "center_z": req.selection.center_z,
        "radius_x": req.selection.radius_x,
        "radius_z": req.selection.radius_z,
        "inside": req.inside,
        "max_inhabited_ticks": req.max_inhabited_ticks,
        "created_at": Utc::now().to_rfc3339(),
    });
    if let Ok(bytes) = serde_json::to_vec(&meta) {
        let _ = raw::trim::run_write(world.0, &run_id, &bytes);
    }

    let mut protected: Vec<TrimArea> = Vec::new();
    raw::trim::places(world.0, req.protect_radius, req.spawn_radius, &mut |area| {
        protected.push(*area);
    })
    .map_err(|e| format!("Aborting trim: failed to scan spawn/protected places: {e}"))?;

    let mut regions = Vec::new();
    raw::trim::regions(world.0, trim_folder::REGION, &mut |r| {
        regions.push((r.x, r.z));
    })
    .map_err(|e| format!("Failed to list regions: {e}"))?;

    let mut total_removed = 0u64;
    let mut total_freed = 0u64;

    for (rx, rz) in regions {
        if state.shutdown.load(Ordering::Relaxed) {
            break;
        }
        // Respect host busy signal during trim.
        while raw::trim::busy().unwrap_or(false) {
            if state.shutdown.load(Ordering::Relaxed) {
                break;
            }
            thread::sleep(Duration::from_millis(250));
        }

        let mut region_protected = protected.clone();
        raw::trim::poi_places(world.0, rx, rz, req.protect_radius, &mut |area| {
            region_protected.push(*area);
        })
        .map_err(|e| format!("Aborting trim in region ({rx}, {rz}): failed to scan POI protection: {e}"))?;

        let mut candidates_pos: Vec<i64> = Vec::new();
        let mut candidates_stamps: Vec<u64> = Vec::new();
        let _ = raw::trim::scan_region(world.0, rx, rz, req.max_inhabited_ticks, &mut |chunk| {
            if should_remove_chunk(
                chunk.x,
                chunk.z,
                chunk.keep,
                &req.selection,
                req.inside,
                &region_protected,
            ) {
                candidates_pos.push(pack_chunk_pos(chunk.x, chunk.z));
                candidates_stamps.push(chunk.stamp);
            }
        });

        for (pos_batch, stamp_batch) in candidates_pos.chunks(1024).zip(candidates_stamps.chunks(1024)) {
            if state.shutdown.load(Ordering::Relaxed) {
                break;
            }
            match raw::trim::remove(
                world.0,
                &run_id,
                pos_batch,
                stamp_batch,
                req.max_inhabited_ticks,
            ) {
                Ok(res) => {
                    total_removed += res.removed;
                    total_freed += res.freed;
                    if res.gone != 0 {
                        return Err("World owner stopped during trim".to_owned());
                    }
                }
                Err(e) => {
                    soulshale_plugin::warn!(
                        "[ChunkForge] Trim batch failed in region ({rx}, {rz}): {e}"
                    );
                }
            }
        }
    }

    if state.shutdown.load(Ordering::Relaxed) {
        return Err(format!(
            "Trim interrupted by shutdown after removing {total_removed} chunks ({total_freed} bytes freed); undo run '{run_id}'"
        ));
    }
    Ok(TrimSummaryJson {
        world: world_name.clone(),
        run_id,
        removed: total_removed,
        freed_bytes: total_freed,
        format: fmt_str,
        timestamp: Utc::now().to_rfc3339(),
    })
}

/// Restores all undo files from a previous trim run in the background.
pub fn spawn_restore_job(state: Arc<SharedState>, world_name: String, run_id: String) -> Result<(), String> {
    if state
        .trim_active
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("Another trim/restore operation is already running.".to_owned());
    }

    let worker_state = Arc::clone(&state);
    let spawn_res = thread::Builder::new()
        .name("chunkforge-restore".into())
        .spawn(move || {
            let outcome = run_restore_blocking(&world_name, &run_id);
            worker_state.trim_active.store(false, Ordering::SeqCst);
            worker_state.sync_keep_awake();
            match outcome {
                Ok((restored, present, damaged)) => {
                    soulshale_plugin::info!(
                        "[ChunkForge] Restored undo run '{run_id}' for '{world_name}': {restored} restored, {present} kept (already present), damaged={damaged}"
                    );
                }
                Err(err) => {
                    soulshale_plugin::warn!(
                        "[ChunkForge] Restore '{run_id}' for '{world_name}' failed: {err}"
                    );
                }
            }
            let _ = refresh_undo_runs(&worker_state, &world_name);
        });

    if let Err(e) = spawn_res {
        state.trim_active.store(false, Ordering::SeqCst);
        return Err(format!("Failed to spawn restore thread: {e}"));
    }
    if let Ok(handle) = spawn_res {
        state
            .trim_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace(handle);
    }
    state.sync_keep_awake();
    Ok(())
}

fn run_restore_blocking(world_name: &str, run_id: &str) -> Result<(u64, u64, bool), String> {
    let world = find_world_handle(world_name)
        .ok_or_else(|| format!("World '{world_name}' is not loaded"))?;
    let count = raw::trim::undo_files(world.0, run_id)
        .map_err(|e| format!("Failed to read undo files for '{run_id}': {e}"))?;
    let mut restored = 0u64;
    let mut present = 0u64;
    let mut damaged = false;
    for idx in 0..count {
        let res = raw::trim::restore(world.0, run_id, idx)
            .map_err(|e| format!("Restore file {idx} failed: {e}"))?;
        restored += res.restored;
        present += res.present;
        if res.damaged != 0 {
            damaged = true;
        }
        if res.gone != 0 {
            return Err("World owner stopped during restore".to_owned());
        }
    }
    Ok((restored, present, damaged))
}

/// Deletes an undo store run permanently.
pub fn delete_undo_run(state: &Arc<SharedState>, world_name: &str, run_id: &str) -> Result<(), String> {
    let world = find_world_handle(world_name)
        .ok_or_else(|| format!("World '{world_name}' is not loaded"))?;
    raw::trim::run_remove(world.0, run_id)
        .map_err(|e| format!("Failed to delete undo run '{run_id}': {e}"))?;
    let _ = refresh_undo_runs(state, world_name);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shapes::Shape;

    fn make_area(x: i32, z: i32, radius: i32) -> TrimArea {
        TrimArea {
            size: std::mem::size_of::<TrimArea>() as u32,
            x,
            z,
            radius,
            keep: trim_keep::PROTECTED,
        }
    }

    #[test]
    fn protected_area_and_trim_decision_logic() {
        let sel = Selection {
            world: "world".to_owned(),
            shape: Shape::Square,
            center_x: 0.0,
            center_z: 0.0,
            radius_x: 64.0,
            radius_z: 64.0,
            ..Selection::default()
        };
        let areas = vec![make_area(20, 20, 2)];

        // Inside selection -> keep when trimming outside.
        assert!(!should_remove_chunk(0, 0, trim_keep::NONE, &sel, false, &areas));
        // Outside selection & unprotected & keep==NONE -> remove.
        assert!(should_remove_chunk(10, 10, trim_keep::NONE, &sel, false, &areas));
        // Outside selection but flagged by server rules -> keep.
        assert!(!should_remove_chunk(10, 10, trim_keep::INHABITED, &sel, false, &areas));
        // Outside selection but inside protected area -> keep.
        assert!(!should_remove_chunk(21, 19, trim_keep::NONE, &sel, false, &areas));
        // Inside mode flips selection inclusion.
        assert!(should_remove_chunk(0, 0, trim_keep::NONE, &sel, true, &areas));
        assert!(!should_remove_chunk(10, 10, trim_keep::NONE, &sel, true, &areas));
    }

    #[test]
    fn chunk_pos_packing_preserves_signed_coords() {
        let p = pack_chunk_pos(-12, 34);
        assert_eq!(p as i32, -12);
        assert_eq!((p >> 32) as i32, 34);
    }
}
