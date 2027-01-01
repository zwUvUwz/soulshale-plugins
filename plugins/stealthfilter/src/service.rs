//! Versioned `#[repr(C)]` C-ABI service `stealthfilter.v1` published via `abi_support::service`.
//!
//! Exposes lock-free asymmetric stealth queries and mutations to other native Soulshale plugins
//! (e.g. `tablistpro`, `nametagdisplay`, `menucraft`, `chat`) with zero ProtocolLib overhead:
//! - `can_see(viewer, target, out_can_see)`
//! - `is_hidden(target, out_hidden)`
//! - `set_hidden(target, viewer_or_all, hidden)` (`viewer_or_all == Uuid::NIL` means `ALL`).

use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status_logged, write_out};
use abi_support::service::{self, ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Bool, Status, Uuid, status};

use crate::matrix::StealthMatrix;

/// Canonical service name registered with Soulshale's lifecycle service registry.
pub const SERVICE_STEALTHFILTER_V1: &str = "stealthfilter.v1";
/// Contract version of `stealthfilter.v1`.
pub const SERVICE_VERSION: u32 = 1;

/// Shared runtime handle backing the stateless `extern "C"` callbacks.
pub struct StealthServiceState {
    /// Lock-free asymmetric visibility matrix.
    pub matrix: Arc<StealthMatrix>,
    /// Optional persistence callback invoked after `set_hidden` mutates state.
    pub on_mutate: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl std::fmt::Debug for StealthServiceState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StealthServiceState")
            .field("matrix", &self.matrix)
            .field("has_on_mutate", &self.on_mutate.is_some())
            .finish()
    }
}

/// Static `#[repr(C)]` vtable exposed as `stealthfilter.v1`.
#[repr(C)]
#[derive(Debug)]
pub struct StealthFilterServiceV1 {
    /// Leading header at offset 0 for version & byte-size validation.
    pub header: ServiceHeader,
    /// Writes `1` to `out_can_see` if `viewer` can see `target`, else `0`.
    pub can_see: extern "C" fn(viewer: Uuid, target: Uuid, out_can_see: *mut Bool) -> Status,
    /// Writes `1` to `out_hidden` if `target` is hidden globally or from at least one player, else `0`.
    pub is_hidden: extern "C" fn(target: Uuid, out_hidden: *mut Bool) -> Status,
    /// Sets stealth state for `target` relative to `viewer_or_all` (`Uuid::NIL` => global `ALL`).
    /// Pass `hidden != 0` to hide, `0` to reveal.
    pub set_hidden: extern "C" fn(target: Uuid, viewer_or_all: Uuid, hidden: Bool) -> Status,
}

// SAFETY: `StealthFilterServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and contains
// only ABI-safe `extern "C"` function pointers.
unsafe impl ServiceTable for StealthFilterServiceV1 {
    const NAME: &'static str = SERVICE_STEALTHFILTER_V1;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

static GLOBAL_STATE: OnceLock<RwLock<Option<Arc<StealthServiceState>>>> = OnceLock::new();

/// Installs or inspired by the runtime state backing [`STEALTHFILTER_SERVICE_V1`].
pub fn set_global_state(state: Arc<StealthServiceState>) {
    if let Some(cell) = GLOBAL_STATE.get() {
        *cell.write() = Some(state);
    } else {
        let _ = GLOBAL_STATE.set(RwLock::new(Some(state)));
    }
}

/// Clears the global state on plugin disable.
pub fn clear_global_state() {
    if let Some(cell) = GLOBAL_STATE.get() {
        *cell.write() = None;
    }
}

fn current_state() -> Option<Arc<StealthServiceState>> {
    GLOBAL_STATE
        .get()
        .and_then(|cell| cell.read().as_ref().map(Arc::clone))
}

/// Static service table published under `"stealthfilter.v1"`.
pub static STEALTHFILTER_SERVICE_V1: StealthFilterServiceV1 = StealthFilterServiceV1 {
    header: ServiceHeader::for_table::<StealthFilterServiceV1>(SERVICE_VERSION),
    can_see: ffi_can_see,
    is_hidden: ffi_is_hidden,
    set_hidden: ffi_set_hidden,
};

/// Registers `stealthfilter.v1` with Soulshale's host service registry.
pub fn provide() -> soulshale_plugin::Result<()> {
    service::provide(&STEALTHFILTER_SERVICE_V1)
}

/// Withdraws `stealthfilter.v1` from Soulshale's host service registry.
pub fn withdraw() -> soulshale_plugin::Result<()> {
    service::withdraw::<StealthFilterServiceV1>()
}

extern "C" fn ffi_can_see(viewer: Uuid, target: Uuid, out_can_see: *mut Bool) -> Status {
    catch_status_logged("stealthfilter.can_see", || {
        if out_can_see.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        let visible = Bool::from(state.matrix.can_see_uuid(viewer, target));
        // SAFETY: `out_can_see` was verified non-null; caller supplies valid aligned output pointer.
        unsafe { write_out(out_can_see, visible) }
    })
}

extern "C" fn ffi_is_hidden(target: Uuid, out_hidden: *mut Bool) -> Status {
    catch_status_logged("stealthfilter.is_hidden", || {
        if out_hidden.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        let hidden = Bool::from(state.matrix.is_hidden_uuid(target));
        // SAFETY: `out_hidden` was verified non-null; caller supplies valid aligned output pointer.
        unsafe { write_out(out_hidden, hidden) }
    })
}

extern "C" fn ffi_set_hidden(target: Uuid, viewer_or_all: Uuid, hidden: Bool) -> Status {
    catch_status_logged("stealthfilter.set_hidden", || {
        if target.is_nil() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        let changed = state
            .matrix
            .set_hidden_uuid(target, viewer_or_all, hidden != 0);
        if changed && let Some(cb) = &state.on_mutate {
            cb();
        }
        status::OK
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use abi_support::service::validate_table_header;
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn uid(n: u64) -> Uuid {
        Uuid { hi: 99, lo: n }
    }

    #[test]
    fn stealthfilter_v1_ffi_service_round_trip_and_null_guards() {
        let matrix = Arc::new(StealthMatrix::new(true));
        let alice = uid(1);
        let bob = uid(2);
        let carol = uid(3);
        matrix.register_online_player(alice, "Alice", Some(10), false);
        matrix.register_online_player(bob, "Bob", Some(11), false);
        matrix.register_online_player(carol, "Carol", Some(12), false);

        let mutations = Arc::new(AtomicUsize::new(0));
        let m_cb = Arc::clone(&mutations);
        set_global_state(Arc::new(StealthServiceState {
            matrix: Arc::clone(&matrix),
            on_mutate: Some(Arc::new(move || {
                m_cb.fetch_add(1, Ordering::Relaxed);
            })),
        }));

        let raw_ptr = (&raw const STEALTHFILTER_SERVICE_V1).cast::<c_void>();
        // SAFETY: `STEALTHFILTER_SERVICE_V1` is a valid static `#[repr(C)]` vtable.
        let svc = unsafe { validate_table_header::<StealthFilterServiceV1>(raw_ptr, 1, 1) }
            .expect("valid stealthfilter.v1 service table");

        // Null pointer guards return INVALID_ARGUMENT cleanly.
        assert_eq!(
            (svc.can_see)(bob, alice, ptr::null_mut()),
            status::INVALID_ARGUMENT
        );
        assert_eq!(
            (svc.is_hidden)(alice, ptr::null_mut()),
            status::INVALID_ARGUMENT
        );
        assert_eq!(
            (svc.set_hidden)(Uuid::NIL, bob, 1),
            status::INVALID_ARGUMENT
        );

        // Initially visible.
        let mut can: Bool = 0;
        let mut hidden: Bool = 1;
        assert_eq!((svc.can_see)(bob, alice, &raw mut can), status::OK);
        assert_eq!(can, 1);
        assert_eq!((svc.is_hidden)(alice, &raw mut hidden), status::OK);
        assert_eq!(hidden, 0);

        // Hide Alice from Bob via FFI.
        assert_eq!((svc.set_hidden)(alice, bob, 1), status::OK);
        assert_eq!(mutations.load(Ordering::Relaxed), 1);

        assert_eq!((svc.can_see)(bob, alice, &raw mut can), status::OK);
        assert_eq!(can, 0);
        assert_eq!((svc.can_see)(carol, alice, &raw mut can), status::OK);
        assert_eq!(can, 1);
        assert_eq!((svc.is_hidden)(alice, &raw mut hidden), status::OK);
        assert_eq!(hidden, 1);

        // Hide Alice from ALL (`Uuid::NIL`) via FFI.
        assert_eq!((svc.set_hidden)(alice, Uuid::NIL, 1), status::OK);
        assert_eq!((svc.can_see)(carol, alice, &raw mut can), status::OK);
        assert_eq!(can, 0);

        // Reveal Alice to ALL (`Uuid::NIL`, hidden = 0) via FFI.
        assert_eq!((svc.set_hidden)(alice, Uuid::NIL, 0), status::OK);
        assert_eq!((svc.can_see)(bob, alice, &raw mut can), status::OK);
        assert_eq!(can, 1);
        assert_eq!((svc.is_hidden)(alice, &raw mut hidden), status::OK);
        assert_eq!(hidden, 0);
    }
}
