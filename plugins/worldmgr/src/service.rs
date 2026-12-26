//! `worldmgr.v1` C-ABI service table exported via [`abi_support::service::provide`]
//! for cross-plugin world metadata, spawn, and portal target queries.

use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status_logged, read_str, write_out, write_str_buf};
use abi_support::service::{ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Status, Str, StrBuf, status};

use crate::state::WorldState;

/// Registered Soulshale service name for `worldmgr`.
pub const SERVICE_WORLDMGR_V1: &str = "worldmgr.v1";
/// Contract version for [`WorldMgrServiceV1`].
pub const SERVICE_VERSION: u32 = 1;

/// `#[repr(C)]` spawn coordinate record returned by [`WorldMgrServiceV1::world_spawn`].
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WorldSpawnC {
    /// X coordinate.
    pub x: f64,
    /// Y coordinate.
    pub y: f64,
    /// Z coordinate.
    pub z: f64,
    /// Yaw angle in degrees.
    pub yaw: f32,
    /// Pitch angle in degrees.
    pub pitch: f32,
}

/// Versioned C-ABI service table published under `worldmgr.v1`.
#[repr(C)]
#[derive(Debug)]
pub struct WorldMgrServiceV1 {
    /// Leading header checked by [`abi_support::service::validate_table_header`].
    pub header: ServiceHeader,
    /// Writes a JSON array of all known world names (`["world","world_nether",...]`) into `out`.
    pub list_worlds: extern "C" fn(out: *mut StrBuf) -> Status,
    /// Writes the spawn point of `world` into `out`; returns `status::NOT_FOUND` if unknown.
    pub world_spawn: extern "C" fn(world: Str, out: *mut WorldSpawnC) -> Status,
    /// Writes a JSON object describing the resolved destination of portal `portal`
    /// (`{"world":"...","x":...,"y":...,"z":...,"yaw":...,"pitch":...,"label":"..."}`) into `out`.
    pub portal_target: extern "C" fn(portal: Str, out: *mut StrBuf) -> Status,
    /// Writes a JSON object with full metadata for `world` (`loaded`, `environment`, `difficulty`,
    /// `gamemode`, `pvp`, `hunger`, `keepInventory`, `displayName`) into `out`.
    pub world_metadata: extern "C" fn(world: Str, out: *mut StrBuf) -> Status,
}

// SAFETY: `WorldMgrServiceV1` is `#[repr(C)]`, places `ServiceHeader` at offset 0, contains only
// ABI-safe fields (`ServiceHeader` + `extern "C"` fn pointers), and matches `NAME`/`VERSION`.
unsafe impl ServiceTable for WorldMgrServiceV1 {
    const NAME: &'static str = SERVICE_WORLDMGR_V1;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

impl WorldMgrServiceV1 {
    /// Safe Rust helper querying `list_worlds` with automatic buffer resizing.
    pub fn list_worlds_json(&self) -> Result<String, Status> {
        call_str_buf(|out| (self.list_worlds)(out))
    }

    /// Safe Rust helper querying `world_spawn`.
    pub fn world_spawn_of(&self, world: &str) -> Result<WorldSpawnC, Status> {
        let mut out = WorldSpawnC::default();
        let st = (self.world_spawn)(Str::new(world), &raw mut out);
        if st == status::OK {
            Ok(out)
        } else {
            Err(st)
        }
    }

    /// Safe Rust helper querying `portal_target` with automatic buffer resizing.
    pub fn portal_target_json(&self, portal: &str) -> Result<String, Status> {
        call_str_buf(|out| (self.portal_target)(Str::new(portal), out))
    }

    /// Safe Rust helper querying `world_metadata` with automatic buffer resizing.
    pub fn world_metadata_json(&self, world: &str) -> Result<String, Status> {
        call_str_buf(|out| (self.world_metadata)(Str::new(world), out))
    }
}

fn call_str_buf(mut f: impl FnMut(*mut StrBuf) -> Status) -> Result<String, Status> {
    let mut storage = vec![0u8; 256];
    for _ in 0..2 {
        let mut buf = StrBuf {
            ptr: storage.as_mut_ptr(),
            cap: storage.len(),
            len: 0,
        };
        let st = f(&raw mut buf);
        if st == status::OK {
            storage.truncate(buf.len);
            return String::from_utf8(storage).map_err(|_| status::ERROR);
        }
        if st == status::BUFFER_TOO_SMALL && buf.len > storage.len() {
            storage.resize(buf.len, 0);
            continue;
        }
        return Err(st);
    }
    Err(status::BUFFER_TOO_SMALL)
}

static GLOBAL_STATE: OnceLock<RwLock<Option<Arc<WorldState>>>> = OnceLock::new();

/// Binds the active [`WorldState`] backing [`WORLDMGR_SERVICE_V1`].
pub fn set_global_state(state: Arc<WorldState>) {
    let cell = GLOBAL_STATE.get_or_init(|| RwLock::new(None));
    *cell.write() = Some(state);
}

/// Clears the active [`WorldState`] when the plugin disables.
pub fn clear_global_state() {
    if let Some(cell) = GLOBAL_STATE.get() {
        *cell.write() = None;
    }
}

fn current_state() -> Option<Arc<WorldState>> {
    GLOBAL_STATE.get().and_then(|c| c.read().clone())
}

/// Static `#[repr(C)]` vtable published as `worldmgr.v1`.
pub static WORLDMGR_SERVICE_V1: WorldMgrServiceV1 = WorldMgrServiceV1 {
    header: ServiceHeader::for_table::<WorldMgrServiceV1>(SERVICE_VERSION),
    list_worlds: ffi_list_worlds,
    world_spawn: ffi_world_spawn,
    portal_target: ffi_portal_target,
    world_metadata: ffi_world_metadata,
};

extern "C" fn ffi_list_worlds(out: *mut StrBuf) -> Status {
    catch_status_logged("worldmgr.list_worlds", || {
        let Some(state) = current_state() else {
            return status::DISABLED;
        };
        let names = state.all_world_names();
        let Ok(json) = serde_json::to_string(&names) else {
            return status::ERROR;
        };
        // SAFETY: `write_str_buf` validates `out` nullability and capacity before writing.
        unsafe { write_str_buf(&json, out) }
    })
}

extern "C" fn ffi_world_spawn(world: Str, out: *mut WorldSpawnC) -> Status {
    catch_status_logged("worldmgr.world_spawn", || {
        let Some(state) = current_state() else {
            return status::DISABLED;
        };
        // SAFETY: caller guarantees `world` is valid UTF-8 slice for this call.
        let name = match unsafe { read_str(world) } {
            Ok(s) => s,
            Err(code) => return code,
        };
        let Some(dest) = state.resolve_world_destination(name) else {
            return status::NOT_FOUND;
        };
        let rec = WorldSpawnC {
            x: dest.x,
            y: dest.y,
            z: dest.z,
            yaw: dest.yaw,
            pitch: dest.pitch,
        };
        // SAFETY: `write_out` checks null before writing.
        unsafe { write_out(out, rec) }
    })
}

extern "C" fn ffi_portal_target(portal: Str, out: *mut StrBuf) -> Status {
    catch_status_logged("worldmgr.portal_target", || {
        let Some(state) = current_state() else {
            return status::DISABLED;
        };
        // SAFETY: caller guarantees `portal` is valid for this call.
        let name = match unsafe { read_str(portal) } {
            Ok(s) => s,
            Err(code) => return code,
        };
        let portals = state.portals.read();
        let exists = portals.get(name).is_some();
        drop(portals);
        if !exists {
            return status::NOT_FOUND;
        }
        let Some(dest) = state.resolve_destination(name) else {
            return status::NOT_FOUND;
        };
        let payload = serde_json::json!({
            "world": dest.world,
            "x": dest.x,
            "y": dest.y,
            "z": dest.z,
            "yaw": dest.yaw,
            "pitch": dest.pitch,
            "label": dest.label,
        });
        let json = payload.to_string();
        // SAFETY: `write_str_buf` checks nullability and capacity.
        unsafe { write_str_buf(&json, out) }
    })
}

extern "C" fn ffi_world_metadata(world: Str, out: *mut StrBuf) -> Status {
    catch_status_logged("worldmgr.world_metadata", || {
        let Some(state) = current_state() else {
            return status::DISABLED;
        };
        // SAFETY: caller guarantees `world` is valid for this call.
        let name = match unsafe { read_str(world) } {
            Ok(s) => s,
            Err(code) => return code,
        };
        let Some((canonical, cfg)) = state.get_world_config(name) else {
            return status::NOT_FOUND;
        };
        let payload = serde_json::json!({
            "name": canonical,
            "loaded": cfg.loaded,
            "environment": cfg.environment.as_str(),
            "difficulty": cfg.difficulty.as_str(),
            "gamemode": cfg.gamemode.as_str(),
            "pvp": cfg.pvp,
            "hunger": cfg.hunger,
            "healthRegen": cfg.health_regen,
            "keepInventory": cfg.keep_inventory,
            "displayName": cfg.display_name,
            "playerLimit": cfg.player_limit,
        });
        let json = payload.to_string();
        // SAFETY: `write_str_buf` checks nullability and capacity.
        unsafe { write_str_buf(&json, out) }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{SavedLocation, WorldConfig, WorldDifficulty};
    use crate::portals::PortalEntry;
    use abi_support::service::validate_table_header;
    use std::ffi::c_void;

    #[test]
    fn worldmgr_v1_service_roundtrip_and_not_found() {
        let dir = std::env::temp_dir().join(format!("worldmgr_svc_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let state = WorldState::load_from_exact_dir(&dir);
        state.worlds.write().worlds.insert(
            "hub".to_owned(),
            WorldConfig {
                difficulty: WorldDifficulty::Peaceful,
                pvp: false,
                spawn: Some(SavedLocation::new(None, 12.5, 80.0, -3.5, 90.0, 0.0)),
                ..WorldConfig::default()
            },
        );
        state.portals.write().insert(PortalEntry::new(
            "to_hub",
            "hub",
            12.5,
            80.0,
            -3.5,
            90.0,
            0.0,
            None,
        ));
        set_global_state(Arc::clone(&state));

        let ptr = (&raw const WORLDMGR_SERVICE_V1).cast::<c_void>();
        // SAFETY: `WORLDMGR_SERVICE_V1` is a valid static `#[repr(C)]` service table.
        let svc = unsafe { validate_table_header::<WorldMgrServiceV1>(ptr, 1, 1) }
            .expect("valid v1 table");

        let list = svc.list_worlds_json().expect("list_worlds");
        assert!(list.contains("\"hub\""));

        let sp = svc.world_spawn_of("HUB").expect("world_spawn");
        assert_eq!(sp.x, 12.5);
        assert_eq!(sp.y, 80.0);
        assert_eq!(sp.yaw, 90.0);
        assert_eq!(svc.world_spawn_of("missing"), Err(status::NOT_FOUND));

        let portal_json = svc.portal_target_json("to_hub").expect("portal_target");
        assert!(portal_json.contains("\"hub\""));
        assert!(portal_json.contains("12.5"));
        assert_eq!(svc.portal_target_json("nope"), Err(status::NOT_FOUND));

        let meta = svc.world_metadata_json("hub").expect("world_metadata");
        assert!(meta.contains("\"PEACEFUL\""));
        assert!(meta.contains("\"pvp\":false"));

        clear_global_state();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
