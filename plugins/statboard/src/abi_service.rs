//! Versioned `#[repr(C)]` C-ABI service table `statboard.v1` published via `abi_support::service`.
//!
//! Allows sibling native Soulshale plugins (e.g. `placeholderhub`, `tablistpro`, `menucraft`)
//! to read player totals directly without going through SQLite.

use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status_logged, uuid_to_bytes, write_out};
use abi_support::service::{self, ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Status, Uuid, status};

use crate::service::StatsService;

/// Registered service name for `statboard.v1`.
pub const SERVICE_STATBOARD_V1: &str = "statboard.v1";

/// Version of the `statboard.v1` C-ABI service table.
pub const SERVICE_VERSION: u32 = 1;

/// Plain `#[repr(C)]` summary returned by [`StatBoardServiceV1::get_summary`].
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StatSummaryV1 {
    /// Walk distance in blocks.
    pub walk_distance: f64,
    /// Sprint distance in blocks.
    pub sprint_distance: f64,
    /// Sneak distance in blocks.
    pub sneak_distance: f64,
    /// Jump count.
    pub jump_count: i64,
    /// Total blocks broken.
    pub blocks_broken: i64,
    /// Total blocks placed.
    pub blocks_placed: i64,
    /// Total playtime in milliseconds.
    pub play_time_ms: i64,
    /// Total death count.
    pub death_count: i64,
    /// Total join count.
    pub join_count: i64,
    /// Total entity kills across all entity types.
    pub entity_kills: i64,
    /// Total interactions across all keys.
    pub interactions: i64,
    /// Total crafted items.
    pub crafted_items: i64,
    /// Total dropped items.
    pub dropped_items: i64,
    /// Total picked-up items.
    pub picked_up_items: i64,
}

/// Static `#[repr(C)]` vtable exposed as `"statboard.v1"`.
#[repr(C)]
#[derive(Debug)]
pub struct StatBoardServiceV1 {
    /// Header placed at offset 0 for version/size validation.
    pub header: ServiceHeader,
    /// Reads a player's aggregate statistics into `out_summary`.
    pub get_summary: extern "C" fn(uuid: Uuid, out_summary: *mut StatSummaryV1) -> Status,
    /// Writes the total number of players stored in `player_totals`.
    pub total_players: extern "C" fn(out_count: *mut i64) -> Status,
    /// Flushes all dirty cached records to SQLite and writes the flushed count if non-null.
    pub flush_dirty: extern "C" fn(out_flushed: *mut u64) -> Status,
}

// SAFETY: `StatBoardServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and only
// exposes ABI-safe `extern "C"` function pointers.
unsafe impl ServiceTable for StatBoardServiceV1 {
    const NAME: &'static str = SERVICE_STATBOARD_V1;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

static GLOBAL_STATS: OnceLock<RwLock<Option<Arc<StatsService>>>> = OnceLock::new();

/// Installs or inspired by the [`StatsService`] backing [`STATBOARD_SERVICE_V1`].
pub fn set_global_stats(stats: Arc<StatsService>) {
    if let Some(cell) = GLOBAL_STATS.get() {
        *cell.write() = Some(stats);
    } else {
        let _ = GLOBAL_STATS.set(RwLock::new(Some(stats)));
    }
}

/// Clears the global [`StatsService`] reference on plugin disable.
pub fn clear_global_stats() {
    if let Some(cell) = GLOBAL_STATS.get() {
        *cell.write() = None;
    }
}

fn current_stats() -> Option<Arc<StatsService>> {
    GLOBAL_STATS
        .get()
        .and_then(|cell| cell.read().as_ref().map(Arc::clone))
}

/// Static service table registered under `"statboard.v1"`.
pub static STATBOARD_SERVICE_V1: StatBoardServiceV1 = StatBoardServiceV1 {
    header: ServiceHeader::for_table::<StatBoardServiceV1>(SERVICE_VERSION),
    get_summary: ffi_get_summary,
    total_players: ffi_total_players,
    flush_dirty: ffi_flush_dirty,
};

/// Registers `statboard.v1` with the host service registry.
pub fn provide() -> soulshale_plugin::Result<()> {
    service::provide(&STATBOARD_SERVICE_V1)
}

/// Withdraws `statboard.v1` from the host service registry.
pub fn withdraw() -> soulshale_plugin::Result<()> {
    service::withdraw::<StatBoardServiceV1>()
}

extern "C" fn ffi_get_summary(raw_uuid: Uuid, out_summary: *mut StatSummaryV1) -> Status {
    catch_status_logged("statboard.get_summary", || {
        if out_summary.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(stats) = current_stats() else {
            return status::NOT_FOUND;
        };
        let uuid = uuid::Uuid::from_bytes(uuid_to_bytes(raw_uuid));
        let Some(snap) = stats.snapshot(uuid) else {
            return status::NOT_FOUND;
        };
        let summary = StatSummaryV1 {
            walk_distance: snap.walk_distance,
            sprint_distance: snap.sprint_distance,
            sneak_distance: snap.sneak_distance,
            jump_count: snap.jump_count,
            blocks_broken: snap.blocks_broken,
            blocks_placed: snap.blocks_placed,
            play_time_ms: snap.play_time_ms,
            death_count: snap.death_count,
            join_count: snap.join_count,
            entity_kills: snap.total_entity_kills(),
            interactions: snap.total_interactions(),
            crafted_items: snap.total_crafted(),
            dropped_items: snap.total_dropped(),
            picked_up_items: snap.total_picked_up(),
        };
        // SAFETY: `out_summary` was checked non-null; caller guarantees valid aligned storage.
        unsafe { write_out(out_summary, summary) }
    })
}

extern "C" fn ffi_total_players(out_count: *mut i64) -> Status {
    catch_status_logged("statboard.total_players", || {
        if out_count.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(stats) = current_stats() else {
            return status::NOT_FOUND;
        };
        match stats.storage().total_player_count() {
            // SAFETY: `out_count` was checked non-null; caller guarantees valid aligned storage.
            Ok(count) => unsafe { write_out(out_count, count) },
            Err(_) => status::ERROR,
        }
    })
}

extern "C" fn ffi_flush_dirty(out_flushed: *mut u64) -> Status {
    catch_status_logged("statboard.flush_dirty", || {
        let Some(stats) = current_stats() else {
            return status::NOT_FOUND;
        };
        match stats.flush_dirty() {
            Ok(n) => {
                if !out_flushed.is_null() {
                    // SAFETY: `out_flushed` was checked non-null; caller guarantees valid storage.
                    return unsafe { write_out(out_flushed, n as u64) };
                }
                status::OK
            }
            Err(_) => status::ERROR,
        }
    })
}
