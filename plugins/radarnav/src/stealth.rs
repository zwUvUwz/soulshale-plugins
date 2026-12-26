//! Optional read-only integration with `stealthfilter.v1` so vanished/hidden players are never
//! exposed in the Radar player list, find GUI, or compass HUD.

use abi_support::service::{self, ServiceHeader, ServiceTable};
use soulshale_plugin::abi::{Bool, Status, Uuid, status};

/// Canonical service name exported by `stealthfilter`.
const SERVICE_STEALTHFILTER_V1: &str = "stealthfilter.v1";
const SERVICE_VERSION: u32 = 1;

/// Read-only projection of `stealthfilter.v1` matching `plugins/stealthfilter/src/service.rs`.
#[repr(C)]
#[derive(Debug)]
struct StealthFilterServiceV1 {
    header: ServiceHeader,
    can_see: extern "C" fn(viewer: Uuid, target: Uuid, out_can_see: *mut Bool) -> Status,
    is_hidden: extern "C" fn(target: Uuid, out_hidden: *mut Bool) -> Status,
    _set_hidden: extern "C" fn(target: Uuid, viewer_or_all: Uuid, hidden: Bool) -> Status,
}

// SAFETY: Layout matches `stealthfilter.v1` (`ServiceHeader` at offset 0 followed by three
// `extern "C"` function pointers).
unsafe impl ServiceTable for StealthFilterServiceV1 {
    const NAME: &'static str = SERVICE_STEALTHFILTER_V1;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

/// Returns `true` if `viewer` is permitted to see `target`.
///
/// Defaults to `true` when `stealthfilter` is not loaded or returns an error.
#[must_use]
pub fn can_see(viewer: Uuid, target: Uuid) -> bool {
    if viewer.to_u128() == target.to_u128() {
        return true;
    }
    // SAFETY: `StealthFilterServiceV1` is a `#[repr(C)]` projection matching the exact v1 ABI
    // contract registered under `"stealthfilter.v1"`.
    let Some(svc) = (unsafe {
        service::find_named::<StealthFilterServiceV1>(SERVICE_STEALTHFILTER_V1, SERVICE_VERSION)
    })
    .ok()
    .flatten() else {
        return true;
    };
    let mut visible: Bool = 1;
    let st = (svc.can_see)(viewer, target, &raw mut visible);
    if st == status::OK {
        visible != 0
    } else {
        true
    }
}

/// Returns `true` if `target` is currently hidden globally or from anyone.
#[must_use]
pub fn is_hidden(target: Uuid) -> bool {
    // SAFETY: `StealthFilterServiceV1` is a `#[repr(C)]` projection matching the exact v1 ABI
    // contract registered under `"stealthfilter.v1"`.
    let Some(svc) = (unsafe {
        service::find_named::<StealthFilterServiceV1>(SERVICE_STEALTHFILTER_V1, SERVICE_VERSION)
    })
    .ok()
    .flatten() else {
        return false;
    };
    let mut hidden: Bool = 0;
    let st = (svc.is_hidden)(target, &raw mut hidden);
    st == status::OK && hidden != 0
}
