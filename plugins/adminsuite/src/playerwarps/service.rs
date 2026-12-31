//! Versioned `playerwarps.v1` C-ABI service table (`abi_support::service::provide`)
//! and `axplayerwarps` placeholder provider (`%axplayerwarps_*%`).

use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status_logged, read_str, write_out, write_str_buf};
use abi_support::service::{self, ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Bool, Status, Str, StrBuf, Uuid, status};
use soulshale_plugin::services::{self, ServicePriority};
use soulshale_plugin::Player;

use super::PluginState;
use super::model::{format_uuid, resolve_warp_limit};

/// Service name registered in Soulshale's lifecycle registry.
pub const SERVICE_PLAYERWARPS_V1: &str = "playerwarps.v1";
/// Contract version for `playerwarps.v1`.
pub const SERVICE_VERSION: u32 = 1;

/// `#[repr(C)]` service table exposed under `"playerwarps.v1"`.
#[repr(C)]
#[derive(Debug)]
pub struct PlayerWarpsServiceV1 {
    /// Leading header at offset 0 for version and size validation.
    pub header: ServiceHeader,
    /// Writes total number of player warps into `out_count`.
    pub total_warps: extern "C" fn(out_count: *mut u32) -> Status,
    /// Writes number of warps owned by `owner` into `out_count`.
    pub player_warp_count: extern "C" fn(owner: Uuid, out_count: *mut u32) -> Status,
    /// Writes `1` if a warp named `name` exists, `0` otherwise.
    pub warp_exists: unsafe extern "C" fn(name: Str, out_exists: *mut Bool) -> Status,
    /// Writes JSON metadata for warp `name` into `out_json` (`NOT_FOUND` if missing).
    pub get_warp_info: unsafe extern "C" fn(name: Str, out_json: *mut StrBuf) -> Status,
    /// Writes destination world and coordinates for warp `name` (`NOT_FOUND` if missing).
    pub get_warp_location: unsafe extern "C" fn(
        name: Str,
        out_world: *mut StrBuf,
        out_x: *mut f64,
        out_y: *mut f64,
        out_z: *mut f64,
        out_yaw: *mut f32,
        out_pitch: *mut f32,
    ) -> Status,
}

// SAFETY: `PlayerWarpsServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and exposes
// only ABI-safe header fields and `extern "C"` function pointers.
unsafe impl ServiceTable for PlayerWarpsServiceV1 {
    const NAME: &'static str = SERVICE_PLAYERWARPS_V1;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

/// Static service table published under `"playerwarps.v1"`.
pub static PLAYERWARPS_SERVICE_V1: PlayerWarpsServiceV1 = PlayerWarpsServiceV1 {
    header: ServiceHeader::for_table::<PlayerWarpsServiceV1>(SERVICE_VERSION),
    total_warps: ffi_total_warps,
    player_warp_count: ffi_player_warp_count,
    warp_exists: ffi_warp_exists,
    get_warp_info: ffi_get_warp_info,
    get_warp_location: ffi_get_warp_location,
};

static GLOBAL_STATE: OnceLock<RwLock<Option<Arc<PluginState>>>> = OnceLock::new();

/// Binds the live [`PluginState`] for C-ABI service callbacks.
pub fn set_global_state(state: Arc<PluginState>) {
    if let Some(cell) = GLOBAL_STATE.get() {
        *cell.write() = Some(state);
    } else {
        let _ = GLOBAL_STATE.set(RwLock::new(Some(state)));
    }
}

/// Clears the global state pointer on plugin disable.
pub fn clear_global_state() {
    if let Some(cell) = GLOBAL_STATE.get() {
        *cell.write() = None;
    }
}

fn current_state() -> Option<Arc<PluginState>> {
    GLOBAL_STATE
        .get()
        .and_then(|c| c.read().as_ref().map(Arc::clone))
}

/// Registers `playerwarps.v1`, `%playerwarps_*%` (canonical), and `%axplayerwarps_*%` (legacy alias).
pub fn register_all(state: Arc<PluginState>) {
    set_global_state(Arc::clone(&state));
    if let Err(e) = service::provide(&PLAYERWARPS_SERVICE_V1) {
        soulshale_plugin::warn!("playerwarps: failed to provide playerwarps.v1: {e}");
    }
    for ns in ["playerwarps", "axplayerwarps"] {
        let ph_state = Arc::clone(&state);
        if let Err(e) = services::register_placeholders(
            ns,
            ServicePriority::Highest,
            move |player, params| resolve_placeholder(&ph_state, player, params),
        ) {
            soulshale_plugin::warn!("playerwarps: failed to register {ns} placeholders: {e}");
        }
    }
}

/// Withdraws `playerwarps.v1` and unregisters placeholders on disable.
pub fn withdraw_all() {
    let _ = service::withdraw::<PlayerWarpsServiceV1>();
    for ns in ["playerwarps", "axplayerwarps"] {
        let _ = services::unregister_placeholders(ns);
    }
    clear_global_state();
}

/// Resolves `%axplayerwarps_<params>%` placeholders.
#[must_use]
pub fn resolve_placeholder(
    state: &PluginState,
    player: Option<Uuid>,
    params: &str,
) -> Option<String> {
    let lower = params.trim().to_ascii_lowercase();
    match lower.as_str() {
        "total_warps" | "warps_total" => {
            let count = state.storage.total_warp_count().unwrap_or(0);
            return Some(count.to_string());
        }
        "warps" | "my_warps" => {
            let p = player?;
            let count = state.storage.player_warp_count(&format_uuid(p)).unwrap_or(0);
            return Some(count.to_string());
        }
        "warps_limit" | "limit" => {
            let p = player?;
            let default_limit = state.bundle.read().config.default_warp_limit;
            let limit = resolve_warp_limit(
                |node| Player::new(p).has_permission(node).unwrap_or(false),
                default_limit,
            );
            return Some(limit.map_or_else(|| "∞".to_owned(), |n| n.to_string()));
        }
        "favorites" | "favorite_warps" => {
            let p = player?;
            let count = state
                .storage
                .player_favorite_count(&format_uuid(p))
                .unwrap_or(0);
            return Some(count.to_string());
        }
        _ => {}
    }

    let case_sensitive = state.bundle.read().config.warp_naming.case_sensitive;
    if let Some(warp_name) = params.strip_prefix("visits_") {
        return match state.storage.get_warp_by_name(warp_name, case_sensitive).ok().flatten() {
            Some(w) => Some(w.visits.to_string()),
            None => Some(state.bundle.read().lang.placeholders.warp_not_found.clone()),
        };
    }
    if let Some(warp_name) = params.strip_prefix("owner_") {
        return match state.storage.get_warp_by_name(warp_name, case_sensitive).ok().flatten() {
            Some(w) => Some(w.owner_name),
            None => Some(state.bundle.read().lang.placeholders.warp_not_found.clone()),
        };
    }
    if let Some(warp_name) = params.strip_prefix("rating_") {
        return match state
            .storage
            .get_warp_view_by_name(warp_name, case_sensitive)
            .ok()
            .flatten()
        {
            Some(v) => Some(format!("{:.1}", v.stats.rating_avg)),
            None => Some(state.bundle.read().lang.placeholders.warp_not_found.clone()),
        };
    }
    None
}

extern "C" fn ffi_total_warps(out_count: *mut u32) -> Status {
    catch_status_logged("playerwarps.total_warps", || {
        let Some(state) = current_state() else {
            return status::DISABLED;
        };
        match state.storage.total_warp_count() {
            // SAFETY: null pointer checked inside `write_out`.
            Ok(count) => unsafe { write_out(out_count, count) },
            Err(_) => status::ERROR,
        }
    })
}

extern "C" fn ffi_player_warp_count(owner: Uuid, out_count: *mut u32) -> Status {
    catch_status_logged("playerwarps.player_warp_count", || {
        let Some(state) = current_state() else {
            return status::DISABLED;
        };
        match state.storage.player_warp_count(&format_uuid(owner)) {
            // SAFETY: null pointer checked inside `write_out`.
            Ok(count) => unsafe { write_out(out_count, count) },
            Err(_) => status::ERROR,
        }
    })
}

unsafe extern "C" fn ffi_warp_exists(name: Str, out_exists: *mut Bool) -> Status {
    catch_status_logged("playerwarps.warp_exists", || {
        let Some(state) = current_state() else {
            return status::DISABLED;
        };
        // SAFETY: Caller passes valid ABI `Str` for the duration of this call.
        let Ok(name_s) = (unsafe { read_str(name) }) else {
            return status::INVALID_ARGUMENT;
        };
        let cs = state.bundle.read().config.warp_naming.case_sensitive;
        match state.storage.get_warp_by_name(name_s, cs) {
            // SAFETY: null pointer checked inside `write_out`.
            Ok(opt) => unsafe { write_out(out_exists, Bool::from(opt.is_some())) },
            Err(_) => status::ERROR,
        }
    })
}

unsafe extern "C" fn ffi_get_warp_info(name: Str, out_json: *mut StrBuf) -> Status {
    catch_status_logged("playerwarps.get_warp_info", || {
        let Some(state) = current_state() else {
            return status::DISABLED;
        };
        // SAFETY: Caller passes valid ABI `Str` for the duration of this call.
        let Ok(name_s) = (unsafe { read_str(name) }) else {
            return status::INVALID_ARGUMENT;
        };
        let cs = state.bundle.read().config.warp_naming.case_sensitive;
        let Ok(Some(view)) = state.storage.get_warp_view_by_name(name_s, cs) else {
            return status::NOT_FOUND;
        };
        let Ok(json) = serde_json::to_string(&view) else {
            return status::ERROR;
        };
        // SAFETY: null & capacity checked inside `write_str_buf`.
        unsafe { write_str_buf(&json, out_json) }
    })
}

unsafe extern "C" fn ffi_get_warp_location(
    name: Str,
    out_world: *mut StrBuf,
    out_x: *mut f64,
    out_y: *mut f64,
    out_z: *mut f64,
    out_yaw: *mut f32,
    out_pitch: *mut f32,
) -> Status {
    catch_status_logged("playerwarps.get_warp_location", || {
        let Some(state) = current_state() else {
            return status::DISABLED;
        };
        // SAFETY: Caller passes valid ABI `Str` for the duration of this call.
        let Ok(name_s) = (unsafe { read_str(name) }) else {
            return status::INVALID_ARGUMENT;
        };
        let cs = state.bundle.read().config.warp_naming.case_sensitive;
        let Ok(Some(w)) = state.storage.get_warp_by_name(name_s, cs) else {
            return status::NOT_FOUND;
        };
        if !out_world.is_null() {
            // SAFETY: checked non-null; capacity checked inside `write_str_buf`.
            let code = unsafe { write_str_buf(&w.world, out_world) };
            if code != status::OK {
                return code;
            }
        }
        if !out_x.is_null() {
            // SAFETY: checked non-null.
            let _ = unsafe { write_out(out_x, w.x) };
        }
        if !out_y.is_null() {
            // SAFETY: checked non-null.
            let _ = unsafe { write_out(out_y, w.y) };
        }
        if !out_z.is_null() {
            // SAFETY: checked non-null.
            let _ = unsafe { write_out(out_z, w.z) };
        }
        if !out_yaw.is_null() {
            // SAFETY: checked non-null.
            let _ = unsafe { write_out(out_yaw, w.yaw) };
        }
        if !out_pitch.is_null() {
            // SAFETY: checked non-null.
            let _ = unsafe { write_out(out_pitch, w.pitch) };
        }
        status::OK
    })
}
