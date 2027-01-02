//! Versioned `#[repr(C)]` C-ABI service `morphdisguise.v1` published via `abi_support::service`.
//!
//! Exports:
//! - `is_disguised(target, out_disguised)`
//! - `disguise_type(target, out_buf)`
//! - `set_disguise(target, spec_str)`
//! - `undisguise(target, out_removed)`

use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status_logged, read_str, write_out, write_str_buf};
use abi_support::service::{self, ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Bool, Status, Str, StrBuf, Uuid, status};

use crate::config::MorphConfig;
use crate::disguise::{DisguiseRegistry, ParseBounds, parse_disguise_spec};

/// Canonical service name registered with Soulshale's lifecycle service registry.
pub const SERVICE_MORPHDISGUISE_V1: &str = "morphdisguise.v1";
/// Contract version of `morphdisguise.v1`.
pub const SERVICE_VERSION: u32 = 1;

/// Shared runtime handle backing the stateless `extern "C"` callbacks.
pub struct MorphServiceState {
    /// Active disguise registry.
    pub registry: Arc<DisguiseRegistry>,
    /// Shared configuration handle.
    pub config: Arc<RwLock<Arc<MorphConfig>>>,
    /// Optional callback invoked when `set_disguise` or `undisguise` mutates state.
    pub on_mutate: Option<Arc<dyn Fn(Uuid) + Send + Sync>>,
}

impl std::fmt::Debug for MorphServiceState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MorphServiceState")
            .field("active_count", &self.registry.active_count())
            .field("has_on_mutate", &self.on_mutate.is_some())
            .finish()
    }
}

/// Static `#[repr(C)]` vtable exposed as `morphdisguise.v1`.
#[repr(C)]
#[derive(Debug)]
pub struct MorphDisguiseServiceV1 {
    /// Leading header at offset 0 for version & byte-size validation.
    pub header: ServiceHeader,
    /// Writes `1` to `out_disguised` if `target` has an active disguise, else `0`.
    pub is_disguised: extern "C" fn(target: Uuid, out_disguised: *mut Bool) -> Status,
    /// Writes the active disguise short name (e.g. `zombie`, `player:Notch`) into `out_buf`.
    /// Returns `NOT_FOUND` when `target` is not disguised.
    pub disguise_type: unsafe extern "C" fn(target: Uuid, out_buf: *mut StrBuf) -> Status,
    /// Parses `spec_str` (e.g. `"zombie setBaby"`) and applies it to `target`.
    pub set_disguise: unsafe extern "C" fn(target: Uuid, spec_str: Str) -> Status,
    /// Removes any active disguise on `target`. Writes `1` to `out_removed` if one was removed
    /// (optional — pass null to ignore).
    pub undisguise: extern "C" fn(target: Uuid, out_removed: *mut Bool) -> Status,
}

// SAFETY: `MorphDisguiseServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and contains
// only ABI-safe `extern "C"` function pointers.
unsafe impl ServiceTable for MorphDisguiseServiceV1 {
    const NAME: &'static str = SERVICE_MORPHDISGUISE_V1;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

static GLOBAL_STATE: OnceLock<RwLock<Option<Arc<MorphServiceState>>>> = OnceLock::new();

/// Installs or inspired by the runtime state backing [`MORPHDISGUISE_SERVICE_V1`].
pub fn set_global_state(state: Arc<MorphServiceState>) {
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

fn current_state() -> Option<Arc<MorphServiceState>> {
    GLOBAL_STATE
        .get()
        .and_then(|cell| cell.read().as_ref().map(Arc::clone))
}

/// Static service table published under `"morphdisguise.v1"`.
pub static MORPHDISGUISE_SERVICE_V1: MorphDisguiseServiceV1 = MorphDisguiseServiceV1 {
    header: ServiceHeader::for_table::<MorphDisguiseServiceV1>(SERVICE_VERSION),
    is_disguised: ffi_is_disguised,
    disguise_type: ffi_disguise_type,
    set_disguise: ffi_set_disguise,
    undisguise: ffi_undisguise,
};

/// Registers `morphdisguise.v1` with Soulshale's host service registry.
pub fn provide() -> soulshale_plugin::Result<()> {
    service::provide(&MORPHDISGUISE_SERVICE_V1)
}

/// Withdraws `morphdisguise.v1` from Soulshale's host service registry.
pub fn withdraw() -> soulshale_plugin::Result<()> {
    service::withdraw::<MorphDisguiseServiceV1>()
}

extern "C" fn ffi_is_disguised(target: Uuid, out_disguised: *mut Bool) -> Status {
    catch_status_logged("morphdisguise.is_disguised", || {
        if out_disguised.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        let active = Bool::from(state.registry.is_disguised(target));
        // SAFETY: `out_disguised` was verified non-null; caller guarantees valid aligned pointer.
        unsafe { write_out(out_disguised, active) }
    })
}

unsafe extern "C" fn ffi_disguise_type(target: Uuid, out_buf: *mut StrBuf) -> Status {
    catch_status_logged("morphdisguise.disguise_type", || {
        if out_buf.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        let Some(spec) = state.registry.get_disguise(target) else {
            return status::NOT_FOUND;
        };
        let label = spec.display_label();
        // SAFETY: Null and capacity checks happen inside `write_str_buf`.
        unsafe { write_str_buf(&label, out_buf) }
    })
}

unsafe extern "C" fn ffi_set_disguise(target: Uuid, spec_str: Str) -> Status {
    catch_status_logged("morphdisguise.set_disguise", || {
        if target.is_nil() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        // SAFETY: Caller guarantees `spec_str` is valid for reads when non-empty.
        let Ok(raw) = (unsafe { read_str(spec_str) }) else {
            return status::INVALID_ARGUMENT;
        };
        let cfg = state.config.read().clone();
        let bounds = ParseBounds {
            disable_invisibility: false,
            min_scale: cfg.commands.min_scale,
            max_scale: cfg.commands.max_scale,
        };
        let presets = state.registry.presets();
        let parsed = crate::custom::try_parse_custom_disguise(
            raw,
            &cfg.runtime.custom_models,
            bounds,
            cfg.main.random_uuids,
            target,
        )
        .unwrap_or_else(|| {
            parse_disguise_spec(raw, &presets, bounds, cfg.main.random_uuids, target)
        });
        let Ok(spec) = parsed else {
            return status::INVALID_ARGUMENT;
        };
        state.registry.set_disguise(target, None, spec);
        if let Some(cb) = &state.on_mutate {
            cb(target);
        }
        status::OK
    })
}

extern "C" fn ffi_undisguise(target: Uuid, out_removed: *mut Bool) -> Status {
    catch_status_logged("morphdisguise.undisguise", || {
        if target.is_nil() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        let removed = state.registry.remove_disguise(target).is_some();
        if removed && let Some(cb) = &state.on_mutate {
            cb(target);
        }
        if !out_removed.is_null() {
            // SAFETY: `out_removed` was verified non-null; caller guarantees valid aligned pointer.
            return unsafe { write_out(out_removed, Bool::from(removed)) };
        }
        status::OK
    })
}
