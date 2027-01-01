//! C-ABI service contract `"mythicmobs.v1"`.

use abi_support::service::{ServiceHeader, ServiceTable};
use soulshale_abi::{Status, StrBuf, WorldHandle};

use crate::types::{FfiStr, FfiUuid, FfiVec3};

/// Canonical service registry name for `mythicmobs` v1.
pub const SERVICE_MYTHICMOBS_V1: &str = "mythicmobs.v1";
/// Contract version for `mythicmobs.v1`.
pub const MYTHICMOBS_VERSION: u32 = 2;

/// Versioned `#[repr(C)]` vtable published by the `mythicmobs` plugin.
#[repr(C)]
#[derive(Debug)]
pub struct MythicMobsServiceV1 {
    /// Must remain at offset 0.
    pub header: ServiceHeader,
    /// Spawns a MythicMob of `mob_type` in `world` at `pos` with `level`. Writes its UUID to `out_uuid`.
    pub spawn_mob: unsafe extern "C" fn(
        mob_type: FfiStr,
        world: WorldHandle,
        pos: FfiVec3,
        level: f64,
        out_uuid: *mut FfiUuid,
    ) -> Status,
    /// Despawns and removes an active MythicMob by UUID.
    pub despawn_mob: unsafe extern "C" fn(entity: FfiUuid) -> Status,
    /// Writes `1` if `entity` is an active MythicMob, else `0`.
    pub is_mythic_mob: unsafe extern "C" fn(entity: FfiUuid, out_is: *mut u8) -> Status,
    /// Writes the MythicMob internal type ID UTF-8 bytes into `out_buf`.
    pub get_mob_type: unsafe extern "C" fn(entity: FfiUuid, out_buf: *mut StrBuf) -> Status,
    /// Delivers a named signal (`~onSignal:<signal>`) to `entity` from `sender` (may be NIL).
    pub send_signal:
        unsafe extern "C" fn(entity: FfiUuid, signal: FfiStr, sender: FfiUuid) -> Status,
    /// Assigns an owner UUID (or `FfiUuid::NIL` to clear) to `entity`.
    pub set_owner: unsafe extern "C" fn(entity: FfiUuid, owner: FfiUuid) -> Status,
    /// Reads the owner UUID of `entity` into `out_owner` (`FfiUuid::NIL` if unowned).
    pub get_owner: unsafe extern "C" fn(entity: FfiUuid, out_owner: *mut FfiUuid) -> Status,
    /// Sets the AI stance string for `entity`.
    pub set_stance: unsafe extern "C" fn(entity: FfiUuid, stance: FfiStr) -> Status,
    /// Grants `amount` of MythicMobs custom item `item_id` to `player`.
    pub give_item:
        unsafe extern "C" fn(player: FfiUuid, item_id: FfiStr, amount: u32) -> Status,
    /// Reloads all MythicMobs packs/configs and writes loaded mob count to `out_count`.
    pub reload_packs: unsafe extern "C" fn(out_count: *mut u32) -> Status,
    /// Resolves a spawned MythicMob alias UUID (from `spawn_mob`) to its live host entity UUID.
    pub resolve_entity:
        unsafe extern "C" fn(entity: FfiUuid, out_real: *mut FfiUuid) -> Status,
}

// SAFETY: `MythicMobsServiceV1` is `#[repr(C)]`, places `ServiceHeader` at offset 0, and exposes
// only ABI-safe `extern "C"` function pointers.
unsafe impl ServiceTable for MythicMobsServiceV1 {
    const NAME: &'static str = SERVICE_MYTHICMOBS_V1;
    const VERSION: u32 = MYTHICMOBS_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}
