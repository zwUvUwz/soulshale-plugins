//! Optional C-ABI interoperability bridges for Soulshale sibling plugins.
//!
//! Every lookup uses `abi_support::service::find_named` and fails softly when optional plugins
//! are absent, ensuring `claimcore` runs standalone without hard dependencies.

pub mod mythic_pets;
pub mod nieko_bridge;

use abi_support::service::{SERVICE_POINTLEDGER_V1, ServiceHeader, find_named};
use soulshale_plugin::abi::{Bool, Status, Str, StrBuf, Uuid, status};

/// Matching `#[repr(C)]` layout for `pvpcontrol.v1`.
#[repr(C)]
#[derive(Debug)]
pub struct PvpControlServiceV1 {
    pub header: ServiceHeader,
    pub is_in_combat: extern "C" fn(player: Uuid, out_in_combat: *mut Bool) -> Status,
    pub is_pvp_enabled: extern "C" fn(player: Uuid, out_enabled: *mut Bool) -> Status,
    pub is_newbie: extern "C" fn(player: Uuid, out_newbie: *mut Bool) -> Status,
}

/// Matching `#[repr(C)]` layout for `pointledger.v1`.
#[repr(C)]
#[derive(Debug)]
pub struct PointLedgerServiceV1 {
    pub header: ServiceHeader,
    pub get_points: extern "C" fn(uuid: Uuid, out_points: *mut i64) -> Status,
    pub give_points: extern "C" fn(uuid: Uuid, amount: i64, out_balance: *mut i64) -> Status,
    pub take_points: extern "C" fn(uuid: Uuid, amount: i64, out_balance: *mut i64) -> Status,
    pub set_points: extern "C" fn(uuid: Uuid, amount: i64, out_balance: *mut i64) -> Status,
    pub reset_points: extern "C" fn(uuid: Uuid, out_balance: *mut i64) -> Status,
    pub leaderboard_len: extern "C" fn(out_len: *mut u32) -> Status,
    pub leaderboard_entry: extern "C" fn(
        index: u32,
        out_uuid: *mut Uuid,
        out_name: *mut StrBuf,
        out_points: *mut i64,
    ) -> Status,
}

/// Matching `#[repr(C)]` layout for `regionedit.v1::SelectionBoxV1`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct SelectionBoxV1 {
    pub min_x: i32,
    pub min_y: i32,
    pub min_z: i32,
    pub max_x: i32,
    pub max_y: i32,
    pub max_z: i32,
    pub volume: u64,
}

/// Matching `#[repr(C)]` layout for `regionedit.v1`.
#[repr(C)]
#[derive(Debug)]
pub struct RegionEditServiceV1 {
    pub header: ServiceHeader,
    pub get_selection: extern "C" fn(player: Uuid, out: *mut SelectionBoxV1) -> Status,
    pub get_clipboard_stats: extern "C" fn(player: Uuid, out: *mut std::ffi::c_void) -> Status,
    pub get_undo_depth: extern "C" fn(player: Uuid, out_depth: *mut u32) -> Status,
    pub get_redo_depth: extern "C" fn(player: Uuid, out_depth: *mut u32) -> Status,
    pub active_sessions: extern "C" fn(out_count: *mut u32) -> Status,
}

/// Matching `#[repr(C)]` layout for `bluemap.v1`.
#[repr(C)]
#[derive(Debug)]
pub struct BlueMapServiceV1 {
    pub header: ServiceHeader,
    pub is_enabled: extern "C" fn(out_enabled: *mut u8) -> Status,
    pub map_id_for_world: extern "C" fn(world: Str, out_map_id: *mut StrBuf) -> Status,
    pub upsert_shape_json:
        extern "C" fn(map_id: Str, set_meta_json: Str, marker_json: Str) -> Status,
    pub remove_marker: extern "C" fn(map_id: Str, set_id: Str, marker_id: Str) -> Status,
    pub replace_set_json:
        extern "C" fn(map_id: Str, set_meta_json: Str, markers_json: Str) -> Status,
}

/// Queries `pvpcontrol.v1::is_in_combat(player)`. Returns `false` if unavailable.
pub fn is_in_combat(player: Uuid) -> bool {
    // SAFETY: Matches `plugins/pvpcontrol/src/service.rs` `PvpControlServiceV1` v1 layout.
    let Ok(Some(svc)) = (unsafe { find_named::<PvpControlServiceV1>("pvpcontrol.v1", 1) }) else {
        return false;
    };
    let mut flag: Bool = 0;
    (svc.is_in_combat)(player, &raw mut flag) == status::OK && flag != 0
}

/// Reads `pointledger.v1` balance if available.
pub fn points_balance(player: Uuid) -> Option<i64> {
    // SAFETY: Matches `plugins/pointledger/src/service.rs` `PointLedgerServiceV1` v1 layout.
    let Ok(Some(svc)) = (unsafe { find_named::<PointLedgerServiceV1>(SERVICE_POINTLEDGER_V1, 1) })
    else {
        return None;
    };
    let mut out = 0i64;
    ((svc.get_points)(player, &raw mut out) == status::OK).then_some(out)
}

/// Withdraws `amount` points via `pointledger.v1`.
pub fn take_points(player: Uuid, amount: i64) -> Result<i64, String> {
    // SAFETY: Matches `PointLedgerServiceV1` v1 layout.
    let Ok(Some(svc)) = (unsafe { find_named::<PointLedgerServiceV1>(SERVICE_POINTLEDGER_V1, 1) })
    else {
        return Err("pointledger unavailable".to_owned());
    };
    let mut bal = 0i64;
    let st = (svc.take_points)(player, amount, &raw mut bal);
    if st == status::OK {
        Ok(bal)
    } else if st == status::DENIED {
        Err("insufficient_points".to_owned())
    } else {
        Err(format!("pointledger error status={st}"))
    }
}

/// Deposits `amount` points via `pointledger.v1`.
pub fn give_points(player: Uuid, amount: i64) -> Result<i64, String> {
    // SAFETY: Matches `PointLedgerServiceV1` v1 layout.
    let Ok(Some(svc)) = (unsafe { find_named::<PointLedgerServiceV1>(SERVICE_POINTLEDGER_V1, 1) })
    else {
        return Err("pointledger unavailable".to_owned());
    };
    let mut bal = 0i64;
    let st = (svc.give_points)(player, amount, &raw mut bal);
    if st == status::OK {
        Ok(bal)
    } else {
        Err(format!("pointledger error status={st}"))
    }
}

/// Queries player's active cuboid selection from `regionedit.v1`.
pub fn regionedit_selection(player: Uuid) -> Option<SelectionBoxV1> {
    // SAFETY: Matches `plugins/regionedit/src/service.rs` `RegionEditServiceV1` v1 layout.
    let Ok(Some(svc)) = (unsafe { find_named::<RegionEditServiceV1>("regionedit.v1", 1) }) else {
        return None;
    };
    let mut out = SelectionBoxV1::default();
    ((svc.get_selection)(player, &raw mut out) == status::OK).then_some(out)
}

/// Looks up `bluemap.v1` service table if loaded.
pub fn find_bluemap() -> Option<&'static BlueMapServiceV1> {
    // SAFETY: Matches `plugins/bluemap/src/service.rs` `BlueMapServiceV1` v1 layout.
    unsafe { find_named::<BlueMapServiceV1>("bluemap.v1", 1) }.ok().flatten()
}

/// Helper: checks whether optional plugin services are currently online.
pub fn integration_status() -> Vec<(&'static str, bool)> {
    let mythic = abi_support::service::find::<mythic_abi::MythicMobsServiceV1>()
        .ok()
        .flatten()
        .is_some();
    let nieko = nieko_bridge::is_available();
    let bm = find_bluemap().is_some();
    // SAFETY: Read-only header checks for sibling v1 service names.
    let pvp = unsafe { find_named::<PvpControlServiceV1>("pvpcontrol.v1", 1) }
        .ok()
        .flatten()
        .is_some();
    // SAFETY: Read-only header check.
    let re = unsafe { find_named::<RegionEditServiceV1>("regionedit.v1", 1) }
        .ok()
        .flatten()
        .is_some();
    // SAFETY: Read-only header check.
    let pts = unsafe { find_named::<PointLedgerServiceV1>(SERVICE_POINTLEDGER_V1, 1) }
        .ok()
        .flatten()
        .is_some();
    vec![
        ("mythicmobs.v1", mythic),
        ("nieko.v1", nieko),
        ("bluemap.v1", bm),
        ("pvpcontrol.v1", pvp),
        ("regionedit.v1", re),
        ("pointledger.v1", pts),
    ]
}
