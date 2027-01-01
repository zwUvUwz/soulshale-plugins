//! Versioned `#[repr(C)]` C-ABI service `sitpose.v1` published via `abi_support::service::provide`.
//!
//! Exports:
//! - `is_sitting(player, out_bool)`
//! - `is_crawling(player, out_bool)`
//! - `is_posing(player, out_bool)`

use std::fmt;
use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status_logged, write_out};
use abi_support::service::{self, ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Bool, Status, Uuid, status};

use crate::engine::SitPoseEngine;

/// Canonical service name registered with Soulshale's lifecycle service registry.
pub const SERVICE_SITPOSE_V1: &str = "sitpose.v1";
/// Contract version of `sitpose.v1`.
pub const SERVICE_VERSION: u32 = 1;

/// Shared runtime state backing the stateless `extern "C"` callbacks.
pub struct SitPoseServiceState {
    /// Active engine instance.
    pub engine: Arc<SitPoseEngine>,
}

impl fmt::Debug for SitPoseServiceState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SitPoseServiceState")
            .field("stats", &self.engine.stats())
            .finish()
    }
}

/// Static `#[repr(C)]` vtable exposed as `sitpose.v1`.
#[repr(C)]
#[derive(Debug)]
pub struct SitPoseServiceV1 {
    /// Leading header at offset 0 for ABI version and byte-size validation.
    pub header: ServiceHeader,
    /// Writes `1` to `out_bool` if `player` is currently sitting (block/ground/player-sit), else `0`.
    pub is_sitting: unsafe extern "C" fn(player: Uuid, out_bool: *mut Bool) -> Status,
    /// Writes `1` to `out_bool` if `player` is currently crawling, else `0`.
    pub is_crawling: unsafe extern "C" fn(player: Uuid, out_bool: *mut Bool) -> Status,
    /// Writes `1` to `out_bool` if `player` is currently posing (`/lay`, `/bellyflop`, `/spin`), else `0`.
    pub is_posing: unsafe extern "C" fn(player: Uuid, out_bool: *mut Bool) -> Status,
}

// SAFETY: `SitPoseServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and contains only
// ABI-safe header data and `extern "C"` function pointers.
unsafe impl ServiceTable for SitPoseServiceV1 {
    const NAME: &'static str = SERVICE_SITPOSE_V1;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

static GLOBAL_STATE: OnceLock<RwLock<Option<Arc<SitPoseServiceState>>>> = OnceLock::new();

/// Installs or inspired by the runtime state backing [`SITPOSE_SERVICE_V1`].
pub fn set_global_state(state: Arc<SitPoseServiceState>) {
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

fn current_state() -> Option<Arc<SitPoseServiceState>> {
    GLOBAL_STATE
        .get()
        .and_then(|cell| cell.read().as_ref().map(Arc::clone))
}

/// Static service table published under `"sitpose.v1"`.
pub static SITPOSE_SERVICE_V1: SitPoseServiceV1 = SitPoseServiceV1 {
    header: ServiceHeader::for_table::<SitPoseServiceV1>(SERVICE_VERSION),
    is_sitting: ffi_is_sitting,
    is_crawling: ffi_is_crawling,
    is_posing: ffi_is_posing,
};

/// Registers `sitpose.v1` with Soulshale's lifecycle service registry.
pub fn provide() -> soulshale_plugin::Result<()> {
    service::provide(&SITPOSE_SERVICE_V1)
}

/// Withdraws `sitpose.v1` from Soulshale's lifecycle service registry.
pub fn withdraw() -> soulshale_plugin::Result<()> {
    service::withdraw::<SitPoseServiceV1>()
}

unsafe extern "C" fn ffi_is_sitting(player: Uuid, out_bool: *mut Bool) -> Status {
    catch_status_logged("sitpose.is_sitting", || {
        if player.to_u128() == 0 || out_bool.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        let value = Bool::from(state.engine.is_sitting(player));
        // SAFETY: `out_bool` was checked for null above.
        unsafe { write_out(out_bool, value) }
    })
}

unsafe extern "C" fn ffi_is_crawling(player: Uuid, out_bool: *mut Bool) -> Status {
    catch_status_logged("sitpose.is_crawling", || {
        if player.to_u128() == 0 || out_bool.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        let value = Bool::from(state.engine.is_crawling(player));
        // SAFETY: `out_bool` was checked for null above.
        unsafe { write_out(out_bool, value) }
    })
}

unsafe extern "C" fn ffi_is_posing(player: Uuid, out_bool: *mut Bool) -> Status {
    catch_status_logged("sitpose.is_posing", || {
        if player.to_u128() == 0 || out_bool.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        let value = Bool::from(state.engine.is_posing(player));
        // SAFETY: `out_bool` was checked for null above.
        unsafe { write_out(out_bool, value) }
    })
}
