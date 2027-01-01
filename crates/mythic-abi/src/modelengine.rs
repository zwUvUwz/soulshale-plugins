//! C-ABI service contract `"modelengine.v1"`.

use abi_support::service::{ServiceHeader, ServiceTable};
use soulshale_abi::Status;

use crate::types::{FfiStr, FfiUuid, FfiVec3};

/// Canonical service registry name for `modelengine` v1.
pub const SERVICE_MODELENGINE_V1: &str = "modelengine.v1";
/// Contract version for `modelengine.v1`.
pub const MODELENGINE_VERSION: u32 = 1;

/// Versioned `#[repr(C)]` vtable published by the `modelengine` plugin.
#[repr(C)]
#[derive(Debug)]
pub struct ModelEngineServiceV1 {
    /// Must remain at offset 0.
    pub header: ServiceHeader,
    /// Attaches a loaded Blockbench blueprint model (`blueprint`) to `entity`.
    pub apply_model: unsafe extern "C" fn(entity: FfiUuid, blueprint: FfiStr) -> Status,
    /// Removes any attached model and despawns its packet display entities.
    pub remove_model: unsafe extern "C" fn(entity: FfiUuid) -> Status,
    /// Writes `1` if `entity` currently has an active model, else `0`.
    pub has_model: unsafe extern "C" fn(entity: FfiUuid, out_has: *mut u8) -> Status,
    /// Plays an animation state (`loop_mode`: 0=once, 1=loop, 2=hold).
    pub play_state: unsafe extern "C" fn(
        entity: FfiUuid,
        state: FfiStr,
        speed: f32,
        loop_mode: u8,
        lerp_in: f32,
        lerp_out: f32,
    ) -> Status,
    /// Stops an animation state with optional fade-out (`lerp_out` seconds).
    pub stop_state:
        unsafe extern "C" fn(entity: FfiUuid, state: FfiStr, lerp_out: f32) -> Status,
    /// Shows (`visible != 0`) or hides (`visible == 0`) a named bone/part.
    pub set_part_visibility:
        unsafe extern "C" fn(entity: FfiUuid, part: FfiStr, visible: u8) -> Status,
    /// Sets RGB tint (`0xRRGGBB`) on a named bone/part (or whole model when `part` is empty).
    pub set_tint: unsafe extern "C" fn(entity: FfiUuid, part: FfiStr, rgb: u32) -> Status,
    /// Writes world-space position of `bone` on `entity`'s active model to `out_pos`.
    pub get_bone_location:
        unsafe extern "C" fn(entity: FfiUuid, bone: FfiStr, out_pos: *mut FfiVec3) -> Status,
    /// Mounts `player` onto `seat_bone` of `entity`'s active model.
    pub mount_player:
        unsafe extern "C" fn(entity: FfiUuid, player: FfiUuid, seat_bone: FfiStr) -> Status,
    /// Dismounts `player` from `entity`'s active model.
    pub dismount_player: unsafe extern "C" fn(entity: FfiUuid, player: FfiUuid) -> Status,
    /// Reloads all Blockbench blueprints from disk and writes the loaded count to `out_count`.
    pub reload_blueprints: unsafe extern "C" fn(out_count: *mut u32) -> Status,
}

// SAFETY: `ModelEngineServiceV1` is `#[repr(C)]`, places `ServiceHeader` at offset 0, and exposes
// only ABI-safe `extern "C"` function pointers.
unsafe impl ServiceTable for ModelEngineServiceV1 {
    const NAME: &'static str = SERVICE_MODELENGINE_V1;
    const VERSION: u32 = MODELENGINE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}
