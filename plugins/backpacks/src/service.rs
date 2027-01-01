//! Versioned `#[repr(C)]` C-ABI service `backpacks.v1` published via `abi_support::service`.
//!
//! Exposes `backpack_count` and `is_backpack_open` to peer native Rust Soulshale plugins.

use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status_logged, read_str, write_out};
use abi_support::service::{self, ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Status, Str, status};

use crate::storage::BackpackStorage;

/// Registered service name for `backpacks`.
pub const SERVICE_BACKPACKS_V1: &str = "backpacks.v1";

/// Version of the `backpacks.v1` C-ABI service table.
pub const SERVICE_VERSION: u32 = 1;

/// Static `#[repr(C)]` vtable exposed as `backpacks.v1`.
#[repr(C)]
#[derive(Debug)]
pub struct BackpacksServiceV1 {
    /// Header placed at offset 0 for version/size validation.
    pub header: ServiceHeader,
    /// Writes the total number of stored backpacks into `out_count`.
    pub backpack_count: extern "C" fn(out_count: *mut u64) -> Status,
    /// Writes `1` into `out_open` if `backpack_uuid` currently holds an `is_open` lock, else `0`.
    pub is_backpack_open: extern "C" fn(backpack_uuid: Str, out_open: *mut u8) -> Status,
}

// SAFETY: `BackpacksServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and only
// exposes ABI-safe `extern "C"` function pointers.
unsafe impl ServiceTable for BackpacksServiceV1 {
    const NAME: &'static str = SERVICE_BACKPACKS_V1;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

/// Shared runtime backing the stateless C-ABI callbacks.
#[derive(Debug)]
pub struct ServiceBackend {
    /// Persistent backpack SQLite storage.
    pub storage: Arc<BackpackStorage>,
}

static GLOBAL_BACKEND: OnceLock<RwLock<Option<Arc<ServiceBackend>>>> = OnceLock::new();

/// Installs or inspired by the global backend serving [`BACKPACKS_SERVICE_V1`].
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

/// Static service table registered under `"backpacks.v1"`.
pub static BACKPACKS_SERVICE_V1: BackpacksServiceV1 = BackpacksServiceV1 {
    header: ServiceHeader::for_table::<BackpacksServiceV1>(SERVICE_VERSION),
    backpack_count: ffi_backpack_count,
    is_backpack_open: ffi_is_backpack_open,
};

/// Registers `backpacks.v1` with the host service registry.
pub fn provide() -> soulshale_plugin::Result<()> {
    service::provide(&BACKPACKS_SERVICE_V1)
}

/// Withdraws `backpacks.v1` from the host service registry.
pub fn withdraw() -> soulshale_plugin::Result<()> {
    service::withdraw::<BackpacksServiceV1>()
}

extern "C" fn ffi_backpack_count(out_count: *mut u64) -> Status {
    catch_status_logged("backpacks.backpack_count", || {
        if out_count.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(backend) = current_backend() else {
            return status::NOT_FOUND;
        };
        let count = backend.storage.backpack_count() as u64;
        // SAFETY: checked non-null; caller guarantees valid aligned pointer.
        unsafe { write_out(out_count, count) }
    })
}

extern "C" fn ffi_is_backpack_open(backpack_uuid: Str, out_open: *mut u8) -> Status {
    catch_status_logged("backpacks.is_backpack_open", || {
        if out_open.is_null() {
            return status::INVALID_ARGUMENT;
        }
        // SAFETY: caller guarantees valid UTF-8 `Str` bytes for duration of call.
        let id = match unsafe { read_str(backpack_uuid) } {
            Ok(s) => s.trim(),
            Err(code) => return code,
        };
        let Some(backend) = current_backend() else {
            return status::NOT_FOUND;
        };
        let open = match backend.storage.is_open(id) {
            Ok(b) => u8::from(b),
            Err(_) => return status::ERROR,
        };
        // SAFETY: checked non-null; caller guarantees valid aligned pointer.
        unsafe { write_out(out_open, open) }
    })
}
