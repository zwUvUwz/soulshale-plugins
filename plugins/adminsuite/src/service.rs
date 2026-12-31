//! Cross-plugin C-ABI service `adminsuite.v1` and `%cmi_*%` placeholder provider.

use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status_logged, write_out, write_str_buf};
use abi_support::service::{self, ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Bool, Status, StrBuf, Uuid, status};
use soulshale_plugin::services::{self, ServicePriority};

use crate::model::{format_uuid, now_ms};
use crate::state::AdminState;

/// Registered service name for `adminsuite`.
pub const SERVICE_ADMINSUITE_V1: &str = "adminsuite.v1";
/// Contract version for `adminsuite.v1`.
pub const SERVICE_VERSION: u32 = 1;

/// Versioned `#[repr(C)]` service table published under `"adminsuite.v1"`.
#[repr(C)]
#[derive(Debug)]
pub struct AdminSuiteServiceV1 {
    /// Leading header at offset 0 for version and size validation.
    pub header: ServiceHeader,
    /// Writes `1` if `player` is AFK, `0` otherwise.
    pub is_afk: extern "C" fn(player: Uuid, out_afk: *mut Bool) -> Status,
    /// Writes `1` if `player` is vanished, `0` otherwise.
    pub is_vanished: extern "C" fn(player: Uuid, out_vanished: *mut Bool) -> Status,
    /// Writes `1` if `player` is muted, `0` otherwise.
    pub is_muted: extern "C" fn(player: Uuid, out_muted: *mut Bool) -> Status,
    /// Writes `1` if `player` is banned, `0` otherwise.
    pub is_banned: extern "C" fn(player: Uuid, out_banned: *mut Bool) -> Status,
    /// Writes the player's nickname (or username if unset) into `out_buf`.
    pub get_nickname: unsafe extern "C" fn(player: Uuid, out_buf: *mut StrBuf) -> Status,
}

// SAFETY: `AdminSuiteServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and exposes
// only ABI-safe header fields and `extern "C"` function pointers.
unsafe impl ServiceTable for AdminSuiteServiceV1 {
    const NAME: &'static str = SERVICE_ADMINSUITE_V1;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

/// Static service table published under `"adminsuite.v1"`.
pub static ADMINSUITE_SERVICE_V1: AdminSuiteServiceV1 = AdminSuiteServiceV1 {
    header: ServiceHeader::for_table::<AdminSuiteServiceV1>(SERVICE_VERSION),
    is_afk: ffi_is_afk,
    is_vanished: ffi_is_vanished,
    is_muted: ffi_is_muted,
    is_banned: ffi_is_banned,
    get_nickname: ffi_get_nickname,
};

static GLOBAL_STATE: OnceLock<RwLock<Option<Arc<AdminState>>>> = OnceLock::new();

fn bind_state(state: Arc<AdminState>) {
    if let Some(cell) = GLOBAL_STATE.get() {
        *cell.write() = Some(state);
    } else {
        let _ = GLOBAL_STATE.set(RwLock::new(Some(state)));
    }
}

fn clear_state() {
    if let Some(cell) = GLOBAL_STATE.get() {
        *cell.write() = None;
    }
}

fn current_state() -> Option<Arc<AdminState>> {
    GLOBAL_STATE
        .get()
        .and_then(|c| c.read().as_ref().map(Arc::clone))
}

/// Registers `adminsuite.v1`, `%adminsuite_*%` (canonical), and `%cmi_*%` (legacy alias) placeholders.
pub fn register_all(state: Arc<AdminState>) {
    bind_state(Arc::clone(&state));
    if let Err(e) = service::provide(&ADMINSUITE_SERVICE_V1) {
        soulshale_plugin::warn!("adminsuite: failed to provide {SERVICE_ADMINSUITE_V1}: {e}");
    }
    for ns in ["adminsuite", "cmi"] {
        let ph_state = Arc::clone(&state);
        if let Err(e) = services::register_placeholders(
            ns,
            ServicePriority::Highest,
            move |player, params| ph_state.resolve_placeholder(player, params),
        ) {
            soulshale_plugin::warn!("adminsuite: failed to register {ns} placeholders: {e}");
        }
    }
}

/// Withdraws `adminsuite.v1` and unregisters `%adminsuite_*%` / `%cmi_*%` placeholders on disable.
pub fn withdraw_all() {
    let _ = service::withdraw::<AdminSuiteServiceV1>();
    for ns in ["adminsuite", "cmi"] {
        let _ = services::unregister_placeholders(ns);
    }
    clear_state();
}

extern "C" fn ffi_is_afk(player: Uuid, out_afk: *mut Bool) -> Status {
    catch_status_logged("adminsuite.is_afk", || {
        let Some(state) = current_state() else {
            return status::DISABLED;
        };
        let val = Bool::from(state.is_afk(player));
        // SAFETY: Validated non-null inside `write_out`.
        unsafe { write_out(out_afk, val) }
    })
}

extern "C" fn ffi_is_vanished(player: Uuid, out_vanished: *mut Bool) -> Status {
    catch_status_logged("adminsuite.is_vanished", || {
        let Some(state) = current_state() else {
            return status::DISABLED;
        };
        let val = Bool::from(state.is_vanished(player));
        // SAFETY: Validated non-null inside `write_out`.
        unsafe { write_out(out_vanished, val) }
    })
}

extern "C" fn ffi_is_muted(player: Uuid, out_muted: *mut Bool) -> Status {
    catch_status_logged("adminsuite.is_muted", || {
        let Some(state) = current_state() else {
            return status::DISABLED;
        };
        let now = now_ms();
        let muted = if let Some(s) = state.sessions.get(&player.to_u128()) {
            s.is_muted(now)
        } else {
            state
                .storage
                .get_user_by_uuid(&format_uuid(player))
                .ok()
                .flatten()
                .is_some_and(|r| r.active_mute(now).is_some())
        };
        // SAFETY: Validated non-null inside `write_out`.
        unsafe { write_out(out_muted, Bool::from(muted)) }
    })
}

extern "C" fn ffi_is_banned(player: Uuid, out_banned: *mut Bool) -> Status {
    catch_status_logged("adminsuite.is_banned", || {
        let Some(state) = current_state() else {
            return status::DISABLED;
        };
        let now = now_ms();
        let banned = state
            .storage
            .get_user_by_uuid(&format_uuid(player))
            .ok()
            .flatten()
            .is_some_and(|r| r.is_banned(now));
        // SAFETY: Validated non-null inside `write_out`.
        unsafe { write_out(out_banned, Bool::from(banned)) }
    })
}

unsafe extern "C" fn ffi_get_nickname(player: Uuid, out_buf: *mut StrBuf) -> Status {
    catch_status_logged("adminsuite.get_nickname", || {
        let Some(state) = current_state() else {
            return status::DISABLED;
        };
        let nick = if let Some(s) = state.sessions.get(&player.to_u128()) {
            s.nickname.clone().unwrap_or_else(|| s.username.clone())
        } else if let Some(rec) = state
            .storage
            .get_user_by_uuid(&format_uuid(player))
            .ok()
            .flatten()
        {
            rec.nickname.unwrap_or(rec.username)
        } else {
            return status::NOT_FOUND;
        };
        // SAFETY: Caller provides valid StrBuf output slot.
        unsafe { write_str_buf(&nick, out_buf) }
    })
}
