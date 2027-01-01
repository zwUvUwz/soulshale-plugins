//! Shared C-ABI consumer for optional `rpgskills.v1` and provider for `mcmmostats.v1`.
//!
//! `rpgskills.v1` is consumed gracefully when unavailable (returns defaults/0).
//! `mcmmostats.v1` is exported so other plugins (e.g. `rpgskills-gui`, HUDs) can query
//! player stat points and allocated stat bonuses without touching SQLite directly.

use std::ffi::c_void;
use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status_logged, read_str, uuid_to_bytes, write_out, write_str_buf};
use abi_support::service::{self, ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Status, Str, StrBuf, Uuid, status};

use crate::config::normalize_stat_id;
use crate::engine::StatsEngine;

/// Service name for the optional `rpgskills` C-ABI provider.
pub const SERVICE_RPGSKILLS_V1: &str = "rpgskills.v1";
/// Contract version for `rpgskills.v1`.
pub const RPGSKILLS_V1_VERSION: u32 = 1;

/// Service name exported by `mcmmo-stats`.
pub const SERVICE_MCMMOSTATS_V1: &str = "mcmmostats.v1";
/// Contract version for `mcmmostats.v1`.
pub const MCMMOSTATS_V1_VERSION: u32 = 1;

/// C-ABI vtable matching `rpgskills::service::RpgSkillsServiceV1` byte-for-byte.
#[repr(C)]
#[derive(Debug)]
pub struct RpgSkillsServiceV1 {
    /// Leading header at offset 0.
    pub header: ServiceHeader,
    /// Returns a player's level in `skill` (`>= 0`, or `-1` on error).
    pub get_skill_level: extern "C" fn(
        ctx: *const c_void,
        uuid_bytes: *const u8,
        skill_ptr: *const u8,
        skill_len: usize,
    ) -> i32,
    /// Returns a player's XP in `skill` (`>= 0`, or `-1` on error).
    pub get_skill_xp: extern "C" fn(
        ctx: *const c_void,
        uuid_bytes: *const u8,
        skill_ptr: *const u8,
        skill_len: usize,
    ) -> i64,
    /// Returns a player's total power level (`>= 0`, or `-1` on error).
    pub get_power_level: extern "C" fn(ctx: *const c_void, uuid_bytes: *const u8) -> i32,
    /// Adds `xp` to `player`'s `skill`. Returns `1` on success.
    pub add_skill_xp: extern "C" fn(
        ctx: *const c_void,
        uuid_bytes: *const u8,
        skill_ptr: *const u8,
        skill_len: usize,
        xp: i64,
    ) -> u8,
    /// Sets `player`'s `skill` level. Returns `1` on success.
    pub set_skill_level: extern "C" fn(
        ctx: *const c_void,
        uuid_bytes: *const u8,
        skill_ptr: *const u8,
        skill_len: usize,
        level: i32,
    ) -> u8,
    /// Writes leaderboard JSON for `skill` into `out_buf`, returning bytes written.
    pub get_top_json: extern "C" fn(
        ctx: *const c_void,
        skill_ptr: *const u8,
        skill_len: usize,
        limit: u32,
        out_buf: *mut u8,
        out_cap: usize,
    ) -> usize,
    /// Writes `player`'s party name UTF-8 bytes into `out_buf`, returning bytes written.
    pub get_party_name: extern "C" fn(
        ctx: *const c_void,
        uuid_bytes: *const u8,
        out_buf: *mut u8,
        out_cap: usize,
    ) -> usize,
    /// Opaque provider context pointer passed as the first argument to every callback.
    pub ctx: *const c_void,
}

// SAFETY: `RpgSkillsServiceV1` is an immutable static vtable owned by `rpgskills` whose
// function pointers and `ctx` are thread-safe across concurrent Soulshale threads.
unsafe impl Sync for RpgSkillsServiceV1 {}

// SAFETY: `RpgSkillsServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and contains only
// ABI-safe fields and `extern "C"` function pointers.
unsafe impl ServiceTable for RpgSkillsServiceV1 {
    const NAME: &'static str = SERVICE_RPGSKILLS_V1;
    const VERSION: u32 = RPGSKILLS_V1_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

/// Abstract read-only view of `rpgskills.v1` enabling unit-test mocks without a Soulshale host.
pub trait RpgSkillsProvider: Send + Sync + std::fmt::Debug {
    /// Returns whether the backing provider is currently available.
    fn is_available(&self) -> bool;
    /// Returns the player's level in `skill` (case-insensitive).
    fn get_skill_level(&self, player: Uuid, skill: &str) -> i32;
    /// Returns the player's XP in `skill` (case-insensitive).
    fn get_skill_xp(&self, player: Uuid, skill: &str) -> f64;
    /// Returns the player's total power level.
    fn get_power_level(&self, player: Uuid) -> i32;
    /// Adds `xp` to the player's `skill`, returning `true` on success.
    fn add_skill_xp(&self, player: Uuid, skill: &str, xp: f64) -> bool;
    /// Sets the player's `skill` level, returning `true` on success.
    fn set_skill_level(&self, player: Uuid, skill: &str, level: i32) -> bool;
    /// Returns JSON string of top players for `skill`, if available.
    fn get_top_json(&self, skill: &str, limit: i32) -> Option<String>;
    /// Returns the player's party name, if any.
    fn get_party_name(&self, player: Uuid) -> Option<String>;
}

/// Adapter around a validated `&'static RpgSkillsServiceV1` table pointer.
#[derive(Clone, Copy, Debug)]
pub struct TableRpgSkillsProvider {
    table: &'static RpgSkillsServiceV1,
}

impl TableRpgSkillsProvider {
    /// Wraps a validated `rpgskills.v1` table reference.
    #[must_use]
    pub const fn new(table: &'static RpgSkillsServiceV1) -> Self {
        Self { table }
    }
}

impl RpgSkillsProvider for TableRpgSkillsProvider {
    fn is_available(&self) -> bool {
        true
    }

    fn get_skill_level(&self, player: Uuid, skill: &str) -> i32 {
        let uuid_bytes = uuid_to_bytes(player);
        let skill_bytes = skill.as_bytes();
        let lvl = (self.table.get_skill_level)(
            self.table.ctx,
            uuid_bytes.as_ptr(),
            skill_bytes.as_ptr(),
            skill_bytes.len(),
        );
        lvl.max(0)
    }

    fn get_skill_xp(&self, player: Uuid, skill: &str) -> f64 {
        let uuid_bytes = uuid_to_bytes(player);
        let skill_bytes = skill.as_bytes();
        let xp = (self.table.get_skill_xp)(
            self.table.ctx,
            uuid_bytes.as_ptr(),
            skill_bytes.as_ptr(),
            skill_bytes.len(),
        );
        if xp > 0 { xp as f64 } else { 0.0 }
    }

    fn get_power_level(&self, player: Uuid) -> i32 {
        let uuid_bytes = uuid_to_bytes(player);
        let power = (self.table.get_power_level)(self.table.ctx, uuid_bytes.as_ptr());
        power.max(0)
    }

    fn add_skill_xp(&self, player: Uuid, skill: &str, xp: f64) -> bool {
        let uuid_bytes = uuid_to_bytes(player);
        let skill_bytes = skill.as_bytes();
        let xp_i64 = if xp.is_finite() && xp > 0.0 {
            xp.round() as i64
        } else {
            0
        };
        (self.table.add_skill_xp)(
            self.table.ctx,
            uuid_bytes.as_ptr(),
            skill_bytes.as_ptr(),
            skill_bytes.len(),
            xp_i64,
        ) != 0
    }

    fn set_skill_level(&self, player: Uuid, skill: &str, level: i32) -> bool {
        let uuid_bytes = uuid_to_bytes(player);
        let skill_bytes = skill.as_bytes();
        (self.table.set_skill_level)(
            self.table.ctx,
            uuid_bytes.as_ptr(),
            skill_bytes.as_ptr(),
            skill_bytes.len(),
            level,
        ) != 0
    }

    fn get_top_json(&self, skill: &str, limit: i32) -> Option<String> {
        const MAX_JSON_BYTES: usize = 1024 * 1024;
        let skill_bytes = skill.as_bytes();
        let mut buf = vec![0u8; 8192];
        let mut n = (self.table.get_top_json)(
            self.table.ctx,
            skill_bytes.as_ptr(),
            skill_bytes.len(),
            limit.max(0) as u32,
            buf.as_mut_ptr(),
            buf.len(),
        );
        if n == 0 {
            return None;
        }
        if n > buf.len() {
            if n > MAX_JSON_BYTES {
                return None;
            }
            buf.resize(n, 0);
            n = (self.table.get_top_json)(
                self.table.ctx,
                skill_bytes.as_ptr(),
                skill_bytes.len(),
                limit.max(0) as u32,
                buf.as_mut_ptr(),
                buf.len(),
            );
            if n == 0 || n > buf.len() {
                return None;
            }
        }
        String::from_utf8(buf[..n].to_vec()).ok()
    }

    fn get_party_name(&self, player: Uuid) -> Option<String> {
        let uuid_bytes = uuid_to_bytes(player);
        let mut buf = [0u8; 256];
        let n = (self.table.get_party_name)(
            self.table.ctx,
            uuid_bytes.as_ptr(),
            buf.as_mut_ptr(),
            buf.len(),
        );
        if n == 0 {
            return None;
        }
        String::from_utf8(buf[..n.min(buf.len())].to_vec()).ok()
    }
}

/// Live host-backed provider that queries `soulshale.lifecycle::find_service("rpgskills.v1")`.
#[derive(Debug, Default)]
pub struct HostRpgSkillsProvider;

impl HostRpgSkillsProvider {
    fn lookup(&self) -> Option<&'static RpgSkillsServiceV1> {
        service::find::<RpgSkillsServiceV1>().ok().flatten()
    }
}

impl RpgSkillsProvider for HostRpgSkillsProvider {
    fn is_available(&self) -> bool {
        self.lookup().is_some()
    }

    fn get_skill_level(&self, player: Uuid, skill: &str) -> i32 {
        self.lookup()
            .map(|t| TableRpgSkillsProvider::new(t).get_skill_level(player, skill))
            .unwrap_or(0)
    }

    fn get_skill_xp(&self, player: Uuid, skill: &str) -> f64 {
        self.lookup()
            .map(|t| TableRpgSkillsProvider::new(t).get_skill_xp(player, skill))
            .unwrap_or(0.0)
    }

    fn get_power_level(&self, player: Uuid) -> i32 {
        self.lookup()
            .map(|t| TableRpgSkillsProvider::new(t).get_power_level(player))
            .unwrap_or(0)
    }

    fn add_skill_xp(&self, player: Uuid, skill: &str, xp: f64) -> bool {
        self.lookup()
            .is_some_and(|t| TableRpgSkillsProvider::new(t).add_skill_xp(player, skill, xp))
    }

    fn set_skill_level(&self, player: Uuid, skill: &str, level: i32) -> bool {
        self.lookup()
            .is_some_and(|t| TableRpgSkillsProvider::new(t).set_skill_level(player, skill, level))
    }

    fn get_top_json(&self, skill: &str, limit: i32) -> Option<String> {
        self.lookup()
            .and_then(|t| TableRpgSkillsProvider::new(t).get_top_json(skill, limit))
    }

    fn get_party_name(&self, player: Uuid) -> Option<String> {
        self.lookup()
            .and_then(|t| TableRpgSkillsProvider::new(t).get_party_name(player))
    }
}

/// Static `#[repr(C)]` vtable exported by `mcmmo-stats` as `"mcmmostats.v1"`.
#[repr(C)]
#[derive(Debug)]
pub struct McMmoStatsServiceV1 {
    /// Leading header at offset 0.
    pub header: ServiceHeader,
    /// Writes the player's available stat points into `out_points`.
    pub get_available_points: extern "C" fn(player: Uuid, out_points: *mut i32) -> Status,
    /// Writes the player's total earned stat points into `out_total`.
    pub get_total_points: extern "C" fn(player: Uuid, out_total: *mut i32) -> Status,
    /// Writes the player's allocated points for `stat` into `out_points`.
    pub get_allocated_stat:
        extern "C" fn(player: Uuid, stat: Str, out_points: *mut i32) -> Status,
    /// Writes the player's total effective bonus (allocated + passive) for `stat` into `out_bonus`.
    pub get_total_bonus: extern "C" fn(player: Uuid, stat: Str, out_bonus: *mut f64) -> Status,
    /// Grants `points` stat points to `player`.
    pub give_points: extern "C" fn(player: Uuid, points: i32) -> Status,
    /// Writes a JSON summary of the player's stats into `out_json`.
    pub get_stats_json: extern "C" fn(player: Uuid, out_json: *mut StrBuf) -> Status,
}

// SAFETY: `McMmoStatsServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and contains only
// ABI-safe header data and `extern "C"` function pointers.
unsafe impl ServiceTable for McMmoStatsServiceV1 {
    const NAME: &'static str = SERVICE_MCMMOSTATS_V1;
    const VERSION: u32 = MCMMOSTATS_V1_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

static GLOBAL_ENGINE: OnceLock<RwLock<Option<Arc<StatsEngine>>>> = OnceLock::new();

/// Installs or inspired by the runtime engine backing [`MCMMOSTATS_SERVICE_V1`].
pub fn set_global_engine(engine: Arc<StatsEngine>) {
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

fn current_engine() -> Option<Arc<StatsEngine>> {
    GLOBAL_ENGINE
        .get()
        .and_then(|cell| cell.read().as_ref().map(Arc::clone))
}

/// Static service table published under `"mcmmostats.v1"`.
pub static MCMMOSTATS_SERVICE_V1: McMmoStatsServiceV1 = McMmoStatsServiceV1 {
    header: ServiceHeader::for_table::<McMmoStatsServiceV1>(MCMMOSTATS_V1_VERSION),
    get_available_points: ffi_get_available_points,
    get_total_points: ffi_get_total_points,
    get_allocated_stat: ffi_get_allocated_stat,
    get_total_bonus: ffi_get_total_bonus,
    give_points: ffi_give_points,
    get_stats_json: ffi_get_stats_json,
};

/// Registers `mcmmostats.v1` with Soulshale's lifecycle service registry.
pub fn provide() -> soulshale_plugin::Result<()> {
    service::provide(&MCMMOSTATS_SERVICE_V1)
}

/// Withdraws `mcmmostats.v1` from Soulshale's lifecycle service registry.
pub fn withdraw() -> soulshale_plugin::Result<()> {
    service::withdraw::<McMmoStatsServiceV1>()
}

extern "C" fn ffi_get_available_points(player: Uuid, out_points: *mut i32) -> Status {
    catch_status_logged("mcmmostats.get_available_points", || {
        if player.is_nil() || out_points.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(engine) = current_engine() else {
            return status::NOT_FOUND;
        };
        let pts = engine.get_available_points(player);
        // SAFETY: `out_points` checked non-null; caller guarantees valid aligned pointer.
        unsafe { write_out(out_points, pts) }
    })
}

extern "C" fn ffi_get_total_points(player: Uuid, out_total: *mut i32) -> Status {
    catch_status_logged("mcmmostats.get_total_points", || {
        if player.is_nil() || out_total.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(engine) = current_engine() else {
            return status::NOT_FOUND;
        };
        let total = engine.get_total_points(player);
        // SAFETY: `out_total` checked non-null; caller guarantees valid aligned pointer.
        unsafe { write_out(out_total, total) }
    })
}

extern "C" fn ffi_get_allocated_stat(player: Uuid, stat: Str, out_points: *mut i32) -> Status {
    catch_status_logged("mcmmostats.get_allocated_stat", || {
        if player.is_nil() || out_points.is_null() {
            return status::INVALID_ARGUMENT;
        }
        // SAFETY: `stat` is borrowed for the duration of this FFI call.
        let stat_name = match unsafe { read_str(stat) } {
            Ok(s) if !s.trim().is_empty() => normalize_stat_id(s),
            _ => return status::INVALID_ARGUMENT,
        };
        let Some(engine) = current_engine() else {
            return status::NOT_FOUND;
        };
        let pts = engine.get_allocated_stat(player, &stat_name);
        // SAFETY: `out_points` checked non-null; caller guarantees valid aligned pointer.
        unsafe { write_out(out_points, pts) }
    })
}

extern "C" fn ffi_get_total_bonus(player: Uuid, stat: Str, out_bonus: *mut f64) -> Status {
    catch_status_logged("mcmmostats.get_total_bonus", || {
        if player.is_nil() || out_bonus.is_null() {
            return status::INVALID_ARGUMENT;
        }
        // SAFETY: `stat` is borrowed for the duration of this FFI call.
        let stat_name = match unsafe { read_str(stat) } {
            Ok(s) if !s.trim().is_empty() => normalize_stat_id(s),
            _ => return status::INVALID_ARGUMENT,
        };
        let Some(engine) = current_engine() else {
            return status::NOT_FOUND;
        };
        let bonus = engine.get_total_bonus(player, &stat_name);
        // SAFETY: `out_bonus` checked non-null; caller guarantees valid aligned pointer.
        unsafe { write_out(out_bonus, bonus) }
    })
}

extern "C" fn ffi_give_points(player: Uuid, points: i32) -> Status {
    catch_status_logged("mcmmostats.give_points", || {
        if player.is_nil() || points <= 0 {
            return status::INVALID_ARGUMENT;
        }
        let Some(engine) = current_engine() else {
            return status::NOT_FOUND;
        };
        match engine.give_points(player, None, points) {
            Ok(_) => status::OK,
            Err(_) => status::ERROR,
        }
    })
}

extern "C" fn ffi_get_stats_json(player: Uuid, out_json: *mut StrBuf) -> Status {
    catch_status_logged("mcmmostats.get_stats_json", || {
        if player.is_nil() || out_json.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(engine) = current_engine() else {
            return status::NOT_FOUND;
        };
        let json = engine.snapshot_json(player);
        // SAFETY: `out_json` checked non-null; caller guarantees valid `StrBuf`.
        unsafe { write_str_buf(&json, out_json) }
    })
}
