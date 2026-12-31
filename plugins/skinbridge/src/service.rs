//! Soulshale service contracts & placeholders:
//! 1. `skinsrestorer` placeholder namespace (`%skinsrestorer_skin_name_or_none%`,
//!    `%skinsrestorer_skin_name_or_player_name%`, `%skinsrestorer_texture_id%`,
//!    `%skinsrestorer_texture_url%`, and standard SR 15 aliases).
//! 2. Versioned C-ABI service table `skinbridge.v1` registered via `abi_support::service::provide`.
//!    Every FFI callback is wrapped in `abi_support::ffi::catch_status_logged`.

use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status_logged, read_opt_str, read_str, write_str_buf};
use abi_support::service::{ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Status, Str, StrBuf, Uuid, status};
use soulshale_plugin::services::{self, ServicePriority};

use crate::engine::SkinEngine;

/// Registered service name for `skinbridge.v1`.
pub const SERVICE_SKINBRIDGE_V1: &str = "skinbridge.v1";

/// Default Steve texture hash (used by `%skinsrestorer_texture_id_or_steve%`).
const STEVE_TEXTURE_ID: &str = "31f477eb1a7beee631c2ca64d06f8f68faad1ffebc04d344addf6e8724ec38df";
/// Default Alex texture hash (used by `%skinsrestorer_texture_id_or_alex%`).
const ALEX_TEXTURE_ID: &str = "60a5bd016b3c9a1b9272e4929e30827a67be4ebb219017adbbc4a4d22ebd5b1";

/// Global engine reference used by `extern "C"` callbacks in `skinbridge.v1`.
/// Wrapped in `RwLock<Option<Arc<SkinEngine>>>` so unit tests and hot-reloads can swap cleanly.
static ENGINE_REF: OnceLock<RwLock<Option<Arc<SkinEngine>>>> = OnceLock::new();

fn engine_slot() -> &'static RwLock<Option<Arc<SkinEngine>>> {
    ENGINE_REF.get_or_init(|| RwLock::new(None))
}

fn current_engine() -> Option<Arc<SkinEngine>> {
    engine_slot().read().clone()
}

/// Binds an engine into the global FFI slot (used during plugin registration and unit tests).
pub fn bind_engine_for_ffi(engine: Option<Arc<SkinEngine>>) {
    *engine_slot().write() = engine;
}

/// Versioned `#[repr(C)]` service table registered under `"skinbridge.v1"`.
#[repr(C)]
#[derive(Debug)]
pub struct SkinBridgeServiceV1 {
    /// Leading version/size header at offset 0.
    pub header: ServiceHeader,
    /// Writes the player's active/assigned skin name into `out_buf` (`NOT_FOUND` if none).
    pub get_skin_name: unsafe extern "C" fn(player: Uuid, out_buf: *mut StrBuf) -> Status,
    /// Writes the player's base64 `textures` value into `out_buf` (`NOT_FOUND` if none).
    pub get_texture_value: unsafe extern "C" fn(player: Uuid, out_buf: *mut StrBuf) -> Status,
    /// Writes the player's Mojang RSA `signature` into `out_buf` (`NOT_FOUND` if none).
    pub get_texture_signature: unsafe extern "C" fn(player: Uuid, out_buf: *mut StrBuf) -> Status,
    /// Writes the decoded skin texture URL into `out_buf` (`NOT_FOUND` if none).
    pub get_texture_url: unsafe extern "C" fn(player: Uuid, out_buf: *mut StrBuf) -> Status,
    /// Writes the decoded skin texture hash ID into `out_buf` (`NOT_FOUND` if none).
    pub get_texture_id: unsafe extern "C" fn(player: Uuid, out_buf: *mut StrBuf) -> Status,
    /// Assigns a skin by name or URL for `player` (non-blocking if fetch is needed).
    pub set_skin_by_name: unsafe extern "C" fn(player: Uuid, skin_name: Str) -> Status,
    /// Assigns a raw signed `(value, signature)` texture directly for `player`.
    pub set_skin_raw:
        unsafe extern "C" fn(player: Uuid, skin_name: Str, value: Str, signature: Str) -> Status,
    /// Clears the player's skin assignment and restores default/original skin if online.
    pub clear_skin: unsafe extern "C" fn(player: Uuid) -> Status,
    /// Reapplies the player's current skin if online.
    pub apply_skin: unsafe extern "C" fn(player: Uuid) -> Status,
}

// SAFETY: `#[repr(C)]`, `ServiceHeader` at offset 0, version=1, all fields are ABI-safe fn ptrs.
unsafe impl ServiceTable for SkinBridgeServiceV1 {
    const NAME: &'static str = SERVICE_SKINBRIDGE_V1;
    const VERSION: u32 = 1;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

/// Static `skinbridge.v1` service table instance.
pub static SERVICE_V1: SkinBridgeServiceV1 = SkinBridgeServiceV1 {
    header: ServiceHeader::for_table::<SkinBridgeServiceV1>(1),
    get_skin_name: svc_get_skin_name,
    get_texture_value: svc_get_texture_value,
    get_texture_signature: svc_get_texture_signature,
    get_texture_url: svc_get_texture_url,
    get_texture_id: svc_get_texture_id,
    set_skin_by_name: svc_set_skin_by_name,
    set_skin_raw: svc_set_skin_raw,
    clear_skin: svc_clear_skin,
    apply_skin: svc_apply_skin,
};

unsafe extern "C" fn svc_get_skin_name(player: Uuid, out_buf: *mut StrBuf) -> Status {
    catch_status_logged("skinbridge.v1::get_skin_name", || {
        let Some(engine) = current_engine() else {
            return status::DISABLED;
        };
        match engine.get_assigned_skin_name(player) {
            // SAFETY: Null and capacity checks happen inside `write_str_buf`.
            Some(name) => unsafe { write_str_buf(&name, out_buf) },
            None => status::NOT_FOUND,
        }
    })
}

unsafe extern "C" fn svc_get_texture_value(player: Uuid, out_buf: *mut StrBuf) -> Status {
    catch_status_logged("skinbridge.v1::get_texture_value", || {
        let Some(engine) = current_engine() else {
            return status::DISABLED;
        };
        match engine.get_active_skin(player) {
            // SAFETY: Null and capacity checks happen inside `write_str_buf`.
            Some(skin) => unsafe { write_str_buf(&skin.value, out_buf) },
            None => status::NOT_FOUND,
        }
    })
}

unsafe extern "C" fn svc_get_texture_signature(player: Uuid, out_buf: *mut StrBuf) -> Status {
    catch_status_logged("skinbridge.v1::get_texture_signature", || {
        let Some(engine) = current_engine() else {
            return status::DISABLED;
        };
        match engine.get_active_skin(player) {
            // SAFETY: Null and capacity checks happen inside `write_str_buf`.
            Some(skin) => unsafe { write_str_buf(&skin.signature, out_buf) },
            None => status::NOT_FOUND,
        }
    })
}

unsafe extern "C" fn svc_get_texture_url(player: Uuid, out_buf: *mut StrBuf) -> Status {
    catch_status_logged("skinbridge.v1::get_texture_url", || {
        let Some(engine) = current_engine() else {
            return status::DISABLED;
        };
        let url = engine
            .get_active_skin(player)
            .and_then(|s| s.decoded)
            .and_then(|d| d.texture_url);
        match url {
            // SAFETY: Null and capacity checks happen inside `write_str_buf`.
            Some(u) => unsafe { write_str_buf(&u, out_buf) },
            None => status::NOT_FOUND,
        }
    })
}

unsafe extern "C" fn svc_get_texture_id(player: Uuid, out_buf: *mut StrBuf) -> Status {
    catch_status_logged("skinbridge.v1::get_texture_id", || {
        let Some(engine) = current_engine() else {
            return status::DISABLED;
        };
        let tid = engine
            .get_active_skin(player)
            .and_then(|s| s.decoded)
            .and_then(|d| d.texture_id);
        match tid {
            // SAFETY: Null and capacity checks happen inside `write_str_buf`.
            Some(id) => unsafe { write_str_buf(&id, out_buf) },
            None => status::NOT_FOUND,
        }
    })
}

unsafe extern "C" fn svc_set_skin_by_name(player: Uuid, skin_name: Str) -> Status {
    catch_status_logged("skinbridge.v1::set_skin_by_name", || {
        let Some(engine) = current_engine() else {
            return status::DISABLED;
        };
        // SAFETY: Caller passes valid ABI Str slice for the duration of the call.
        let Ok(name_s) = (unsafe { read_str(skin_name) }) else {
            return status::INVALID_ARGUMENT;
        };
        if name_s.trim().is_empty() {
            return status::INVALID_ARGUMENT;
        }
        let target_name = engine.get_player_name(player).unwrap_or_default();
        match engine.assign_skin(player, target_name, name_s.to_owned(), None, false, None) {
            Ok(_) => status::OK,
            Err(_) => status::ERROR,
        }
    })
}

unsafe extern "C" fn svc_set_skin_raw(
    player: Uuid,
    skin_name: Str,
    value: Str,
    signature: Str,
) -> Status {
    catch_status_logged("skinbridge.v1::set_skin_raw", || {
        let Some(engine) = current_engine() else {
            return status::DISABLED;
        };
        // SAFETY: Caller passes valid ABI Str slices for the duration of the call.
        let (Ok(name_s), Ok(val_s), Ok(sig_opt)) = (
            unsafe { read_str(skin_name) },
            unsafe { read_str(value) },
            unsafe { read_opt_str(signature) },
        ) else {
            return status::INVALID_ARGUMENT;
        };
        if name_s.trim().is_empty() || val_s.trim().is_empty() {
            return status::INVALID_ARGUMENT;
        }
        match engine.assign_skin_raw(player, name_s, val_s, sig_opt.unwrap_or("")) {
            Ok(()) => status::OK,
            Err(_) => status::ERROR,
        }
    })
}

unsafe extern "C" fn svc_clear_skin(player: Uuid) -> Status {
    catch_status_logged("skinbridge.v1::clear_skin", || {
        let Some(engine) = current_engine() else {
            return status::DISABLED;
        };
        match engine.clear_skin(player) {
            Ok(true) => status::OK,
            Ok(false) => status::NOT_FOUND,
            Err(_) => status::ERROR,
        }
    })
}

unsafe extern "C" fn svc_apply_skin(player: Uuid) -> Status {
    catch_status_logged("skinbridge.v1::apply_skin", || {
        let Some(engine) = current_engine() else {
            return status::DISABLED;
        };
        match engine.reapply_online_player(player) {
            Ok(true) => status::OK,
            Ok(false) => status::NOT_FOUND,
            Err(_) => status::ERROR,
        }
    })
}

/// Registers `skinbridge.v1` C-ABI service and `%skinbridge_*%` placeholders
/// (plus optional legacy alias when `enable_sr_placeholder_alias` is enabled).
pub fn register_all(engine: Arc<SkinEngine>) {
    bind_engine_for_ffi(Some(Arc::clone(&engine)));

    if let Err(e) = abi_support::service::provide(&SERVICE_V1) {
        soulshale_plugin::warn!("skinbridge: failed to provide skinbridge.v1: {e}");
    }

    let mut namespaces = vec!["skinbridge"];
    if engine.config().enable_sr_placeholder_alias {
        namespaces.push("skinsrestorer");
    }
    for ns in namespaces {
        let ph_engine = Arc::clone(&engine);
        if let Err(e) = services::register_placeholders(
            ns,
            ServicePriority::Highest,
            move |player, params| resolve_placeholder(&ph_engine, player, params),
        ) {
            soulshale_plugin::warn!("skinbridge: failed to register {ns} placeholders: {e}");
        }
    }
}

/// Withdraws `skinbridge.v1` and unregisters placeholder namespaces on disable.
pub fn withdraw_all() {
    let _ = abi_support::service::withdraw::<SkinBridgeServiceV1>();
    for ns in ["skinbridge", "skinsrestorer"] {
        let _ = services::unregister_placeholders(ns);
    }
    bind_engine_for_ffi(None);
}

/// Evaluates `%skinbridge_*%` placeholders for a player.
pub fn resolve_placeholder(
    engine: &SkinEngine,
    player: Option<Uuid>,
    params: &str,
) -> Option<String> {
    let player = player?;
    let key = params.trim().to_ascii_lowercase();
    match key.as_str() {
        "skin_name_or_none" => Some(
            engine
                .get_assigned_skin_name(player)
                .unwrap_or_else(|| "None".to_owned()),
        ),
        "skin_name_or_empty" => Some(engine.get_assigned_skin_name(player).unwrap_or_default()),
        "skin_name_or_player_name" => Some(
            engine
                .get_assigned_skin_name(player)
                .or_else(|| engine.get_player_name(player))
                .unwrap_or_default(),
        ),
        "texture_id" | "texture_id_or_empty" => Some(
            engine
                .get_active_skin(player)
                .and_then(|s| s.decoded)
                .and_then(|d| d.texture_id)
                .unwrap_or_default(),
        ),
        "texture_id_or_steve" => Some(
            engine
                .get_active_skin(player)
                .and_then(|s| s.decoded)
                .and_then(|d| d.texture_id)
                .unwrap_or_else(|| STEVE_TEXTURE_ID.to_owned()),
        ),
        "texture_id_or_alex" => Some(
            engine
                .get_active_skin(player)
                .and_then(|s| s.decoded)
                .and_then(|d| d.texture_id)
                .unwrap_or_else(|| ALEX_TEXTURE_ID.to_owned()),
        ),
        "texture_url" | "texture_url_or_empty" => Some(
            engine
                .get_active_skin(player)
                .and_then(|s| s.decoded)
                .and_then(|d| d.texture_url)
                .unwrap_or_default(),
        ),
        "texture_url_or_steve" => Some(
            engine
                .get_active_skin(player)
                .and_then(|s| s.decoded)
                .and_then(|d| d.texture_url)
                .unwrap_or_else(|| format!("http://textures.minecraft.net/texture/{STEVE_TEXTURE_ID}")),
        ),
        "texture_url_or_alex" => Some(
            engine
                .get_active_skin(player)
                .and_then(|s| s.decoded)
                .and_then(|d| d.texture_url)
                .unwrap_or_else(|| format!("http://textures.minecraft.net/texture/{ALEX_TEXTURE_ID}")),
        ),
        _ => None,
    }
}
