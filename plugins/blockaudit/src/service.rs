//! Versioned `#[repr(C)]` C-ABI service `blockaudit.v1` published via `abi_support::service`.
//!
//! Enables other native Rust plugins (e.g. `worldmgr`, `playerwarps`, `wildrtp`) to record
//! custom block edits and query block audit history without touching SQLite directly.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use abi_support::ffi::{catch_status_logged, read_str, uuid_to_bytes, write_out, write_str_buf};
use abi_support::service::{self, ServiceHeader, ServiceTable};
use dashmap::DashSet;
use parking_lot::RwLock;
use soulshale_plugin::abi::{Status, Str, StrBuf, Uuid, status};

use crate::consumer::AuditConsumer;
use crate::storage::{AuditRecord, AuditStorage, now_epoch_secs};

/// Canonical service name for `blockaudit.v1`.
pub const SERVICE_BLOCKAUDIT_V1: &str = "blockaudit.v1";
/// Contract version of `blockaudit.v1`.
pub const SERVICE_VERSION: u32 = 1;

/// Shared runtime handles backing the stateless `extern "C"` callbacks.
#[derive(Debug)]
pub struct AuditServiceState {
    /// Persistent SQLite storage.
    pub storage: Arc<AuditStorage>,
    /// Async batch consumer.
    pub consumer: Arc<AuditConsumer>,
    /// Active inspector mode player UUID set.
    pub inspectors: Arc<DashSet<uuid::Uuid>>,
}

/// Static `#[repr(C)]` vtable exposed as `blockaudit.v1`.
#[repr(C)]
#[derive(Debug)]
pub struct BlockAuditServiceV1 {
    /// Leading header at offset 0 for version and byte-size validation.
    pub header: ServiceHeader,
    /// Enqueues a programmatic block audit entry (`action`: 0=break, 1=place, 2=interact).
    pub log_block: extern "C" fn(
        world: Str,
        x: i32,
        y: i32,
        z: i32,
        user: Str,
        material: Str,
        blockdata: Str,
        action: i32,
    ) -> Status,
    /// Queries block history at `(world, x, y, z)` and writes a JSON array of [`AuditRow`]s to `out_json`.
    pub lookup_block_json: extern "C" fn(
        world: Str,
        x: i32,
        y: i32,
        z: i32,
        limit: u32,
        out_json: *mut StrBuf,
    ) -> Status,
    /// Writes the approximate number of queued consumer records to `out_size`.
    pub queue_size: extern "C" fn(out_size: *mut u64) -> Status,
    /// Writes `1` to `out_inspecting` if `player` has inspector mode enabled, else `0`.
    pub is_inspecting: extern "C" fn(player: Uuid, out_inspecting: *mut u8) -> Status,
    /// Forces a synchronous consumer flush to SQLite.
    pub flush_consumer: extern "C" fn() -> Status,
}

// SAFETY: `BlockAuditServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and only
// exposes ABI-safe `extern "C"` function pointers.
unsafe impl ServiceTable for BlockAuditServiceV1 {
    const NAME: &'static str = SERVICE_BLOCKAUDIT_V1;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

static GLOBAL_STATE: OnceLock<RwLock<Option<Arc<AuditServiceState>>>> = OnceLock::new();

/// Installs or inspired by the global state backing [`BLOCKAUDIT_SERVICE_V1`].
pub fn set_global_state(state: Arc<AuditServiceState>) {
    if let Some(cell) = GLOBAL_STATE.get() {
        *cell.write() = Some(state);
    } else {
        let _ = GLOBAL_STATE.set(RwLock::new(Some(state)));
    }
}

/// Clears the global service state on plugin disable.
pub fn clear_global_state() {
    if let Some(cell) = GLOBAL_STATE.get() {
        *cell.write() = None;
    }
}

fn current_state() -> Option<Arc<AuditServiceState>> {
    GLOBAL_STATE
        .get()
        .and_then(|cell| cell.read().as_ref().map(Arc::clone))
}

/// Static service table published under `"blockaudit.v1"`.
pub static BLOCKAUDIT_SERVICE_V1: BlockAuditServiceV1 = BlockAuditServiceV1 {
    header: ServiceHeader::for_table::<BlockAuditServiceV1>(SERVICE_VERSION),
    log_block: ffi_log_block,
    lookup_block_json: ffi_lookup_block_json,
    queue_size: ffi_queue_size,
    is_inspecting: ffi_is_inspecting,
    flush_consumer: ffi_flush_consumer,
};

/// Registers `blockaudit.v1` with the Soulshale host service registry.
pub fn provide() -> soulshale_plugin::Result<()> {
    service::provide(&BLOCKAUDIT_SERVICE_V1)
}

/// Withdraws `blockaudit.v1` from the Soulshale host service registry.
pub fn withdraw() -> soulshale_plugin::Result<()> {
    service::withdraw::<BlockAuditServiceV1>()
}

extern "C" fn ffi_log_block(
    world: Str,
    x: i32,
    y: i32,
    z: i32,
    user: Str,
    material: Str,
    blockdata: Str,
    action: i32,
) -> Status {
    catch_status_logged("blockaudit.log_block", || {
        // SAFETY: Caller provides valid UTF-8 `Str` slices for the duration of the FFI call.
        let Ok(world_str) = (unsafe { read_str(world) }) else {
            return status::INVALID_ARGUMENT;
        };
        // SAFETY: Same as above.
        let Ok(user_str) = (unsafe { read_str(user) }) else {
            return status::INVALID_ARGUMENT;
        };
        // SAFETY: Same as above.
        let Ok(mat_str) = (unsafe { read_str(material) }) else {
            return status::INVALID_ARGUMENT;
        };
        // SAFETY: Same as above.
        let Ok(bd_str) = (unsafe { read_str(blockdata) }) else {
            return status::INVALID_ARGUMENT;
        };
        if world_str.is_empty() || user_str.is_empty() || mat_str.is_empty() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };

        let full_state = if bd_str.trim().is_empty() || mat_str.contains('[') {
            mat_str.to_owned()
        } else {
            format!("{mat_str}[{}]", bd_str.trim().trim_matches(|c| c == '[' || c == ']'))
        };

        let queued = state.consumer.enqueue(AuditRecord::Block {
            time: now_epoch_secs(),
            user: user_str.to_owned(),
            uuid: None,
            world: world_str.to_owned(),
            x,
            y,
            z,
            state_text: full_state,
            data: 0,
            meta: None,
            action,
        });
        if queued { status::OK } else { status::ERROR }
    })
}

extern "C" fn ffi_lookup_block_json(
    world: Str,
    x: i32,
    y: i32,
    z: i32,
    limit: u32,
    out_json: *mut StrBuf,
) -> Status {
    catch_status_logged("blockaudit.lookup_block_json", || {
        if out_json.is_null() {
            return status::INVALID_ARGUMENT;
        }
        // SAFETY: Caller provides a valid UTF-8 `Str` slice for the duration of the FFI call.
        let Ok(world_str) = (unsafe { read_str(world) }) else {
            return status::INVALID_ARGUMENT;
        };
        if world_str.is_empty() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        let cap = usize::try_from(limit).unwrap_or(50).clamp(1, 500);
        match state.storage.inspect_block(world_str, x, y, z, cap) {
            Ok(rows) => match serde_json::to_string(&rows) {
                Ok(json) => {
                    // SAFETY: `out_json` was verified non-null; `write_str_buf` checks `ptr` and `cap`.
                    unsafe { write_str_buf(&json, out_json) }
                }
                Err(_) => status::ERROR,
            },
            Err(_) => status::ERROR,
        }
    })
}

extern "C" fn ffi_queue_size(out_size: *mut u64) -> Status {
    catch_status_logged("blockaudit.queue_size", || {
        if out_size.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        let q = state.consumer.metrics().queued;
        // SAFETY: `out_size` was verified non-null and caller guarantees aligned pointer.
        unsafe { write_out(out_size, q) }
    })
}

extern "C" fn ffi_is_inspecting(player: Uuid, out_inspecting: *mut u8) -> Status {
    catch_status_logged("blockaudit.is_inspecting", || {
        if out_inspecting.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        let std_id = uuid::Uuid::from_bytes(uuid_to_bytes(player));
        let active = u8::from(state.inspectors.contains(&std_id));
        // SAFETY: `out_inspecting` was verified non-null and caller guarantees aligned pointer.
        unsafe { write_out(out_inspecting, active) }
    })
}

extern "C" fn ffi_flush_consumer() -> Status {
    catch_status_logged("blockaudit.flush_consumer", || {
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        match state.consumer.flush_sync(Duration::from_secs(10)) {
            Ok(_) => status::OK,
            Err(_) => status::ERROR,
        }
    })
}
