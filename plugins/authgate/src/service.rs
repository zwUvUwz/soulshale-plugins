//! Versioned `#[repr(C)]` C-ABI service `authgate.v1` published via `abi_support::service`.
//!
//! Allows other native Rust plugins (e.g. `menucraft`, `chat`, `skinbridge`) to query whether
//! a player has completed authentication before exposing sensitive UIs or actions.

use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status_logged, uuid_to_bytes, write_out};
use abi_support::service::{self, ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Status, Uuid, status};

use crate::session::SessionManager;
use crate::storage::AuthStorage;

/// Canonical service name for `authgate.v1`.
pub const SERVICE_AUTHGATE_V1: &str = "authgate.v1";
/// Contract version of `authgate.v1`.
pub const SERVICE_VERSION: u32 = 1;

/// Shared runtime handles backing the stateless `extern "C"` callbacks.
#[derive(Debug)]
pub struct AuthServiceState {
    /// Active session tracker.
    pub sessions: Arc<SessionManager>,
    /// Persistent SQLite storage.
    pub storage: Arc<AuthStorage>,
}

/// Static `#[repr(C)]` vtable exposed as `authgate.v1`.
#[repr(C)]
#[derive(Debug)]
pub struct AuthGateServiceV1 {
    /// Leading header at offset 0 for version and byte-size validation.
    pub header: ServiceHeader,
    /// Writes `1` to `out_authenticated` if `uuid` is currently authenticated, else `0`.
    pub is_authenticated: extern "C" fn(uuid: Uuid, out_authenticated: *mut u8) -> Status,
    /// Writes `1` to `out_registered` if `uuid` has an account in `spark_accounts`, else `0`.
    pub is_registered: extern "C" fn(uuid: Uuid, out_registered: *mut u8) -> Status,
    /// Writes the current number of authenticated online players to `out_count`.
    pub authenticated_count: extern "C" fn(out_count: *mut u32) -> Status,
}

// SAFETY: `AuthGateServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and only
// exposes ABI-safe `extern "C"` function pointers.
unsafe impl ServiceTable for AuthGateServiceV1 {
    const NAME: &'static str = SERVICE_AUTHGATE_V1;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

static GLOBAL_STATE: OnceLock<RwLock<Option<Arc<AuthServiceState>>>> = OnceLock::new();

/// Installs or inspired by the state backing [`AUTHGATE_SERVICE_V1`].
pub fn set_global_state(state: Arc<AuthServiceState>) {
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

fn current_state() -> Option<Arc<AuthServiceState>> {
    GLOBAL_STATE
        .get()
        .and_then(|cell| cell.read().as_ref().map(Arc::clone))
}

fn to_uuid(raw: Uuid) -> uuid::Uuid {
    uuid::Uuid::from_bytes(uuid_to_bytes(raw))
}

/// Static service table published under `"authgate.v1"`.
pub static AUTHGATE_SERVICE_V1: AuthGateServiceV1 = AuthGateServiceV1 {
    header: ServiceHeader::for_table::<AuthGateServiceV1>(SERVICE_VERSION),
    is_authenticated: ffi_is_authenticated,
    is_registered: ffi_is_registered,
    authenticated_count: ffi_authenticated_count,
};

/// Registers `authgate.v1` with the Soulshale host service registry.
pub fn provide() -> soulshale_plugin::Result<()> {
    service::provide(&AUTHGATE_SERVICE_V1)
}

/// Withdraws `authgate.v1` from the Soulshale host service registry.
pub fn withdraw() -> soulshale_plugin::Result<()> {
    service::withdraw::<AuthGateServiceV1>()
}

extern "C" fn ffi_is_authenticated(raw_uuid: Uuid, out_authenticated: *mut u8) -> Status {
    catch_status_logged("authgate.is_authenticated", || {
        if out_authenticated.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        let authed = u8::from(state.sessions.is_authenticated(to_uuid(raw_uuid)));
        // SAFETY: `out_authenticated` was verified non-null; caller guarantees valid aligned pointer.
        unsafe { write_out(out_authenticated, authed) }
    })
}

extern "C" fn ffi_is_registered(raw_uuid: Uuid, out_registered: *mut u8) -> Status {
    catch_status_logged("authgate.is_registered", || {
        if out_registered.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        match state.storage.get_by_uuid(to_uuid(raw_uuid)) {
            Ok(opt) => {
                let reg = u8::from(opt.is_some_and(|acc| !acc.requires_registration));
                // SAFETY: `out_registered` was verified non-null; caller guarantees valid aligned pointer.
                unsafe { write_out(out_registered, reg) }
            }
            Err(_) => status::ERROR,
        }
    })
}

extern "C" fn ffi_authenticated_count(out_count: *mut u32) -> Status {
    catch_status_logged("authgate.authenticated_count", || {
        if out_count.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        let count = u32::try_from(state.sessions.authenticated_count()).unwrap_or(u32::MAX);
        // SAFETY: `out_count` was verified non-null; caller guarantees valid aligned pointer.
        unsafe { write_out(out_count, count) }
    })
}
