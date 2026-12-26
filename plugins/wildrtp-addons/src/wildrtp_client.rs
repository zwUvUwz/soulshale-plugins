//! Shared C-ABI consumer for the optional `wildrtp.v1` service exported by `wildrtp`.
//!
//! Layout matches `wildrtp`'s `WildRtpServiceV1` field-for-field and degrades gracefully
//! whenever `wildrtp` is absent.

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::slice;
use std::sync::{Arc, OnceLock};

use abi_support::service::{self, ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use uuid::Uuid as StdUuid;

use crate::addons::AddonEngine;
use crate::storage::StoredLocation;

/// Canonical service name exported by `wildrtp`.
pub const SERVICE_WILDRTP_V1: &str = "wildrtp.v1";
/// Contract version of `wildrtp.v1`.
pub const SERVICE_WILDRTP_VERSION: u32 = 1;

/// C-ABI callback invoked by `wildrtp` whenever a player completes an RTP.
pub type OnRtpCallback = extern "C" fn(
    cb_ctx: *const c_void,
    uuid_bytes: *const u8,
    name_ptr: *const u8,
    name_len: usize,
    from_world_ptr: *const u8,
    from_world_len: usize,
    from_x: f64,
    from_y: f64,
    from_z: f64,
    to_world_ptr: *const u8,
    to_world_len: usize,
    to_x: f64,
    to_y: f64,
    to_z: f64,
);

/// Exact `#[repr(C)]` vtable contract shared with `wildrtp` (`"wildrtp.v1"`).
#[repr(C)]
#[derive(Debug)]
pub struct WildRtpServiceV1 {
    /// Leading header at offset 0 (`version = 1`, `size = size_of::<WildRtpServiceV1>()`).
    pub header: ServiceHeader,
    /// Returns `1` if RTP is enabled in the named world, else `0`.
    pub is_world_enabled:
        extern "C" fn(ctx: *const c_void, world_ptr: *const u8, world_len: usize) -> u8,
    /// Returns remaining cooldown seconds (`0` if ready, `< 0` on error).
    pub get_cooldown_remaining_secs: extern "C" fn(
        ctx: *const c_void,
        uuid_bytes: *const u8,
        world_ptr: *const u8,
        world_len: usize,
    ) -> i64,
    /// Returns total recorded RTP count for the player (`< 0` on error).
    pub get_player_rtp_count: extern "C" fn(ctx: *const c_void, uuid_bytes: *const u8) -> i64,
    /// Records an RTP event inside `wildrtp`; returns `1` on success, `0` otherwise.
    pub record_rtp_event: extern "C" fn(
        ctx: *const c_void,
        uuid_bytes: *const u8,
        from_world_ptr: *const u8,
        from_world_len: usize,
        from_x: f64,
        from_y: f64,
        from_z: f64,
        to_world_ptr: *const u8,
        to_world_len: usize,
        to_x: f64,
        to_y: f64,
        to_z: f64,
    ) -> u8,
    /// Registers an RTP listener callback; returns `1` on success, `0` otherwise.
    pub register_listener:
        extern "C" fn(ctx: *const c_void, cb_ctx: *const c_void, on_rtp: OnRtpCallback) -> u8,
    /// Triggers an RTP for `uuid_bytes` in `world`; returns `1` if triggered, `0` otherwise.
    pub trigger_rtp: extern "C" fn(
        ctx: *const c_void,
        uuid_bytes: *const u8,
        world_ptr: *const u8,
        world_len: usize,
        bypass_cooldown: u8,
        bypass_cost: u8,
    ) -> u8,
    /// Opaque provider context passed as the first argument to every function pointer above.
    pub ctx: *const c_void,
}

// SAFETY: `WildRtpServiceV1` is a static immutable C-ABI vtable whose provider context and
// function pointers are thread-safe to invoke across concurrent plugin threads.
unsafe impl Sync for WildRtpServiceV1 {}
// SAFETY: `WildRtpServiceV1` is a static immutable C-ABI vtable safe to share across threads.
unsafe impl Send for WildRtpServiceV1 {}

// SAFETY: `WildRtpServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and only
// contains ABI-safe `extern "C"` fn pointers and an opaque pointer.
unsafe impl ServiceTable for WildRtpServiceV1 {
    const NAME: &'static str = SERVICE_WILDRTP_V1;
    const VERSION: u32 = SERVICE_WILDRTP_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

/// Pure Rust representation of an RTP event delivered by `wildrtp.v1`.
#[derive(Clone, Debug, PartialEq)]
pub struct RtpEventData {
    /// Teleported player's UUID.
    pub uuid: StdUuid,
    /// Teleported player's username.
    pub name: String,
    /// Origin location prior to RTP.
    pub from: StoredLocation,
    /// Destination location after RTP.
    pub to: StoredLocation,
}

/// Safe ergonomic wrapper around a validated `&'static WildRtpServiceV1` table.
#[derive(Clone, Copy, Debug)]
pub struct WildRtpClient {
    table: &'static WildRtpServiceV1,
}

impl WildRtpClient {
    /// Wraps an already-validated static `WildRtpServiceV1` table.
    pub const fn from_table(table: &'static WildRtpServiceV1) -> Self {
        Self { table }
    }

    /// Consumes the optional `"wildrtp.v1"` service from the Soulshale host.
    /// Returns `None` cleanly if `wildrtp` is not loaded or has an incompatible header.
    pub fn consume() -> Option<Self> {
        match service::find::<WildRtpServiceV1>() {
            Ok(Some(table)) => Some(Self { table }),
            Ok(None) | Err(_) => None,
        }
    }

    /// Returns `true` if `wildrtp` has RTP enabled in `world`.
    pub fn is_world_enabled(&self, world: &str) -> bool {
        (self.table.is_world_enabled)(self.table.ctx, world.as_ptr(), world.len()) != 0
    }

    /// Returns remaining RTP cooldown in seconds for `uuid` in `world`.
    pub fn get_cooldown_remaining_secs(&self, uuid: StdUuid, world: &str) -> i64 {
        let bytes = uuid.as_bytes();
        (self.table.get_cooldown_remaining_secs)(
            self.table.ctx,
            bytes.as_ptr(),
            world.as_ptr(),
            world.len(),
        )
    }

    /// Returns the total RTP count tracked by `wildrtp` for `uuid`.
    pub fn get_player_rtp_count(&self, uuid: StdUuid) -> i64 {
        let bytes = uuid.as_bytes();
        (self.table.get_player_rtp_count)(self.table.ctx, bytes.as_ptr())
    }

    /// Records an RTP event with `wildrtp`.
    pub fn record_rtp_event(&self, uuid: StdUuid, from: &StoredLocation, to: &StoredLocation) -> bool {
        let bytes = uuid.as_bytes();
        (self.table.record_rtp_event)(
            self.table.ctx,
            bytes.as_ptr(),
            from.world.as_ptr(),
            from.world.len(),
            from.x,
            from.y,
            from.z,
            to.world.as_ptr(),
            to.world.len(),
            to.x,
            to.y,
            to.z,
        ) != 0
    }

    /// Registers a listener callback with `wildrtp`.
    pub fn register_listener(&self, cb_ctx: *const c_void, on_rtp: OnRtpCallback) -> bool {
        (self.table.register_listener)(self.table.ctx, cb_ctx, on_rtp) != 0
    }

    /// Triggers an RTP for `uuid` in `world` (empty world = player's current world).
    pub fn trigger_rtp(
        &self,
        uuid: StdUuid,
        world: &str,
        bypass_cooldown: bool,
        bypass_cost: bool,
    ) -> bool {
        let bytes = uuid.as_bytes();
        (self.table.trigger_rtp)(
            self.table.ctx,
            bytes.as_ptr(),
            world.as_ptr(),
            world.len(),
            u8::from(bypass_cooldown),
            u8::from(bypass_cost),
        ) != 0
    }
}

static LISTENER_ENGINE: OnceLock<RwLock<Option<Arc<AddonEngine>>>> = OnceLock::new();

/// Installs the active [`AddonEngine`] that handles incoming `wildrtp.v1` RTP callbacks.
pub fn set_listener_engine(engine: Arc<AddonEngine>) {
    if let Some(cell) = LISTENER_ENGINE.get() {
        *cell.write() = Some(engine);
    } else {
        let _ = LISTENER_ENGINE.set(RwLock::new(Some(engine)));
    }
}

/// Clears the global listener engine on plugin disable so late callbacks safely no-op.
pub fn clear_listener_engine() {
    if let Some(cell) = LISTENER_ENGINE.get() {
        *cell.write() = None;
    }
}

fn current_listener_engine() -> Option<Arc<AddonEngine>> {
    LISTENER_ENGINE
        .get()
        .and_then(|cell| cell.read().as_ref().map(Arc::clone))
}

/// Safely reads a UTF-8 string slice from an FFI pointer + length pair.
///
/// # Safety
/// If `ptr` is non-null and `len > 0`, `ptr` must point to `len` readable bytes valid for this call.
unsafe fn read_utf8_lossy(ptr: *const u8, len: usize) -> String {
    if ptr.is_null() || len == 0 {
        return String::new();
    }
    // SAFETY: Caller guarantees `ptr` is valid for `len` bytes during this FFI callback.
    let bytes = unsafe { slice::from_raw_parts(ptr, len) };
    String::from_utf8_lossy(bytes).into_owned()
}

/// Safely reads a 16-byte UUID from an FFI pointer.
///
/// # Safety
/// If `ptr` is non-null, it must point to 16 readable bytes.
unsafe fn read_uuid(ptr: *const u8) -> Option<StdUuid> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: Caller guarantees `ptr` points to 16 readable UUID bytes.
    let bytes = unsafe { slice::from_raw_parts(ptr, 16) };
    let arr: [u8; 16] = bytes.try_into().ok()?;
    Some(StdUuid::from_bytes(arr))
}

/// `extern "C"` callback passed to `wildrtp.v1::register_listener`.
///
/// Never unwinds across FFI and safely no-ops if the plugin has been disabled or pointers are null.
pub(crate) extern "C" fn on_wildrtp_event(
    _cb_ctx: *const c_void,
    uuid_bytes: *const u8,
    name_ptr: *const u8,
    name_len: usize,
    from_world_ptr: *const u8,
    from_world_len: usize,
    from_x: f64,
    from_y: f64,
    from_z: f64,
    to_world_ptr: *const u8,
    to_world_len: usize,
    to_x: f64,
    to_y: f64,
    to_z: f64,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let Some(engine) = current_listener_engine() else {
            return;
        };
        // SAFETY: `wildrtp.v1` passes valid 16-byte UUID and UTF-8 string slices for the duration
        // of this callback; null pointers are guarded inside each helper.
        let Some(uuid) = (unsafe { read_uuid(uuid_bytes) }) else {
            return;
        };
        // SAFETY: Validated non-null/non-zero length inside `read_utf8_lossy`.
        let name = unsafe { read_utf8_lossy(name_ptr, name_len) };
        // SAFETY: Validated non-null/non-zero length inside `read_utf8_lossy`.
        let from_world = unsafe { read_utf8_lossy(from_world_ptr, from_world_len) };
        // SAFETY: Validated non-null/non-zero length inside `read_utf8_lossy`.
        let to_world = unsafe { read_utf8_lossy(to_world_ptr, to_world_len) };

        let event = RtpEventData {
            uuid,
            name: if name.is_empty() {
                uuid.hyphenated().to_string()
            } else {
                name
            },
            from: StoredLocation::new(from_world, from_x, from_y, from_z, 0.0, 0.0),
            to: StoredLocation::new(to_world, to_x, to_y, to_z, 0.0, 0.0),
        };
        engine.handle_rtp_event(&event, true);
    }));
}
