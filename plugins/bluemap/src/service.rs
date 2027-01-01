//! Versioned `#[repr(C)]` C-ABI service `bluemap.v1` published via `abi_support::service`.
//!
//! Allows plugins such as `claimcore` to synchronize 2D polygons (`shape`), 3D extruded regions
//! (`extrude`), and marker layers (`MarkerSetMeta`) without touching HTTP or internal state.

use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status_logged, read_str, write_out, write_str_buf};
use abi_support::service::{self, ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Status, Str, StrBuf, status};

use crate::engine::{BlueMapEngine, MarkerSetMeta, ShapeMarker};

/// Canonical service registry name for `bluemap.v1`.
pub const SERVICE_BLUEMAP_V1: &str = "bluemap.v1";
/// Contract version of `bluemap.v1`.
pub const BLUEMAP_VERSION: u32 = 1;

/// Static `#[repr(C)]` vtable exposed as `bluemap.v1`.
#[repr(C)]
#[derive(Debug)]
pub struct BlueMapServiceV1 {
    /// Leading header at offset 0 for ABI version and byte-size validation.
    pub header: ServiceHeader,
    /// Writes `1` if BlueMap engine is active (and webserver enabled), else `0`.
    pub is_enabled: extern "C" fn(out_enabled: *mut u8) -> Status,
    /// Resolves the BlueMap `map_id` corresponding to a world/folder name.
    pub map_id_for_world: extern "C" fn(world: Str, out_map_id: *mut StrBuf) -> Status,
    /// Upserts a single `ShapeMarker` JSON object into the given map and set metadata JSON.
    pub upsert_shape_json:
        extern "C" fn(map_id: Str, set_meta_json: Str, marker_json: Str) -> Status,
    /// Removes a marker (POI or shape) by id from `set_id` on `map_id`.
    pub remove_marker: extern "C" fn(map_id: Str, set_id: Str, marker_id: Str) -> Status,
    /// Atomically inspired by all shape markers belonging to a set described by `set_meta_json`.
    pub replace_set_json:
        extern "C" fn(map_id: Str, set_meta_json: Str, markers_json: Str) -> Status,
}

// SAFETY: `BlueMapServiceV1` is `#[repr(C)]`, places `ServiceHeader` at offset 0, and exposes
// only ABI-safe `extern "C"` function pointers.
unsafe impl ServiceTable for BlueMapServiceV1 {
    const NAME: &'static str = SERVICE_BLUEMAP_V1;
    const VERSION: u32 = BLUEMAP_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

static GLOBAL_ENGINE: OnceLock<RwLock<Option<Arc<BlueMapEngine>>>> = OnceLock::new();

/// Installs or inspired by the runtime engine backing [`BLUEMAP_SERVICE_V1`].
pub fn set_global_engine(engine: Arc<BlueMapEngine>) {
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

fn current_engine() -> Option<Arc<BlueMapEngine>> {
    GLOBAL_ENGINE
        .get()
        .and_then(|cell| cell.read().as_ref().map(Arc::clone))
}

/// Static service table published under `"bluemap.v1"`.
pub static BLUEMAP_SERVICE_V1: BlueMapServiceV1 = BlueMapServiceV1 {
    header: ServiceHeader::for_table::<BlueMapServiceV1>(BLUEMAP_VERSION),
    is_enabled: ffi_is_enabled,
    map_id_for_world: ffi_map_id_for_world,
    upsert_shape_json: ffi_upsert_shape_json,
    remove_marker: ffi_remove_marker,
    replace_set_json: ffi_replace_set_json,
};

/// Registers `bluemap.v1` with the host service registry.
pub fn provide() -> soulshale_plugin::Result<()> {
    service::provide(&BLUEMAP_SERVICE_V1)
}

/// Withdraws `bluemap.v1` from the host service registry.
pub fn withdraw() -> soulshale_plugin::Result<()> {
    service::withdraw::<BlueMapServiceV1>()
}

extern "C" fn ffi_is_enabled(out_enabled: *mut u8) -> Status {
    catch_status_logged("bluemap.is_enabled", || {
        if out_enabled.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let enabled = current_engine().is_some_and(|e| e.config().webserver.enabled);
        // SAFETY: `out_enabled` verified non-null; caller guarantees valid aligned pointer.
        unsafe { write_out(out_enabled, u8::from(enabled)) }
    })
}

extern "C" fn ffi_map_id_for_world(world: Str, out_map_id: *mut StrBuf) -> Status {
    catch_status_logged("bluemap.map_id_for_world", || {
        if out_map_id.is_null() {
            return status::INVALID_ARGUMENT;
        }
        // SAFETY: Caller passes valid UTF-8 `Str` for the duration of this call.
        let Ok(world_name) = (unsafe { read_str(world) }) else {
            return status::INVALID_ARGUMENT;
        };
        let Some(engine) = current_engine() else {
            return status::NOT_FOUND;
        };
        let map_id = engine.config().map_id_for_world(world_name);
        // SAFETY: `out_map_id` verified non-null; `write_str_buf` validates buffer capacity.
        unsafe { write_str_buf(&map_id, out_map_id) }
    })
}

extern "C" fn ffi_upsert_shape_json(
    map_id: Str,
    set_meta_json: Str,
    marker_json: Str,
) -> Status {
    catch_status_logged("bluemap.upsert_shape_json", || {
        // SAFETY: Caller passes valid UTF-8 `Str` slices for the duration of this call.
        let Ok(map_str) = (unsafe { read_str(map_id) }) else {
            return status::INVALID_ARGUMENT;
        };
        // SAFETY: Same as above.
        let Ok(meta_str) = (unsafe { read_str(set_meta_json) }) else {
            return status::INVALID_ARGUMENT;
        };
        // SAFETY: Same as above.
        let Ok(marker_str) = (unsafe { read_str(marker_json) }) else {
            return status::INVALID_ARGUMENT;
        };
        let Some(engine) = current_engine() else {
            return status::NOT_FOUND;
        };
        let meta: MarkerSetMeta = match serde_json::from_str(meta_str) {
            Ok(m) => m,
            Err(_) => return status::INVALID_ARGUMENT,
        };
        let marker: ShapeMarker = match serde_json::from_str(marker_str) {
            Ok(m) => m,
            Err(_) => return status::INVALID_ARGUMENT,
        };
        match engine.upsert_shape(map_str, meta, marker) {
            Ok(_) => status::OK,
            Err(_) => status::INVALID_ARGUMENT,
        }
    })
}

extern "C" fn ffi_remove_marker(map_id: Str, set_id: Str, marker_id: Str) -> Status {
    catch_status_logged("bluemap.remove_marker", || {
        // SAFETY: Caller passes valid UTF-8 `Str` slices for the duration of this call.
        let Ok(map_str) = (unsafe { read_str(map_id) }) else {
            return status::INVALID_ARGUMENT;
        };
        // SAFETY: Same as above.
        let Ok(set_str) = (unsafe { read_str(set_id) }) else {
            return status::INVALID_ARGUMENT;
        };
        // SAFETY: Same as above.
        let Ok(id_str) = (unsafe { read_str(marker_id) }) else {
            return status::INVALID_ARGUMENT;
        };
        let Some(engine) = current_engine() else {
            return status::NOT_FOUND;
        };
        match engine.remove_marker_in_set(map_str, set_str, id_str) {
            Ok(true) => status::OK,
            Ok(false) => status::NOT_FOUND,
            Err(_) => status::ERROR,
        }
    })
}

extern "C" fn ffi_replace_set_json(
    map_id: Str,
    set_meta_json: Str,
    markers_json: Str,
) -> Status {
    catch_status_logged("bluemap.replace_set_json", || {
        // SAFETY: Caller passes valid UTF-8 `Str` slices for the duration of this call.
        let Ok(map_str) = (unsafe { read_str(map_id) }) else {
            return status::INVALID_ARGUMENT;
        };
        // SAFETY: Same as above.
        let Ok(meta_str) = (unsafe { read_str(set_meta_json) }) else {
            return status::INVALID_ARGUMENT;
        };
        // SAFETY: Same as above.
        let Ok(markers_str) = (unsafe { read_str(markers_json) }) else {
            return status::INVALID_ARGUMENT;
        };
        let Some(engine) = current_engine() else {
            return status::NOT_FOUND;
        };
        let meta: MarkerSetMeta = match serde_json::from_str(meta_str) {
            Ok(m) => m,
            Err(_) => return status::INVALID_ARGUMENT,
        };
        let markers: Vec<ShapeMarker> = match serde_json::from_str(markers_str) {
            Ok(list) => list,
            Err(_) => return status::INVALID_ARGUMENT,
        };
        match engine.replace_shape_set(map_str, meta, markers) {
            Ok(_) => status::OK,
            Err(_) => status::INVALID_ARGUMENT,
        }
    })
}
