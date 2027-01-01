//! Versioned `#[repr(C)]` C-ABI service `regionedit.v1` published via `abi_support::service`.
//!
//! Exposes programmatic cuboid selection and clipboard statistics for native Rust plugins.

use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status_logged, uuid_to_bytes, write_out};
use abi_support::service::{self, ServiceHeader, ServiceTable};
use dashmap::DashMap;
use parking_lot::{Mutex, RwLock};
use soulshale_plugin::abi::{Status, Uuid, status};

use crate::session::EditSession;

/// Canonical service name for `regionedit.v1`.
pub const SERVICE_REGIONEDIT_V1: &str = "regionedit.v1";
/// Contract version of `regionedit.v1`.
pub const SERVICE_VERSION: u32 = 1;

/// C-ABI cuboid snapshot returned by `get_selection`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SelectionBoxV1 {
    /// Minimum inclusive X.
    pub min_x: i32,
    /// Minimum inclusive Y.
    pub min_y: i32,
    /// Minimum inclusive Z.
    pub min_z: i32,
    /// Maximum inclusive X.
    pub max_x: i32,
    /// Maximum inclusive Y.
    pub max_y: i32,
    /// Maximum inclusive Z.
    pub max_z: i32,
    /// Total cuboid volume.
    pub volume: u64,
}

/// C-ABI clipboard stats snapshot returned by `get_clipboard_stats`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClipboardStatsV1 {
    /// Clipboard width along X.
    pub width: i32,
    /// Clipboard height along Y.
    pub height: i32,
    /// Clipboard length along Z.
    pub length: i32,
    /// Number of unique block states in palette.
    pub palette_size: u32,
    /// Total blocks stored in clipboard.
    pub volume: u64,
    /// Number of non-air blocks stored.
    pub non_air: u64,
}

/// Shared state backing `regionedit.v1` FFI callbacks.
#[derive(Debug)]
pub struct RegionEditServiceState {
    /// Per-player edit sessions map.
    pub sessions: Arc<DashMap<uuid::Uuid, Arc<Mutex<EditSession>>>>,
}

/// Static `#[repr(C)]` vtable published as `regionedit.v1`.
#[repr(C)]
#[derive(Debug)]
pub struct RegionEditServiceV1 {
    /// Leading header at offset 0 for version and byte-size validation.
    pub header: ServiceHeader,
    /// Queries a player's active cuboid selection. Returns `status::NOT_FOUND` if incomplete.
    pub get_selection: extern "C" fn(player: Uuid, out: *mut SelectionBoxV1) -> Status,
    /// Queries a player's clipboard dimensions and counts. Returns `status::NOT_FOUND` if empty.
    pub get_clipboard_stats: extern "C" fn(player: Uuid, out: *mut ClipboardStatsV1) -> Status,
    /// Writes the player's current undo stack depth into `out_depth`.
    pub get_undo_depth: extern "C" fn(player: Uuid, out_depth: *mut u32) -> Status,
    /// Writes the player's current redo stack depth into `out_depth`.
    pub get_redo_depth: extern "C" fn(player: Uuid, out_depth: *mut u32) -> Status,
    /// Writes total active sessions tracked by `regionedit` into `out_count`.
    pub active_sessions: extern "C" fn(out_count: *mut u32) -> Status,
}

// SAFETY: `RegionEditServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and only
// exposes ABI-safe `extern "C"` function pointers.
unsafe impl ServiceTable for RegionEditServiceV1 {
    const NAME: &'static str = SERVICE_REGIONEDIT_V1;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

static GLOBAL_STATE: OnceLock<RwLock<Option<Arc<RegionEditServiceState>>>> = OnceLock::new();

/// Installs or inspired by the global state backing [`REGIONEDIT_SERVICE_V1`].
pub fn set_global_state(state: Arc<RegionEditServiceState>) {
    if let Some(cell) = GLOBAL_STATE.get() {
        *cell.write() = Some(state);
    } else {
        let _ = GLOBAL_STATE.set(RwLock::new(Some(state)));
    }
}

/// Clears global service state on plugin disable.
pub fn clear_global_state() {
    if let Some(cell) = GLOBAL_STATE.get() {
        *cell.write() = None;
    }
}

fn current_state() -> Option<Arc<RegionEditServiceState>> {
    GLOBAL_STATE
        .get()
        .and_then(|cell| cell.read().as_ref().map(Arc::clone))
}

/// Static service table published under `"regionedit.v1"`.
pub static REGIONEDIT_SERVICE_V1: RegionEditServiceV1 = RegionEditServiceV1 {
    header: ServiceHeader::for_table::<RegionEditServiceV1>(SERVICE_VERSION),
    get_selection: ffi_get_selection,
    get_clipboard_stats: ffi_get_clipboard_stats,
    get_undo_depth: ffi_get_undo_depth,
    get_redo_depth: ffi_get_redo_depth,
    active_sessions: ffi_active_sessions,
};

/// Registers `regionedit.v1` with the Soulshale host service registry.
pub fn provide() -> soulshale_plugin::Result<()> {
    service::provide(&REGIONEDIT_SERVICE_V1)
}

/// Withdraws `regionedit.v1` from the Soulshale host service registry.
pub fn withdraw() -> soulshale_plugin::Result<()> {
    service::withdraw::<RegionEditServiceV1>()
}

extern "C" fn ffi_get_selection(player: Uuid, out: *mut SelectionBoxV1) -> Status {
    catch_status_logged("regionedit.get_selection", || {
        if out.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        let key = uuid::Uuid::from_bytes(uuid_to_bytes(player));
        let Some(session_arc) = state.sessions.get(&key).map(|r| Arc::clone(&*r)) else {
            return status::NOT_FOUND;
        };
        let Some(cuboid) = session_arc.lock().cuboid() else {
            return status::NOT_FOUND;
        };
        let info = SelectionBoxV1 {
            min_x: cuboid.min.x,
            min_y: cuboid.min.y,
            min_z: cuboid.min.z,
            max_x: cuboid.max.x,
            max_y: cuboid.max.y,
            max_z: cuboid.max.z,
            volume: cuboid.volume(),
        };
        // SAFETY: `out` was verified non-null and caller guarantees valid aligned pointer.
        unsafe { write_out(out, info) }
    })
}

extern "C" fn ffi_get_clipboard_stats(player: Uuid, out: *mut ClipboardStatsV1) -> Status {
    catch_status_logged("regionedit.get_clipboard_stats", || {
        if out.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        let key = uuid::Uuid::from_bytes(uuid_to_bytes(player));
        let Some(session_arc) = state.sessions.get(&key).map(|r| Arc::clone(&*r)) else {
            return status::NOT_FOUND;
        };
        let guard = session_arc.lock();
        let Some(cb) = guard.clipboard.as_ref() else {
            return status::NOT_FOUND;
        };
        let stats = ClipboardStatsV1 {
            width: cb.width,
            height: cb.height,
            length: cb.length,
            palette_size: u32::try_from(cb.palette_len()).unwrap_or(u32::MAX),
            volume: cb.volume() as u64,
            non_air: cb.non_air_count() as u64,
        };
        // SAFETY: `out` was verified non-null and caller guarantees valid aligned pointer.
        unsafe { write_out(out, stats) }
    })
}

extern "C" fn ffi_get_undo_depth(player: Uuid, out_depth: *mut u32) -> Status {
    catch_status_logged("regionedit.get_undo_depth", || {
        if out_depth.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        let key = uuid::Uuid::from_bytes(uuid_to_bytes(player));
        let depth = state
            .sessions
            .get(&key)
            .map(|r| u32::try_from(r.lock().undo_stack.len()).unwrap_or(u32::MAX))
            .unwrap_or(0);
        // SAFETY: `out_depth` was verified non-null and caller guarantees valid aligned pointer.
        unsafe { write_out(out_depth, depth) }
    })
}

extern "C" fn ffi_get_redo_depth(player: Uuid, out_depth: *mut u32) -> Status {
    catch_status_logged("regionedit.get_redo_depth", || {
        if out_depth.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        let key = uuid::Uuid::from_bytes(uuid_to_bytes(player));
        let depth = state
            .sessions
            .get(&key)
            .map(|r| u32::try_from(r.lock().redo_stack.len()).unwrap_or(u32::MAX))
            .unwrap_or(0);
        // SAFETY: `out_depth` was verified non-null and caller guarantees valid aligned pointer.
        unsafe { write_out(out_depth, depth) }
    })
}

extern "C" fn ffi_active_sessions(out_count: *mut u32) -> Status {
    catch_status_logged("regionedit.active_sessions", || {
        if out_count.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        let count = u32::try_from(state.sessions.len()).unwrap_or(u32::MAX);
        // SAFETY: `out_count` was verified non-null and caller guarantees valid aligned pointer.
        unsafe { write_out(out_count, count) }
    })
}
