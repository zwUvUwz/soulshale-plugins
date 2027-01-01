//! Versioned `#[repr(C)]` C-ABI service `glowfx.v1` published via `abi_support::service::provide`.
//!
//! Exports:
//! - `get_glow_mode(player, out_buf)`
//! - `set_glow_mode(player, mode_str)`
//! - `clear_glow(player, out_cleared)`
//! - `active_count(out_count)`

use std::fmt;
use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status_logged, read_str, write_out, write_str_buf};
use abi_support::service::{self, ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Bool, Status, Str, StrBuf, Uuid, status};

use crate::color::GlowMode;
use crate::engine::{GlowEngine, SetGlowOutcome};

/// Canonical service name registered with Soulshale's lifecycle service registry.
pub const SERVICE_GLOWFX_V1: &str = "glowfx.v1";
/// Contract version of `glowfx.v1`.
pub const SERVICE_VERSION: u32 = 1;

/// Shared runtime handle backing the stateless `extern "C"` callbacks.
pub struct GlowServiceState {
    /// Active glow engine.
    pub engine: Arc<GlowEngine>,
    /// Optional hook invoked after a live state mutation (e.g. visual sync or test probe).
    pub on_mutate: Option<Arc<dyn Fn(Uuid) + Send + Sync>>,
}

impl fmt::Debug for GlowServiceState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GlowServiceState")
            .field("active_count", &self.engine.active_count())
            .field("has_on_mutate", &self.on_mutate.is_some())
            .finish()
    }
}

/// Static `#[repr(C)]` vtable exposed as `glowfx.v1`.
#[repr(C)]
#[derive(Debug)]
pub struct GlowFxServiceV1 {
    /// Leading header at offset 0 for ABI version and byte-size validation.
    pub header: ServiceHeader,
    /// Writes the player's active glow mode specification (`"none"`, `"red"`, `"rainbow"`,
    /// `"flashing:aqua"`, `"flashing_rainbow"`) into `out_buf`.
    pub get_glow_mode: unsafe extern "C" fn(player: Uuid, out_buf: *mut StrBuf) -> Status,
    /// Parses `mode_str` (e.g. `"red"`, `"rainbow"`, `"flashing"`, `"flashing:gold"`, `"off"`)
    /// and sets `player`'s glow mode.
    pub set_glow_mode: unsafe extern "C" fn(player: Uuid, mode_str: Str) -> Status,
    /// Clears any active glow for `player`. Writes `1` to `out_cleared` if an active glow was
    /// removed, else `0` (pass null to ignore).
    pub clear_glow: extern "C" fn(player: Uuid, out_cleared: *mut Bool) -> Status,
    /// Writes the number of currently active glowing players to `out_count`.
    pub active_count: extern "C" fn(out_count: *mut u32) -> Status,
}

// SAFETY: `GlowFxServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and contains only
// ABI-safe header data and `extern "C"` function pointers.
unsafe impl ServiceTable for GlowFxServiceV1 {
    const NAME: &'static str = SERVICE_GLOWFX_V1;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

static GLOBAL_STATE: OnceLock<RwLock<Option<Arc<GlowServiceState>>>> = OnceLock::new();

/// Installs or inspired by the runtime state backing [`GLOWFX_SERVICE_V1`].
pub fn set_global_state(state: Arc<GlowServiceState>) {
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

fn current_state() -> Option<Arc<GlowServiceState>> {
    GLOBAL_STATE
        .get()
        .and_then(|cell| cell.read().as_ref().map(Arc::clone))
}

/// Static service table published under `"glowfx.v1"`.
pub static GLOWFX_SERVICE_V1: GlowFxServiceV1 = GlowFxServiceV1 {
    header: ServiceHeader::for_table::<GlowFxServiceV1>(SERVICE_VERSION),
    get_glow_mode: ffi_get_glow_mode,
    set_glow_mode: ffi_set_glow_mode,
    clear_glow: ffi_clear_glow,
    active_count: ffi_active_count,
};

/// Registers `glowfx.v1` with Soulshale's lifecycle service registry.
pub fn provide() -> soulshale_plugin::Result<()> {
    service::provide(&GLOWFX_SERVICE_V1)
}

/// Withdraws `glowfx.v1` from Soulshale's lifecycle service registry.
pub fn withdraw() -> soulshale_plugin::Result<()> {
    service::withdraw::<GlowFxServiceV1>()
}

unsafe extern "C" fn ffi_get_glow_mode(player: Uuid, out_buf: *mut StrBuf) -> Status {
    catch_status_logged("glowfx.get_glow_mode", || {
        if player.is_nil() || out_buf.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        let mode_str = state.engine.get_mode(player).to_spec_string();
        // SAFETY: Null and capacity validation happen inside `write_str_buf`.
        unsafe { write_str_buf(&mode_str, out_buf) }
    })
}

unsafe extern "C" fn ffi_set_glow_mode(player: Uuid, mode_str: Str) -> Status {
    catch_status_logged("glowfx.set_glow_mode", || {
        if player.is_nil() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        // SAFETY: Caller guarantees `mode_str` is valid for reads when non-empty.
        let Ok(raw) = (unsafe { read_str(mode_str) }) else {
            return status::INVALID_ARGUMENT;
        };
        let Some((mode, speed)) = GlowMode::parse_spec(raw) else {
            return status::INVALID_ARGUMENT;
        };
        let existing = state.engine.get_state(player);
        let player_name = existing
            .as_ref()
            .map(|s| s.player_name.clone())
            .unwrap_or_default();
        let world_name = existing
            .as_ref()
            .map(|s| s.world_name.clone())
            .unwrap_or_default();
        let outcome =
            state
                .engine
                .set_mode_in_memory(player, &player_name, &world_name, mode, speed, true);
        if matches!(
            outcome,
            SetGlowOutcome::Updated(_) | SetGlowOutcome::Disabled
        ) && let Some(cb) = &state.on_mutate
        {
            cb(player);
        }
        match outcome {
            SetGlowOutcome::FlashRainbowDisallowed => status::INVALID_ARGUMENT,
            _ => status::OK,
        }
    })
}

extern "C" fn ffi_clear_glow(player: Uuid, out_cleared: *mut Bool) -> Status {
    catch_status_logged("glowfx.clear_glow", || {
        if player.is_nil() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        let existing = state.engine.get_state(player);
        let player_name = existing
            .as_ref()
            .map(|s| s.player_name.clone())
            .unwrap_or_default();
        let world_name = existing
            .as_ref()
            .map(|s| s.world_name.clone())
            .unwrap_or_default();
        let outcome = state.engine.set_mode_in_memory(
            player,
            &player_name,
            &world_name,
            GlowMode::None,
            crate::color::SpeedModifier::Normal,
            true,
        );
        let cleared = matches!(outcome, SetGlowOutcome::Disabled);
        if cleared && let Some(cb) = &state.on_mutate {
            cb(player);
        }
        if !out_cleared.is_null() {
            // SAFETY: `out_cleared` was checked non-null; caller guarantees valid aligned pointer.
            return unsafe { write_out(out_cleared, Bool::from(cleared)) };
        }
        status::OK
    })
}

extern "C" fn ffi_active_count(out_count: *mut u32) -> Status {
    catch_status_logged("glowfx.active_count", || {
        if out_count.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(state) = current_state() else {
            return status::NOT_FOUND;
        };
        let count = u32::try_from(state.engine.active_count()).unwrap_or(u32::MAX);
        // SAFETY: `out_count` was checked non-null; caller guarantees valid aligned pointer.
        unsafe { write_out(out_count, count) }
    })
}
