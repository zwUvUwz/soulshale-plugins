//! Optional C-ABI consumer for `"rpgskills.v1"` exported by `rpgskills`.
//!
//! Matches the exact `#[repr(C)]` layout provided by `rpgskills`. When `rpgskills` is not
//! loaded, every helper degrades gracefully (`0`, empty leaderboard, `None`).

use std::ffi::c_void;

use abi_support::service::{ServiceHeader, ServiceTable, find};
use serde::{Deserialize, Serialize};
use soulshale_plugin::abi::Uuid;

/// Registered service name for `rpgskills`.
pub const SERVICE_RPGSKILLS_V1: &str = "rpgskills.v1";

/// Exact `#[repr(C)]` service table matching `rpgskills.v1`.
#[repr(C)]
#[derive(Debug)]
pub struct RpgSkillsServiceV1 {
    /// Leading versioned header.
    pub header: ServiceHeader,
    /// Returns a player's level in `skill` (UTF-8 ptr + len).
    pub get_skill_level: extern "C" fn(
        ctx: *const c_void,
        uuid_bytes: *const u8,
        skill_ptr: *const u8,
        skill_len: usize,
    ) -> i32,
    /// Returns a player's XP in `skill` (UTF-8 ptr + len).
    pub get_skill_xp: extern "C" fn(
        ctx: *const c_void,
        uuid_bytes: *const u8,
        skill_ptr: *const u8,
        skill_len: usize,
    ) -> i64,
    /// Returns a player's total power level.
    pub get_power_level: extern "C" fn(ctx: *const c_void, uuid_bytes: *const u8) -> i32,
    /// Adds `xp` to a player's `skill`, returning `1` on success.
    pub add_skill_xp: extern "C" fn(
        ctx: *const c_void,
        uuid_bytes: *const u8,
        skill_ptr: *const u8,
        skill_len: usize,
        xp: i64,
    ) -> u8,
    /// Sets a player's `skill` level, returning `1` on success.
    pub set_skill_level: extern "C" fn(
        ctx: *const c_void,
        uuid_bytes: *const u8,
        skill_ptr: *const u8,
        skill_len: usize,
        level: i32,
    ) -> u8,
    /// Writes a JSON array of leaderboard entries into `out_buf` and returns bytes written.
    pub get_top_json: extern "C" fn(
        ctx: *const c_void,
        skill_ptr: *const u8,
        skill_len: usize,
        limit: u32,
        out_buf: *mut u8,
        out_cap: usize,
    ) -> usize,
    /// Writes a player's party name UTF-8 bytes into `out_buf` and returns bytes written.
    pub get_party_name: extern "C" fn(
        ctx: *const c_void,
        uuid_bytes: *const u8,
        out_buf: *mut u8,
        out_cap: usize,
    ) -> usize,
    /// Opaque provider context pointer passed back to each callback.
    pub ctx: *const c_void,
}

// SAFETY: `RpgSkillsServiceV1` is `#[repr(C)]`, places `ServiceHeader` at offset 0, uses only
// ABI-safe integer/pointer/fn fields, and is immutable once registered by the provider.
unsafe impl Sync for RpgSkillsServiceV1 {}

// SAFETY: Layout contract matches `ServiceTable` invariants and `rpgskills.v1`.
unsafe impl ServiceTable for RpgSkillsServiceV1 {
    const NAME: &'static str = SERVICE_RPGSKILLS_V1;
    const VERSION: u32 = 1;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

/// Leaderboard entry decoded from `get_top_json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopEntry {
    /// Player username.
    #[serde(default, alias = "player", alias = "player_name")]
    pub name: String,
    /// Optional player UUID string.
    #[serde(default)]
    pub uuid: String,
    /// Skill level or overall power level.
    #[serde(default, alias = "value", alias = "power_level")]
    pub level: i32,
    /// Optional raw XP value.
    #[serde(default)]
    pub xp: i64,
}

/// Converts a Soulshale [`Uuid`] into 16 big-endian bytes matching the `rpgskills.v1` contract.
#[inline]
#[must_use]
pub fn uuid_to_bytes(u: Uuid) -> [u8; 16] {
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&u.hi.to_be_bytes());
    out[8..].copy_from_slice(&u.lo.to_be_bytes());
    out
}

/// Returns the live `rpgskills.v1` service table if loaded and ABI-compatible.
#[must_use]
pub fn lookup() -> Option<&'static RpgSkillsServiceV1> {
    find::<RpgSkillsServiceV1>().ok().flatten()
}

/// Returns `true` when `rpgskills.v1` is currently available.
#[must_use]
pub fn is_available() -> bool {
    lookup().is_some()
}

/// Reads a player's skill level from a specific service table reference.
#[must_use]
pub fn get_skill_level_from(svc: &RpgSkillsServiceV1, player: Uuid, skill: &str) -> i32 {
    let uuid_bytes = uuid_to_bytes(player);
    let skill_upper = skill.to_ascii_uppercase();
    (svc.get_skill_level)(
        svc.ctx,
        uuid_bytes.as_ptr(),
        skill_upper.as_ptr(),
        skill_upper.len(),
    )
}

/// Reads a player's skill XP from a specific service table reference.
#[must_use]
pub fn get_skill_xp_from(svc: &RpgSkillsServiceV1, player: Uuid, skill: &str) -> i64 {
    let uuid_bytes = uuid_to_bytes(player);
    let skill_upper = skill.to_ascii_uppercase();
    (svc.get_skill_xp)(
        svc.ctx,
        uuid_bytes.as_ptr(),
        skill_upper.as_ptr(),
        skill_upper.len(),
    )
}

/// Reads a player's power level from a specific service table reference.
#[must_use]
pub fn get_power_level_from(svc: &RpgSkillsServiceV1, player: Uuid) -> i32 {
    let uuid_bytes = uuid_to_bytes(player);
    (svc.get_power_level)(svc.ctx, uuid_bytes.as_ptr())
}

/// Reads a player's party name from a specific service table reference.
#[must_use]
pub fn get_party_name_from(svc: &RpgSkillsServiceV1, player: Uuid) -> Option<String> {
    let uuid_bytes = uuid_to_bytes(player);
    let mut buf = [0u8; 256];
    let n = (svc.get_party_name)(svc.ctx, uuid_bytes.as_ptr(), buf.as_mut_ptr(), buf.len());
    if n == 0 {
        return None;
    }
    let slice = &buf[..n.min(buf.len())];
    let name = std::str::from_utf8(slice).ok()?.trim().to_owned();
    if name.is_empty() { None } else { Some(name) }
}

/// Reads and decodes leaderboard entries from a specific service table reference.
/// Retries once with a larger buffer when `rpgskills.v1::get_top_json` reports a required size
/// larger than the initial buffer (capped at 1 MiB).
#[must_use]
pub fn get_top_from(svc: &RpgSkillsServiceV1, skill: &str, limit: u32) -> Vec<TopEntry> {
    const MAX_JSON_BYTES: usize = 1024 * 1024;
    let skill_upper = skill.to_ascii_uppercase();
    let mut buf = vec![0u8; 16 * 1024];
    let mut n = (svc.get_top_json)(
        svc.ctx,
        skill_upper.as_ptr(),
        skill_upper.len(),
        limit,
        buf.as_mut_ptr(),
        buf.len(),
    );
    if n == 0 {
        return Vec::new();
    }
    if n > buf.len() {
        if n > MAX_JSON_BYTES {
            return Vec::new();
        }
        buf.resize(n, 0);
        n = (svc.get_top_json)(
            svc.ctx,
            skill_upper.as_ptr(),
            skill_upper.len(),
            limit,
            buf.as_mut_ptr(),
            buf.len(),
        );
        if n == 0 || n > buf.len() {
            return Vec::new();
        }
    }
    let slice = &buf[..n];
    let Ok(json_str) = std::str::from_utf8(slice) else {
        return Vec::new();
    };
    parse_top_json(json_str)
}

/// Parses a `get_top_json` JSON payload into [`TopEntry`] values.
#[must_use]
pub fn parse_top_json(json: &str) -> Vec<TopEntry> {
    serde_json::from_str::<Vec<TopEntry>>(json).unwrap_or_default()
}

/// Reads a player's skill level, degrading to `0` if `rpgskills.v1` is absent.
#[must_use]
pub fn get_skill_level(player: Uuid, skill: &str) -> i32 {
    lookup().map_or(0, |svc| get_skill_level_from(svc, player, skill))
}

/// Reads a player's skill XP, degrading to `0` if `rpgskills.v1` is absent.
#[must_use]
pub fn get_skill_xp(player: Uuid, skill: &str) -> i64 {
    lookup().map_or(0, |svc| get_skill_xp_from(svc, player, skill))
}

/// Reads a player's total power level, degrading to `0` if `rpgskills.v1` is absent.
#[must_use]
pub fn get_power_level(player: Uuid) -> i32 {
    lookup().map_or(0, |svc| get_power_level_from(svc, player))
}

/// Reads a player's party name, degrading to `None` if `rpgskills.v1` is absent.
#[must_use]
pub fn get_party_name(player: Uuid) -> Option<String> {
    lookup().and_then(|svc| get_party_name_from(svc, player))
}

/// Reads leaderboard entries, degrading to an empty list if `rpgskills.v1` is absent.
#[must_use]
pub fn get_top(skill: &str, limit: u32) -> Vec<TopEntry> {
    lookup().map_or_else(Vec::new, |svc| get_top_from(svc, skill, limit))
}
