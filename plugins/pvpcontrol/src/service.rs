//! Versioned `#[repr(C)]` C-ABI service `pvpcontrol.v1` published via `abi_support::service::provide`.
//!
//! Exports:
//! - `is_in_combat(player, out_in_combat)`
//! - `is_pvp_enabled(player, out_enabled)`
//! - `is_newbie(player, out_newbie)`

use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status_logged, write_out};
use abi_support::service::{self, ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Bool, Status, Uuid, status};

use crate::engine::{PvpEngine, now_ms};

/// Canonical service name registered with Soulshale's lifecycle service registry.
pub const SERVICE_PVPCONTROL_V1: &str = "pvpcontrol.v1";
/// Contract version of `pvpcontrol.v1`.
pub const SERVICE_VERSION: u32 = 1;

/// Static `#[repr(C)]` vtable exposed as `pvpcontrol.v1`.
#[repr(C)]
#[derive(Debug)]
pub struct PvpControlServiceV1 {
    /// Must remain at offset 0 for ABI version/size validation.
    pub header: ServiceHeader,
    /// Writes `1` if `player` is currently combat-tagged, else `0`.
    pub is_in_combat: extern "C" fn(player: Uuid, out_in_combat: *mut Bool) -> Status,
    /// Writes `1` if PvP is effectively enabled for `player`, else `0`.
    pub is_pvp_enabled: extern "C" fn(player: Uuid, out_enabled: *mut Bool) -> Status,
    /// Writes `1` if `player` currently has newbie protection, else `0`.
    pub is_newbie: extern "C" fn(player: Uuid, out_newbie: *mut Bool) -> Status,
}

// SAFETY: `PvpControlServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and contains only
// ABI-safe header data and `extern "C"` function pointers.
unsafe impl ServiceTable for PvpControlServiceV1 {
    const NAME: &'static str = SERVICE_PVPCONTROL_V1;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

static GLOBAL_ENGINE: OnceLock<RwLock<Option<Arc<PvpEngine>>>> = OnceLock::new();

/// Installs or inspired by the runtime engine backing [`PVPCONTROL_SERVICE_V1`].
pub fn set_global_engine(engine: Arc<PvpEngine>) {
    if let Some(cell) = GLOBAL_ENGINE.get() {
        *cell.write() = Some(engine);
    } else {
        let _ = GLOBAL_ENGINE.set(RwLock::new(Some(engine)));
    }
}

/// Clears the global engine reference on plugin disable.
pub fn clear_global_engine() {
    if let Some(cell) = GLOBAL_ENGINE.get() {
        *cell.write() = None;
    }
}

fn current_engine() -> Option<Arc<PvpEngine>> {
    GLOBAL_ENGINE
        .get()
        .and_then(|cell| cell.read().as_ref().map(Arc::clone))
}

/// Static service table published under `"pvpcontrol.v1"`.
pub static PVPCONTROL_SERVICE_V1: PvpControlServiceV1 = PvpControlServiceV1 {
    header: ServiceHeader::for_table::<PvpControlServiceV1>(SERVICE_VERSION),
    is_in_combat: ffi_is_in_combat,
    is_pvp_enabled: ffi_is_pvp_enabled,
    is_newbie: ffi_is_newbie,
};

/// Registers `pvpcontrol.v1` with Soulshale's lifecycle service registry.
pub fn provide() -> soulshale_plugin::Result<()> {
    service::provide(&PVPCONTROL_SERVICE_V1)
}

/// Withdraws `pvpcontrol.v1` from Soulshale's lifecycle service registry.
pub fn withdraw() -> soulshale_plugin::Result<()> {
    service::withdraw::<PvpControlServiceV1>()
}

extern "C" fn ffi_is_in_combat(player: Uuid, out_in_combat: *mut Bool) -> Status {
    catch_status_logged("pvpcontrol.is_in_combat", || {
        if player.is_nil() || out_in_combat.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(engine) = current_engine() else {
            return status::NOT_FOUND;
        };
        let active = engine.is_in_combat(player, now_ms());
        // SAFETY: `out_in_combat` checked non-null; caller guarantees valid aligned pointer.
        unsafe { write_out(out_in_combat, Bool::from(active)) }
    })
}

extern "C" fn ffi_is_pvp_enabled(player: Uuid, out_enabled: *mut Bool) -> Status {
    catch_status_logged("pvpcontrol.is_pvp_enabled", || {
        if player.is_nil() || out_enabled.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(engine) = current_engine() else {
            return status::NOT_FOUND;
        };
        let enabled = engine.is_pvp_enabled(player);
        // SAFETY: `out_enabled` checked non-null; caller guarantees valid aligned pointer.
        unsafe { write_out(out_enabled, Bool::from(enabled)) }
    })
}

extern "C" fn ffi_is_newbie(player: Uuid, out_newbie: *mut Bool) -> Status {
    catch_status_logged("pvpcontrol.is_newbie", || {
        if player.is_nil() || out_newbie.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(engine) = current_engine() else {
            return status::NOT_FOUND;
        };
        let newbie = engine.is_newbie(player, now_ms());
        // SAFETY: `out_newbie` checked non-null; caller guarantees valid aligned pointer.
        unsafe { write_out(out_newbie, Bool::from(newbie)) }
    })
}
