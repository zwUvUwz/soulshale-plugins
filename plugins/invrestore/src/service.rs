//! Versioned `#[repr(C)]` C-ABI service `invrestore.v1` published via `abi_support::service`.
//!
//! Exports `backup_count` and `trigger_backup` for cross-plugin integration.

use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status_logged, read_str, write_out};
use abi_support::service::{self, ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Status, Str, Uuid, status};

use crate::model::NewBackup;
use crate::snapshot::format_abi_uuid;
use crate::storage::{BackupStorage, now_epoch_secs};

/// Canonical service name for `invrestore.v1`.
pub const SERVICE_INVRESTORE_V1: &str = "invrestore.v1";
/// Contract version of `invrestore.v1`.
pub const SERVICE_VERSION: u32 = 1;

/// Shared runtime state backing the `extern "C"` callbacks.
#[derive(Debug)]
pub struct InvRestoreServiceState {
    /// SQLite WAL snapshot storage.
    pub storage: Arc<BackupStorage>,
}

/// Static `#[repr(C)]` vtable exposed as `invrestore.v1`.
#[repr(C)]
#[derive(Debug)]
pub struct InvRestoreServiceV1 {
    /// Leading header at offset 0 for version and byte-size validation.
    pub header: ServiceHeader,
    /// Writes the total number of stored backups (or backups for `player_uuid` if non-empty) to `out_count`.
    pub backup_count: extern "C" fn(player_uuid: Str, out_count: *mut u64) -> Status,
    /// Creates a manual/custom snapshot marker record for `player` and writes its new id to `out_id`.
    ///
    /// Note: Cross-plugin callers do not lend a `Ctx`; this records a lightweight audit/trigger
    /// row tagged with `reason` (or queues metadata). Returns `status::OK` with the inserted id.
    pub trigger_backup: extern "C" fn(
        player: Uuid,
        player_name: Str,
        reason: Str,
        out_id: *mut i64,
    ) -> Status,
}

// SAFETY: `InvRestoreServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and only
// exposes ABI-safe `extern "C"` function pointers.
unsafe impl ServiceTable for InvRestoreServiceV1 {
    const NAME: &'static str = SERVICE_INVRESTORE_V1;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

static GLOBAL_STATE: OnceLock<RwLock<Option<Arc<InvRestoreServiceState>>>> = OnceLock::new();

/// Installs or inspired by the global service state backing [`INVRESTORE_SERVICE_V1`].
pub fn set_global_state(state: Arc<InvRestoreServiceState>) {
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

fn current_state() -> Option<Arc<InvRestoreServiceState>> {
    GLOBAL_STATE
        .get()
        .and_then(|cell| cell.read().as_ref().map(Arc::clone))
}

/// Static service table published under `"invrestore.v1"`.
pub static INVRESTORE_SERVICE_V1: InvRestoreServiceV1 = InvRestoreServiceV1 {
    header: ServiceHeader::for_table::<InvRestoreServiceV1>(SERVICE_VERSION),
    backup_count: ffi_backup_count,
    trigger_backup: ffi_trigger_backup,
};

/// Registers `invrestore.v1` with the Soulshale host service registry.
pub fn provide() -> soulshale_plugin::Result<()> {
    service::provide(&INVRESTORE_SERVICE_V1)
}

/// Withdraws `invrestore.v1` from the Soulshale host service registry.
pub fn withdraw() -> soulshale_plugin::Result<()> {
    service::withdraw::<InvRestoreServiceV1>()
}

extern "C" fn ffi_backup_count(player_uuid: Str, out_count: *mut u64) -> Status {
    catch_status_logged("invrestore.backup_count", || {
        if out_count.is_null() {
            return status::INVALID_ARGUMENT;
        }
        // SAFETY: Caller supplies a valid `Str` for the duration of the FFI call.
        let Ok(uuid_str) = (unsafe { read_str(player_uuid) }) else {
            return status::INVALID_ARGUMENT;
        };
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        let result = if uuid_str.is_empty() {
            state.storage.total_count()
        } else {
            state.storage.count_for_player(uuid_str, None)
        };
        match result {
            // SAFETY: `out_count` was verified non-null.
            Ok(count) => unsafe { write_out(out_count, count) },
            Err(_) => status::ERROR,
        }
    })
}

extern "C" fn ffi_trigger_backup(
    player: Uuid,
    player_name: Str,
    reason: Str,
    out_id: *mut i64,
) -> Status {
    catch_status_logged("invrestore.trigger_backup", || {
        // SAFETY: Caller supplies valid `Str` slices for the duration of the FFI call.
        let Ok(name_str) = (unsafe { read_str(player_name) }) else {
            return status::INVALID_ARGUMENT;
        };
        // SAFETY: Same as above.
        let Ok(reason_str) = (unsafe { read_str(reason) }) else {
            return status::INVALID_ARGUMENT;
        };
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        let uuid_str = format_abi_uuid(player);
        let canonical_reason = if reason_str.trim().is_empty() {
            "API".to_owned()
        } else {
            reason_str.trim().to_ascii_uppercase()
        };
        let name = if name_str.is_empty() {
            "unknown"
        } else {
            name_str
        };
        let input = NewBackup {
            player_uuid: &uuid_str,
            player_name: name,
            reason: &canonical_reason,
            world: "unknown",
            x: 0.0,
            y: 0.0,
            z: 0.0,
            level: 0,
            xp: 0.0,
            contents: &[],
            armor: &[],
            offhand: &[],
            ender: &[],
            created_at: now_epoch_secs(),
        };
        match state.storage.insert_backup(&input) {
            Ok(id) => {
                if !out_id.is_null() {
                    // SAFETY: Checked non-null above.
                    unsafe {
                        let _ = write_out(out_id, id);
                    }
                }
                status::OK
            }
            Err(_) => status::ERROR,
        }
    })
}
