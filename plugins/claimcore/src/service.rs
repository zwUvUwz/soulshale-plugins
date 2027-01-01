//! Published C-ABI service `claimcore.v1` allowing other Soulshale plugins to inspect claims,
//! check trust/flags, and read claim metadata safely.

use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status_logged, read_str, uuid_to_bytes, write_out, write_str_buf};
use abi_support::service::{self, ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Status, Str, StrBuf, Uuid, status};

use crate::flags;
use crate::model::index::ClaimWorldIndex;

/// Canonical service registry name for `claimcore.v1`.
pub const SERVICE_CLAIMCORE_V1: &str = "claimcore.v1";
/// Contract version of `claimcore.v1`.
pub const CLAIMCORE_VERSION: u32 = 1;

/// Static `#[repr(C)]` vtable exposed as `claimcore.v1`.
#[repr(C)]
#[derive(Debug)]
pub struct ClaimCoreServiceV1 {
    /// Header at offset 0 for version and byte-size checks.
    pub header: ServiceHeader,
    /// Writes the claim id containing `(world, x, y, z)` (`0` if wilderness).
    pub claim_id_at:
        extern "C" fn(world: Str, x: i32, y: i32, z: i32, out_id: *mut i64) -> Status,
    /// Writes the display name of the claim at `(world, x, y, z)` (`NOT_FOUND` if wilderness).
    pub claim_name_at:
        extern "C" fn(world: Str, x: i32, y: i32, z: i32, out_name: *mut StrBuf) -> Status,
    /// Writes `1` if `player` is owner/trusted at `level` (`1..=6`) or ignoring claims, else `0`.
    pub has_trust_at: extern "C" fn(
        player: Uuid,
        world: Str,
        x: i32,
        y: i32,
        z: i32,
        level: u8,
        out_ok: *mut u8,
    ) -> Status,
    /// Writes the effective resolved value of `flag` at `(world, x, y, z)` into `out_val`.
    pub resolve_flag_at: extern "C" fn(
        world: Str,
        x: i32,
        y: i32,
        z: i32,
        flag: Str,
        out_val: *mut StrBuf,
    ) -> Status,
}

// SAFETY: `ClaimCoreServiceV1` is `#[repr(C)]`, starts with `ServiceHeader` at offset 0, and
// exposes only ABI-safe `extern "C"` function pointers.
unsafe impl ServiceTable for ClaimCoreServiceV1 {
    const NAME: &'static str = SERVICE_CLAIMCORE_V1;
    const VERSION: u32 = CLAIMCORE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

type IndexGetter = Arc<dyn Fn() -> Arc<ClaimWorldIndex> + Send + Sync>;
static INDEX_GETTER: OnceLock<RwLock<Option<IndexGetter>>> = OnceLock::new();

pub fn install_index_getter(getter: IndexGetter) {
    if let Some(cell) = INDEX_GETTER.get() {
        *cell.write() = Some(getter);
    } else {
        let _ = INDEX_GETTER.set(RwLock::new(Some(getter)));
    }
}

pub fn clear_index_getter() {
    if let Some(cell) = INDEX_GETTER.get() {
        *cell.write() = None;
    }
}

fn current_index() -> Option<Arc<ClaimWorldIndex>> {
    INDEX_GETTER
        .get()
        .and_then(|c| c.read().as_ref().map(|g| g()))
}

pub static CLAIMCORE_SERVICE_V1: ClaimCoreServiceV1 = ClaimCoreServiceV1 {
    header: ServiceHeader::for_table::<ClaimCoreServiceV1>(CLAIMCORE_VERSION),
    claim_id_at: ffi_claim_id_at,
    claim_name_at: ffi_claim_name_at,
    has_trust_at: ffi_has_trust_at,
    resolve_flag_at: ffi_resolve_flag_at,
};

pub fn provide() -> soulshale_plugin::Result<()> {
    service::provide(&CLAIMCORE_SERVICE_V1)
}

pub fn withdraw() -> soulshale_plugin::Result<()> {
    service::withdraw::<ClaimCoreServiceV1>()
}

extern "C" fn ffi_claim_id_at(
    world: Str,
    x: i32,
    y: i32,
    z: i32,
    out_id: *mut i64,
) -> Status {
    catch_status_logged("claimcore.claim_id_at", || {
        if out_id.is_null() {
            return status::INVALID_ARGUMENT;
        }
        // SAFETY: Caller passes valid UTF-8 `Str` for the call duration.
        let Ok(world_s) = (unsafe { read_str(world) }) else {
            return status::INVALID_ARGUMENT;
        };
        let Some(index) = current_index() else {
            return status::NOT_FOUND;
        };
        let id = index.claim_at(world_s, x, y, z).map_or(0, |c| c.id);
        // SAFETY: Checked non-null; caller guarantees valid aligned pointer.
        unsafe { write_out(out_id, id) }
    })
}

extern "C" fn ffi_claim_name_at(
    world: Str,
    x: i32,
    y: i32,
    z: i32,
    out_name: *mut StrBuf,
) -> Status {
    catch_status_logged("claimcore.claim_name_at", || {
        if out_name.is_null() {
            return status::INVALID_ARGUMENT;
        }
        // SAFETY: Caller passes valid UTF-8 `Str` for the call duration.
        let Ok(world_s) = (unsafe { read_str(world) }) else {
            return status::INVALID_ARGUMENT;
        };
        let Some(index) = current_index() else {
            return status::NOT_FOUND;
        };
        let Some(claim) = index.claim_at(world_s, x, y, z) else {
            return status::NOT_FOUND;
        };
        // SAFETY: Checked non-null; `write_str_buf` validates buffer capacity.
        unsafe { write_str_buf(&claim.display_name(), out_name) }
    })
}

extern "C" fn ffi_has_trust_at(
    player: Uuid,
    world: Str,
    x: i32,
    y: i32,
    z: i32,
    level: u8,
    out_ok: *mut u8,
) -> Status {
    catch_status_logged("claimcore.has_trust_at", || {
        if out_ok.is_null() {
            return status::INVALID_ARGUMENT;
        }
        // SAFETY: Caller passes valid UTF-8 `Str` for the call duration.
        let Ok(world_s) = (unsafe { read_str(world) }) else {
            return status::INVALID_ARGUMENT;
        };
        let Some(index) = current_index() else {
            return status::NOT_FOUND;
        };
        let uuid_s = uuid::Uuid::from_bytes(uuid_to_bytes(player))
            .hyphenated()
            .to_string();
        let allowed = match index.claim_at(world_s, x, y, z) {
            None => true,
            Some(c) if c.is_owner(&uuid_s) => true,
            Some(c) if c.is_denied(&uuid_s) => false,
            Some(c) => c
                .direct_trust(&uuid_s, &[])
                .is_some_and(|t| (t as u8) >= level),
        };
        // SAFETY: Checked non-null.
        unsafe { write_out(out_ok, u8::from(allowed)) }
    })
}

extern "C" fn ffi_resolve_flag_at(
    world: Str,
    x: i32,
    y: i32,
    z: i32,
    flag: Str,
    out_val: *mut StrBuf,
) -> Status {
    catch_status_logged("claimcore.resolve_flag_at", || {
        if out_val.is_null() {
            return status::INVALID_ARGUMENT;
        }
        // SAFETY: Caller passes valid UTF-8 `Str` slices for the call duration.
        let Ok(world_s) = (unsafe { read_str(world) }) else {
            return status::INVALID_ARGUMENT;
        };
        // SAFETY: Same as above.
        let Ok(flag_s) = (unsafe { read_str(flag) }) else {
            return status::INVALID_ARGUMENT;
        };
        let Some(index) = current_index() else {
            return status::NOT_FOUND;
        };
        let claim = index.claim_at(world_s, x, y, z).map(std::sync::Arc::as_ref);
        let res = flags::resolve_flag(&index, claim, world_s, flag_s);
        // SAFETY: Checked non-null.
        unsafe { write_str_buf(&res.value, out_val) }
    })
}
