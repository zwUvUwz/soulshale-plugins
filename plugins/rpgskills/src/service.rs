//! Shared C-ABI service `rpgskills.v1` published via `abi_support::service::provide`.
//!
//! Layout MUST match `rpgskills-gui` and `mcmmo-stats` identically.

use std::ffi::c_void;
use std::ptr;
use std::slice;
use std::sync::{Arc, OnceLock};

use abi_support::ffi::uuid_from_bytes;
use abi_support::service::{self, ServiceHeader, ServiceTable};
use parking_lot::RwLock;

use crate::engine::RpgEngine;
use crate::skills::SkillType;

/// Canonical service registry name for `rpgskills` v1.
pub const SERVICE_RPGSKILLS_V1: &str = "rpgskills.v1";
/// Contract version of `rpgskills.v1`.
pub const SERVICE_VERSION: u32 = 1;

/// Exact `#[repr(C)]` vtable exposed as `"rpgskills.v1"`.
#[repr(C)]
#[derive(Debug)]
pub struct RpgSkillsServiceV1 {
    /// Must remain at offset 0 for ABI version/size validation.
    pub header: ServiceHeader,
    /// Returns the level for `(uuid_bytes, skill_ptr, skill_len)`, or `0` if not found.
    pub get_skill_level: extern "C" fn(
        ctx: *const c_void,
        uuid_bytes: *const u8,
        skill_ptr: *const u8,
        skill_len: usize,
    ) -> i32,
    /// Returns the current XP for `(uuid_bytes, skill_ptr, skill_len)`, or `0` if not found.
    pub get_skill_xp: extern "C" fn(
        ctx: *const c_void,
        uuid_bytes: *const u8,
        skill_ptr: *const u8,
        skill_len: usize,
    ) -> i64,
    /// Returns the player's power level, or `0` if not found.
    pub get_power_level: extern "C" fn(ctx: *const c_void, uuid_bytes: *const u8) -> i32,
    /// Adds `xp` to `(uuid_bytes, skill_ptr, skill_len)`. Returns `1` on success, `0` otherwise.
    pub add_skill_xp: extern "C" fn(
        ctx: *const c_void,
        uuid_bytes: *const u8,
        skill_ptr: *const u8,
        skill_len: usize,
        xp: i64,
    ) -> u8,
    /// Sets skill level for `(uuid_bytes, skill_ptr, skill_len)`. Returns `1` on success, `0` otherwise.
    pub set_skill_level: extern "C" fn(
        ctx: *const c_void,
        uuid_bytes: *const u8,
        skill_ptr: *const u8,
        skill_len: usize,
        level: i32,
    ) -> u8,
    /// Writes leaderboard JSON array `[{"uuid":"...","name":"...","level":123,"xp":456}]`
    /// into `out_buf` and returns bytes written (or total required bytes if `out_cap` is too small).
    pub get_top_json: extern "C" fn(
        ctx: *const c_void,
        skill_ptr: *const u8,
        skill_len: usize,
        limit: u32,
        out_buf: *mut u8,
        out_cap: usize,
    ) -> usize,
    /// Writes player's party name UTF-8 bytes into `out_buf` and returns bytes written (0 if none).
    pub get_party_name: extern "C" fn(
        ctx: *const c_void,
        uuid_bytes: *const u8,
        out_buf: *mut u8,
        out_cap: usize,
    ) -> usize,
    /// Reserved context pointer (unused; backed by global `OnceLock`).
    pub ctx: *const c_void,
}

// SAFETY: `RpgSkillsServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and contains only
// ABI-safe header data, `extern "C"` function pointers, and a null `ctx` pointer (no aliasing
// mutable state is accessed through `ctx`).
unsafe impl Send for RpgSkillsServiceV1 {}
// SAFETY: All callbacks route through thread-safe `OnceLock<RwLock<Option<Arc<RpgEngine>>>>`.
unsafe impl Sync for RpgSkillsServiceV1 {}
// SAFETY: `RpgSkillsServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and contains only
// ABI-safe header data, `extern "C"` function pointers, and a null `ctx` pointer.
unsafe impl ServiceTable for RpgSkillsServiceV1 {
    const NAME: &'static str = SERVICE_RPGSKILLS_V1;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

static GLOBAL_ENGINE: OnceLock<RwLock<Option<Arc<RpgEngine>>>> = OnceLock::new();

/// Installs or inspired by the runtime engine backing [`RPGSKILLS_SERVICE_V1`].
pub fn set_global_engine(engine: Arc<RpgEngine>) {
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

fn current_engine() -> Option<Arc<RpgEngine>> {
    GLOBAL_ENGINE
        .get()
        .and_then(|cell| cell.read().as_ref().map(Arc::clone))
}

/// Static service table published under `"rpgskills.v1"`.
pub static RPGSKILLS_SERVICE_V1: RpgSkillsServiceV1 = RpgSkillsServiceV1 {
    header: ServiceHeader::for_table::<RpgSkillsServiceV1>(SERVICE_VERSION),
    get_skill_level: ffi_get_skill_level,
    get_skill_xp: ffi_get_skill_xp,
    get_power_level: ffi_get_power_level,
    add_skill_xp: ffi_add_skill_xp,
    set_skill_level: ffi_set_skill_level,
    get_top_json: ffi_get_top_json,
    get_party_name: ffi_get_party_name,
    ctx: ptr::null(),
};

/// Registers `rpgskills.v1` with Soulshale's lifecycle service registry.
pub fn provide() -> soulshale_plugin::Result<()> {
    service::provide(&RPGSKILLS_SERVICE_V1)
}

/// Withdraws `rpgskills.v1` from Soulshale's lifecycle service registry.
pub fn withdraw() -> soulshale_plugin::Result<()> {
    service::withdraw::<RpgSkillsServiceV1>()
}

/// # Safety
/// Caller must provide a valid 16-byte pointer when non-null.
unsafe fn read_uuid(uuid_bytes: *const u8) -> Option<soulshale_plugin::abi::Uuid> {
    if uuid_bytes.is_null() {
        return None;
    }
    let mut arr = [0u8; 16];
    // SAFETY: Caller guarantees `uuid_bytes` points to 16 readable bytes.
    unsafe { ptr::copy_nonoverlapping(uuid_bytes, arr.as_mut_ptr(), 16) };
    Some(uuid_from_bytes(arr))
}

/// # Safety
/// Caller must provide a valid byte slice `(ptr, len)` when non-null and `len > 0`.
unsafe fn read_utf8<'a>(ptr: *const u8, len: usize) -> Option<&'a str> {
    if ptr.is_null() || len == 0 {
        return Some("");
    }
    // SAFETY: Caller guarantees `(ptr, len)` points to valid readable bytes.
    let bytes = unsafe { slice::from_raw_parts(ptr, len) };
    std::str::from_utf8(bytes).ok()
}

/// # Safety
/// Caller must provide a valid writable buffer `(out_buf, out_cap)` when non-null and `out_cap > 0`.
unsafe fn write_bytes(bytes: &[u8], out_buf: *mut u8, out_cap: usize) -> usize {
    if out_buf.is_null() || out_cap == 0 {
        return bytes.len();
    }
    if bytes.len() > out_cap {
        return bytes.len();
    }
    // SAFETY: `out_buf` is non-null and `bytes.len() <= out_cap`.
    unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf, bytes.len()) };
    bytes.len()
}

extern "C" fn ffi_get_skill_level(
    _ctx: *const c_void,
    uuid_bytes: *const u8,
    skill_ptr: *const u8,
    skill_len: usize,
) -> i32 {
    let result = std::panic::catch_unwind(|| {
        let Some(engine) = current_engine() else {
            return 0;
        };
        // SAFETY: Validated non-null inside `read_uuid` / `read_utf8`.
        let (Some(uuid), Some(skill_str)) = (unsafe { read_uuid(uuid_bytes) }, unsafe { read_utf8(skill_ptr, skill_len) }) else {
            return 0;
        };
        let Some(skill) = SkillType::parse(skill_str) else {
            return 0;
        };
        engine.get_skill_level(uuid, skill)
    });
    result.unwrap_or(0)
}

extern "C" fn ffi_get_skill_xp(
    _ctx: *const c_void,
    uuid_bytes: *const u8,
    skill_ptr: *const u8,
    skill_len: usize,
) -> i64 {
    let result = std::panic::catch_unwind(|| {
        let Some(engine) = current_engine() else {
            return 0;
        };
        // SAFETY: Validated non-null inside `read_uuid` / `read_utf8`.
        let (Some(uuid), Some(skill_str)) = (unsafe { read_uuid(uuid_bytes) }, unsafe { read_utf8(skill_ptr, skill_len) }) else {
            return 0;
        };
        let Some(skill) = SkillType::parse(skill_str) else {
            return 0;
        };
        engine.get_skill_xp(uuid, skill)
    });
    result.unwrap_or(0)
}

extern "C" fn ffi_get_power_level(_ctx: *const c_void, uuid_bytes: *const u8) -> i32 {
    let result = std::panic::catch_unwind(|| {
        let Some(engine) = current_engine() else {
            return 0;
        };
        // SAFETY: Validated non-null inside `read_uuid`.
        let Some(uuid) = (unsafe { read_uuid(uuid_bytes) }) else {
            return 0;
        };
        engine.get_power_level(uuid)
    });
    result.unwrap_or(0)
}

extern "C" fn ffi_add_skill_xp(
    _ctx: *const c_void,
    uuid_bytes: *const u8,
    skill_ptr: *const u8,
    skill_len: usize,
    xp: i64,
) -> u8 {
    let result = std::panic::catch_unwind(|| {
        let Some(engine) = current_engine() else {
            return 0;
        };
        // SAFETY: Validated non-null inside `read_uuid` / `read_utf8`.
        let (Some(uuid), Some(skill_str)) = (unsafe { read_uuid(uuid_bytes) }, unsafe { read_utf8(skill_ptr, skill_len) }) else {
            return 0;
        };
        let Some(skill) = SkillType::parse(skill_str) else {
            return 0;
        };
        u8::from(engine.add_skill_xp(uuid, skill, xp, false, false).is_some())
    });
    result.unwrap_or(0)
}

extern "C" fn ffi_set_skill_level(
    _ctx: *const c_void,
    uuid_bytes: *const u8,
    skill_ptr: *const u8,
    skill_len: usize,
    level: i32,
) -> u8 {
    let result = std::panic::catch_unwind(|| {
        let Some(engine) = current_engine() else {
            return 0;
        };
        // SAFETY: Validated non-null inside `read_uuid` / `read_utf8`.
        let (Some(uuid), Some(skill_str)) = (unsafe { read_uuid(uuid_bytes) }, unsafe { read_utf8(skill_ptr, skill_len) }) else {
            return 0;
        };
        let Some(skill) = SkillType::parse(skill_str) else {
            return 0;
        };
        engine.set_skill_level(uuid, skill, level);
        1
    });
    result.unwrap_or(0)
}

extern "C" fn ffi_get_top_json(
    _ctx: *const c_void,
    skill_ptr: *const u8,
    skill_len: usize,
    limit: u32,
    out_buf: *mut u8,
    out_cap: usize,
) -> usize {
    let result = std::panic::catch_unwind(|| {
        let Some(engine) = current_engine() else {
            return 0;
        };
        // SAFETY: Validated non-null inside `read_utf8`.
        let Some(skill_str) = (unsafe { read_utf8(skill_ptr, skill_len) }) else {
            return 0;
        };
        let trimmed = skill_str.trim();
        let skill = if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("power") {
            None
        } else {
            match SkillType::parse(trimmed) {
                Some(s) => Some(s),
                None => return 0,
            }
        };
        let entries = engine.leaderboard(skill, limit as usize);
        let Ok(json) = serde_json::to_string(&entries) else {
            return 0;
        };
        // SAFETY: Bounds checked inside `write_bytes`.
        unsafe { write_bytes(json.as_bytes(), out_buf, out_cap) }
    });
    result.unwrap_or(0)
}

extern "C" fn ffi_get_party_name(
    _ctx: *const c_void,
    uuid_bytes: *const u8,
    out_buf: *mut u8,
    out_cap: usize,
) -> usize {
    let result = std::panic::catch_unwind(|| {
        let Some(engine) = current_engine() else {
            return 0;
        };
        // SAFETY: Validated non-null inside `read_uuid`.
        let Some(uuid) = (unsafe { read_uuid(uuid_bytes) }) else {
            return 0;
        };
        let Some(name) = engine.get_party_name(uuid) else {
            return 0;
        };
        // SAFETY: Bounds checked inside `write_bytes`.
        unsafe { write_bytes(name.as_bytes(), out_buf, out_cap) }
    });
    result.unwrap_or(0)
}
