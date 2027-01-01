//! C-ABI service contract `"mythiclib.v1"`.

use abi_support::service::{ServiceHeader, ServiceTable};
use soulshale_abi::Status;

use crate::types::{DamageResult, FfiStr, FfiUuid};

/// Canonical service registry name for `mythiclib` v1.
pub const SERVICE_MYTHICLIB_V1: &str = "mythiclib.v1";
/// Contract version for `mythiclib.v1`.
pub const MYTHICLIB_VERSION: u32 = 1;

/// Versioned `#[repr(C)]` vtable published by the `mythiclib` plugin.
#[repr(C)]
#[derive(Debug)]
pub struct MythicLibServiceV1 {
    /// Must remain at offset 0.
    pub header: ServiceHeader,
    /// Calculates and records MythicLib damage (stat scaling, defense/element mitigation,
    /// crit/dodge/parry/block rolls, triggers, and indicator output).
    pub apply_damage: unsafe extern "C" fn(
        attacker: FfiUuid,
        victim: FfiUuid,
        base_damage: f64,
        damage_types: u32,
        element: FfiStr,
        out: *mut DamageResult,
    ) -> Status,
    /// Evaluates whether `caster` is allowed to target `target` under `flags` (`TARGET_FLAG_*`).
    /// Writes `1` (allowed) or `0` (denied) to `out_allowed`.
    pub can_target: unsafe extern "C" fn(
        caster: FfiUuid,
        target: FfiUuid,
        flags: u32,
        out_allowed: *mut u8,
    ) -> Status,
    /// Computes the effective value of `stat` for `entity` and writes it to `out_value`.
    pub get_stat:
        unsafe extern "C" fn(entity: FfiUuid, stat: FfiStr, out_value: *mut f64) -> Status,
    /// Adds or replaces a stat modifier keyed by `(stat, source)`. `duration_ms <= 0` means permanent.
    pub add_stat_modifier: unsafe extern "C" fn(
        entity: FfiUuid,
        stat: FfiStr,
        source: FfiStr,
        op: u32,
        value: f64,
        duration_ms: i64,
    ) -> Status,
    /// Removes a stat modifier keyed by `(stat, source)`.
    pub remove_stat_modifier:
        unsafe extern "C" fn(entity: FfiUuid, stat: FfiStr, source: FfiStr) -> Status,
    /// Fires a named trigger (e.g. `ATTACK`, `KILL_ENTITY`, `DAMAGED`, `TIMER`) for `entity`.
    pub fire_trigger:
        unsafe extern "C" fn(entity: FfiUuid, trigger: FfiStr, target: FfiUuid, value: f64) -> Status,
    /// Checks whether `skill` is on cooldown for `entity`. Writes remaining milliseconds (`0` if ready).
    pub is_on_cooldown:
        unsafe extern "C" fn(entity: FfiUuid, skill: FfiStr, out_remaining_ms: *mut i64) -> Status,
    /// Starts or resets the cooldown of `skill` for `entity` (`duration_ms == 0` clears).
    pub set_cooldown:
        unsafe extern "C" fn(entity: FfiUuid, skill: FfiStr, duration_ms: i64) -> Status,
}

// SAFETY: `MythicLibServiceV1` is `#[repr(C)]`, places `ServiceHeader` at offset 0, and exposes
// only ABI-safe `extern "C"` function pointers.
unsafe impl ServiceTable for MythicLibServiceV1 {
    const NAME: &'static str = SERVICE_MYTHICLIB_V1;
    const VERSION: u32 = MYTHICLIB_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}
