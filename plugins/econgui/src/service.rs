//! Versioned `#[repr(C)]` C-ABI service `econgui.v1` published via `abi_support::service`.
//!
//! Allows sibling plugins (`shopgui`, `safetrade`, `vaultcore`, etc.) to record economy
//! transactions into the shared `economy_transactions` SQLite WAL table and query its count.

use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status_logged, read_str, uuid_to_bytes, write_out};
use abi_support::service::{self, ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Status, Str, Uuid, status};
use uuid::Uuid as StdUuid;

use crate::storage::TransactionStorage;

/// Registered service name for `econgui`.
pub const SERVICE_ECONGUI_V1: &str = "econgui.v1";

/// Version of the `econgui.v1` C-ABI service table.
pub const SERVICE_VERSION: u32 = 1;

/// Static `#[repr(C)]` vtable exposed as `econgui.v1`.
#[repr(C)]
#[derive(Debug)]
pub struct EconGuiServiceV1 {
    /// Header placed at offset 0 for version/size validation.
    pub header: ServiceHeader,
    /// Logs a transaction for `uuid` with signed `amount`, optional `description`, and `executor`.
    pub log_transaction:
        extern "C" fn(uuid: Uuid, amount: f64, description: Str, executor: Str) -> Status,
    /// Writes the total number of logged transactions into `out_count`.
    pub transaction_count: extern "C" fn(out_count: *mut u64) -> Status,
}

// SAFETY: `EconGuiServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and only
// exposes ABI-safe `extern "C"` function pointers.
unsafe impl ServiceTable for EconGuiServiceV1 {
    const NAME: &'static str = SERVICE_ECONGUI_V1;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

/// Shared runtime backing the stateless C-ABI callbacks.
#[derive(Debug)]
pub struct ServiceBackend {
    /// Persistent `economy_transactions` SQLite WAL storage.
    pub storage: Arc<TransactionStorage>,
}

static GLOBAL_BACKEND: OnceLock<RwLock<Option<Arc<ServiceBackend>>>> = OnceLock::new();

/// Installs or inspired by the global backend serving [`ECONGUI_SERVICE_V1`].
pub fn set_global_backend(backend: Arc<ServiceBackend>) {
    if let Some(cell) = GLOBAL_BACKEND.get() {
        *cell.write() = Some(backend);
    } else {
        let _ = GLOBAL_BACKEND.set(RwLock::new(Some(backend)));
    }
}

/// Clears the global backend reference on plugin disable.
pub fn clear_global_backend() {
    if let Some(cell) = GLOBAL_BACKEND.get() {
        *cell.write() = None;
    }
}

fn current_backend() -> Option<Arc<ServiceBackend>> {
    GLOBAL_BACKEND
        .get()
        .and_then(|cell| cell.read().as_ref().map(Arc::clone))
}

fn to_std_uuid(raw: Uuid) -> StdUuid {
    StdUuid::from_bytes(uuid_to_bytes(raw))
}

/// Static service table registered under `"econgui.v1"`.
pub static ECONGUI_SERVICE_V1: EconGuiServiceV1 = EconGuiServiceV1 {
    header: ServiceHeader::for_table::<EconGuiServiceV1>(SERVICE_VERSION),
    log_transaction: ffi_log_transaction,
    transaction_count: ffi_transaction_count,
};

/// Registers `econgui.v1` with the host service registry.
pub fn provide() -> soulshale_plugin::Result<()> {
    service::provide(&ECONGUI_SERVICE_V1)
}

/// Withdraws `econgui.v1` from the host service registry.
pub fn withdraw() -> soulshale_plugin::Result<()> {
    service::withdraw::<EconGuiServiceV1>()
}

extern "C" fn ffi_log_transaction(
    raw_uuid: Uuid,
    amount: f64,
    description: Str,
    executor: Str,
) -> Status {
    catch_status_logged("econgui.log_transaction", || {
        if !amount.is_finite() {
            return status::INVALID_ARGUMENT;
        }
        // SAFETY: caller provides valid UTF-8 `Str` slices for duration of call.
        let desc = match unsafe { read_str(description) } {
            Ok(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
            Ok(_) => None,
            Err(code) => return code,
        };
        // SAFETY: caller provides valid UTF-8 `Str` slices for duration of call.
        let exec = match unsafe { read_str(executor) } {
            Ok(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
            Ok(_) => None,
            Err(code) => return code,
        };
        let Some(backend) = current_backend() else {
            return status::NOT_FOUND;
        };
        match backend.storage.log_transaction(
            to_std_uuid(raw_uuid),
            amount,
            desc.as_deref(),
            exec.as_deref(),
        ) {
            Ok(_) => status::OK,
            Err(_) => status::ERROR,
        }
    })
}

extern "C" fn ffi_transaction_count(out_count: *mut u64) -> Status {
    catch_status_logged("econgui.transaction_count", || {
        if out_count.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(backend) = current_backend() else {
            return status::NOT_FOUND;
        };
        // SAFETY: checked non-null; caller guarantees valid aligned pointer.
        unsafe { write_out(out_count, backend.storage.transaction_count()) }
    })
}
