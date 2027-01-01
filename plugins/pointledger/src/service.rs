//! Versioned `#[repr(C)]` C-ABI service `pointledger.v1` published via `abi_support::service`.
//!
//! Enables `shopgui`, `safetrade`, `menucraft`, and other native Rust plugins to query and mutate
//! standalone `i64` player points atomically without competing for `contract::ECONOMY`.

use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status_logged, uuid_to_bytes, write_out, write_str_buf};
use abi_support::service::{self, SERVICE_POINTLEDGER_V1, ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Status, StrBuf, Uuid, status};

use crate::error::PointLedgerError;
use crate::storage::PointsStorage;

/// Version of the `pointledger.v1` C-ABI service table.
pub const SERVICE_VERSION: u32 = 1;

/// Static `#[repr(C)]` vtable exposed as `pointledger.v1`.
#[repr(C)]
#[derive(Debug)]
pub struct PointLedgerServiceV1 {
    /// Header placed at offset 0 for version/size validation.
    pub header: ServiceHeader,
    /// Reads a player's current points balance (returns `starting_balance` if no row exists).
    pub get_points: extern "C" fn(uuid: Uuid, out_points: *mut i64) -> Status,
    /// Atomically adds `amount > 0` points and writes the new balance to `out_balance` if non-null.
    pub give_points: extern "C" fn(uuid: Uuid, amount: i64, out_balance: *mut i64) -> Status,
    /// Atomically subtracts `amount > 0` points; returns `status::DENIED` on insufficient funds.
    pub take_points: extern "C" fn(uuid: Uuid, amount: i64, out_balance: *mut i64) -> Status,
    /// Atomically sets a player's balance to `amount >= 0`.
    pub set_points: extern "C" fn(uuid: Uuid, amount: i64, out_balance: *mut i64) -> Status,
    /// Atomically resets a player's balance to `0`.
    pub reset_points: extern "C" fn(uuid: Uuid, out_balance: *mut i64) -> Status,
    /// Writes the current cached leaderboard entry count.
    pub leaderboard_len: extern "C" fn(out_len: *mut u32) -> Status,
    /// Writes the 0-based leaderboard entry (`out_uuid`, `out_name`, `out_points`).
    pub leaderboard_entry: extern "C" fn(
        index: u32,
        out_uuid: *mut Uuid,
        out_name: *mut StrBuf,
        out_points: *mut i64,
    ) -> Status,
}

// SAFETY: `PointLedgerServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and only
// exposes ABI-safe `extern "C"` function pointers.
unsafe impl ServiceTable for PointLedgerServiceV1 {
    const NAME: &'static str = SERVICE_POINTLEDGER_V1;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

/// Global storage reference backing the stateless `extern "C"` service callbacks.
static GLOBAL_STORAGE: OnceLock<RwLock<Option<Arc<PointsStorage>>>> = OnceLock::new();

/// Installs or inspired by the storage instance backing [`POINTLEDGER_SERVICE_V1`].
pub fn set_global_storage(storage: Arc<PointsStorage>) {
    if let Some(cell) = GLOBAL_STORAGE.get() {
        *cell.write() = Some(storage);
    } else {
        let _ = GLOBAL_STORAGE.set(RwLock::new(Some(storage)));
    }
}

/// Clears the global storage reference on plugin disable.
pub fn clear_global_storage() {
    if let Some(cell) = GLOBAL_STORAGE.get() {
        *cell.write() = None;
    }
}

fn current_storage() -> Option<Arc<PointsStorage>> {
    GLOBAL_STORAGE
        .get()
        .and_then(|cell| cell.read().as_ref().map(Arc::clone))
}

fn map_error(err: PointLedgerError) -> Status {
    match err {
        PointLedgerError::InvalidAmount
        | PointLedgerError::NegativeAmount
        | PointLedgerError::SelfPay
        | PointLedgerError::BelowMinimumPay { .. }
        | PointLedgerError::InvalidAccountName(_)
        | PointLedgerError::InvalidTableName(_)
        | PointLedgerError::InvalidUuid(_) => status::INVALID_ARGUMENT,
        PointLedgerError::InsufficientFunds { .. } => status::DENIED,
        PointLedgerError::Overflow => status::LIMIT,
        PointLedgerError::AccountNotFound(_) | PointLedgerError::BackupMissing(_) => {
            status::NOT_FOUND
        }
        PointLedgerError::AccountExists(_) => status::DENIED,
        PointLedgerError::SchemaMismatch(_)
        | PointLedgerError::ChecksumMismatch { .. }
        | PointLedgerError::UnsupportedSource(_)
        | PointLedgerError::Database(_)
        | PointLedgerError::Io(_)
        | PointLedgerError::Yaml(_) => status::ERROR,
    }
}

fn to_uuid(raw: Uuid) -> uuid::Uuid {
    uuid::Uuid::from_bytes(uuid_to_bytes(raw))
}

fn from_uuid(id: uuid::Uuid) -> Uuid {
    abi_support::ffi::uuid_from_bytes(*id.as_bytes())
}

/// Static service table registered under `"pointledger.v1"`.
pub static POINTLEDGER_SERVICE_V1: PointLedgerServiceV1 = PointLedgerServiceV1 {
    header: ServiceHeader::for_table::<PointLedgerServiceV1>(SERVICE_VERSION),
    get_points: ffi_get_points,
    give_points: ffi_give_points,
    take_points: ffi_take_points,
    set_points: ffi_set_points,
    reset_points: ffi_reset_points,
    leaderboard_len: ffi_leaderboard_len,
    leaderboard_entry: ffi_leaderboard_entry,
};

/// Registers `pointledger.v1` with the host service registry.
pub fn provide() -> soulshale_plugin::Result<()> {
    service::provide(&POINTLEDGER_SERVICE_V1)
}

/// Withdraws `pointledger.v1` from the host service registry.
pub fn withdraw() -> soulshale_plugin::Result<()> {
    service::withdraw::<PointLedgerServiceV1>()
}

extern "C" fn ffi_get_points(raw_uuid: Uuid, out_points: *mut i64) -> Status {
    catch_status_logged("pointledger.get_points", || {
        if out_points.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(storage) = current_storage() else {
            return status::NOT_FOUND;
        };
        match storage.get_points(to_uuid(raw_uuid)) {
            // SAFETY: checked non-null; caller guarantees valid aligned `out_points`.
            Ok(balance) => unsafe { write_out(out_points, balance) },
            Err(e) => map_error(e),
        }
    })
}

extern "C" fn ffi_give_points(raw_uuid: Uuid, amount: i64, out_balance: *mut i64) -> Status {
    catch_status_logged("pointledger.give_points", || {
        let Some(storage) = current_storage() else {
            return status::NOT_FOUND;
        };
        match storage.give(to_uuid(raw_uuid), None, amount, None, "pointledger.v1 give") {
            Ok(balance) => {
                if !out_balance.is_null() {
                    // SAFETY: checked non-null; caller guarantees valid aligned pointer.
                    return unsafe { write_out(out_balance, balance) };
                }
                status::OK
            }
            Err(e) => map_error(e),
        }
    })
}

extern "C" fn ffi_take_points(raw_uuid: Uuid, amount: i64, out_balance: *mut i64) -> Status {
    catch_status_logged("pointledger.take_points", || {
        let Some(storage) = current_storage() else {
            return status::NOT_FOUND;
        };
        match storage.take(to_uuid(raw_uuid), None, amount, None, "pointledger.v1 take") {
            Ok(balance) => {
                if !out_balance.is_null() {
                    // SAFETY: checked non-null; caller guarantees valid aligned pointer.
                    return unsafe { write_out(out_balance, balance) };
                }
                status::OK
            }
            Err(e) => map_error(e),
        }
    })
}

extern "C" fn ffi_set_points(raw_uuid: Uuid, amount: i64, out_balance: *mut i64) -> Status {
    catch_status_logged("pointledger.set_points", || {
        let Some(storage) = current_storage() else {
            return status::NOT_FOUND;
        };
        match storage.set(to_uuid(raw_uuid), None, amount, None, "pointledger.v1 set") {
            Ok(balance) => {
                if !out_balance.is_null() {
                    // SAFETY: checked non-null; caller guarantees valid aligned pointer.
                    return unsafe { write_out(out_balance, balance) };
                }
                status::OK
            }
            Err(e) => map_error(e),
        }
    })
}

extern "C" fn ffi_reset_points(raw_uuid: Uuid, out_balance: *mut i64) -> Status {
    catch_status_logged("pointledger.reset_points", || {
        let Some(storage) = current_storage() else {
            return status::NOT_FOUND;
        };
        match storage.reset(to_uuid(raw_uuid), None, None, "pointledger.v1 reset") {
            Ok(balance) => {
                if !out_balance.is_null() {
                    // SAFETY: checked non-null; caller guarantees valid aligned pointer.
                    return unsafe { write_out(out_balance, balance) };
                }
                status::OK
            }
            Err(e) => map_error(e),
        }
    })
}

extern "C" fn ffi_leaderboard_len(out_len: *mut u32) -> Status {
    catch_status_logged("pointledger.leaderboard_len", || {
        if out_len.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(storage) = current_storage() else {
            return status::NOT_FOUND;
        };
        match storage.leaderboard() {
            Ok(entries) => {
                let len = u32::try_from(entries.len()).unwrap_or(u32::MAX);
                // SAFETY: checked non-null; caller guarantees valid aligned pointer.
                unsafe { write_out(out_len, len) }
            }
            Err(e) => map_error(e),
        }
    })
}

extern "C" fn ffi_leaderboard_entry(
    index: u32,
    out_uuid: *mut Uuid,
    out_name: *mut StrBuf,
    out_points: *mut i64,
) -> Status {
    catch_status_logged("pointledger.leaderboard_entry", || {
        let Some(storage) = current_storage() else {
            return status::NOT_FOUND;
        };
        let entries = match storage.leaderboard() {
            Ok(e) => e,
            Err(e) => return map_error(e),
        };
        let Some(entry) = entries.get(index as usize) else {
            return status::NOT_FOUND;
        };

        if !out_name.is_null() {
            // SAFETY: checked non-null; `write_str_buf` validates buffer capacity and pointer.
            let code = unsafe { write_str_buf(&entry.username, out_name) };
            if code != status::OK {
                return code;
            }
        }
        if !out_uuid.is_null() {
            // SAFETY: checked non-null; caller guarantees valid aligned pointer.
            let code = unsafe { write_out(out_uuid, from_uuid(entry.uuid)) };
            if code != status::OK {
                return code;
            }
        }
        if !out_points.is_null() {
            // SAFETY: checked non-null; caller guarantees valid aligned pointer.
            let code = unsafe { write_out(out_points, entry.points) };
            if code != status::OK {
                return code;
            }
        }
        status::OK
    })
}
