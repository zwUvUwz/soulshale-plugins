//! Shared C-ABI service `wildrtp.v1` exposed via `abi_support::service` for `wildrtp-addons`
//! and other native Rust Soulshale plugins.
//!
//! Layout is `#[repr(C)]` with [`ServiceHeader`] at offset 0 and MUST remain ABI-identical
//! to `wildrtp-addons`.

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::sync::{Arc, OnceLock};

use abi_support::service::{self, ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use uuid::Uuid;

use crate::RuntimeSnapshot;
use crate::storage::{CooldownStatus, RtpStorage, now_epoch_ms};

/// Registered service name for `wildrtp.v1`.
pub const SERVICE_WILDRTP_V1: &str = "wildrtp.v1";
/// Contract version for `wildrtp.v1`.
pub const SERVICE_VERSION: u32 = 1;

/// C-ABI listener callback signature fired whenever a player completes an RTP.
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

/// Internal hook invoked by `WildRtpServiceV1::trigger_rtp`.
pub type TriggerRtpHook =
    Arc<dyn Fn(Uuid, Option<String>, bool, bool) -> bool + Send + Sync + 'static>;

/// Registered C-ABI RTP event listener entry.
#[derive(Clone, Copy, Debug)]
struct ListenerEntry {
    cb_ctx_addr: usize,
    on_rtp: OnRtpCallback,
}

/// Shared runtime handles backing [`WILDRTP_SERVICE_V1`].
pub struct RtpServiceState {
    /// Active hot-reloadable runtime snapshot.
    pub runtime: Arc<RwLock<Arc<RuntimeSnapshot>>>,
    /// Persistent SQLite storage.
    pub storage: Arc<RtpStorage>,
    /// Optional runtime trigger handler installed by the plugin.
    pub trigger_hook: RwLock<Option<TriggerRtpHook>>,
    /// Subscribers registered via `register_listener`.
    listeners: RwLock<Vec<ListenerEntry>>,
}

impl std::fmt::Debug for RtpServiceState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RtpServiceState")
            .field("listeners_count", &self.listeners.read().len())
            .finish_non_exhaustive()
    }
}

impl RtpServiceState {
    /// Creates a new service state handle.
    pub fn new(
        runtime: Arc<RwLock<Arc<RuntimeSnapshot>>>,
        storage: Arc<RtpStorage>,
        trigger_hook: Option<TriggerRtpHook>,
    ) -> Self {
        Self {
            runtime,
            storage,
            trigger_hook: RwLock::new(trigger_hook),
            listeners: RwLock::new(Vec::new()),
        }
    }

    /// Registers a C-ABI listener, deduplicating identical `(cb_ctx, on_rtp)` pairs.
    pub fn add_listener(&self, cb_ctx: *const c_void, on_rtp: OnRtpCallback) {
        let addr = cb_ctx as usize;
        let fn_addr = on_rtp as usize;
        let mut guard = self.listeners.write();
        if !guard
            .iter()
            .any(|e| e.cb_ctx_addr == addr && (e.on_rtp as usize) == fn_addr)
        {
            guard.push(ListenerEntry {
                cb_ctx_addr: addr,
                on_rtp,
            });
        }
    }

    /// Returns the number of registered RTP listeners.
    pub fn listener_count(&self) -> usize {
        self.listeners.read().len()
    }

    /// Broadcasts a completed RTP event to all registered `wildrtp.v1` listeners.
    #[allow(clippy::too_many_arguments)]
    pub fn notify_listeners(
        &self,
        uuid: Uuid,
        player_name: &str,
        from_world: &str,
        from_x: f64,
        from_y: f64,
        from_z: f64,
        to_world: &str,
        to_x: f64,
        to_y: f64,
        to_z: f64,
    ) {
        let snapshot: Vec<ListenerEntry> = self.listeners.read().clone();
        if snapshot.is_empty() {
            return;
        }
        let uuid_bytes = *uuid.as_bytes();
        let name_bytes = player_name.as_bytes();
        let from_bytes = from_world.as_bytes();
        let to_bytes = to_world.as_bytes();

        for entry in snapshot {
            let cb_ctx = entry.cb_ctx_addr as *const c_void;
            let on_rtp = entry.on_rtp;
            let _ = catch_unwind(AssertUnwindSafe(|| {
                on_rtp(
                    cb_ctx,
                    uuid_bytes.as_ptr(),
                    name_bytes.as_ptr(),
                    name_bytes.len(),
                    from_bytes.as_ptr(),
                    from_bytes.len(),
                    from_x,
                    from_y,
                    from_z,
                    to_bytes.as_ptr(),
                    to_bytes.len(),
                    to_x,
                    to_y,
                    to_z,
                );
            }));
        }
    }
}

/// Versioned `#[repr(C)]` service table registered under `"wildrtp.v1"`.
///
/// Field layout MUST match `wildrtp-addons` byte-for-byte.
#[repr(C)]
#[derive(Debug)]
pub struct WildRtpServiceV1 {
    /// Leading header at offset 0 (`size = size_of::<WildRtpServiceV1>()`, `version = 1`).
    pub header: ServiceHeader,
    /// Returns `1` if `world` is enabled for RTP (after overrides), else `0`.
    pub is_world_enabled:
        extern "C" fn(ctx: *const c_void, world_ptr: *const u8, world_len: usize) -> u8,
    /// Returns remaining cooldown seconds (`0` = ready, `> 0` = seconds remaining, `-1` = locked or error).
    pub get_cooldown_remaining_secs: extern "C" fn(
        ctx: *const c_void,
        uuid_bytes: *const u8,
        world_ptr: *const u8,
        world_len: usize,
    ) -> i64,
    /// Returns total completed RTP count for `uuid_bytes` (`-1` on invalid pointer / unavailable).
    pub get_player_rtp_count: extern "C" fn(ctx: *const c_void, uuid_bytes: *const u8) -> i64,
    /// Records an RTP event into SQLite and fans out to registered listeners (`1` = ok, `0` = err).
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
    /// Registers an `on_rtp` callback listener (`1` = registered, `0` = failed).
    pub register_listener: extern "C" fn(
        ctx: *const c_void,
        cb_ctx: *const c_void,
        on_rtp: OnRtpCallback,
    ) -> u8,
    /// Initiates an RTP for an online player (`1` = accepted, `0` = rejected/unavailable).
    pub trigger_rtp: extern "C" fn(
        ctx: *const c_void,
        uuid_bytes: *const u8,
        world_ptr: *const u8,
        world_len: usize,
        bypass_cooldown: u8,
        bypass_cost: u8,
    ) -> u8,
    /// Opaque context pointer passed back into service function pointers.
    pub ctx: *const c_void,
}

// SAFETY: `WildRtpServiceV1` holds only static function pointers and an immutable `ctx` pointer;
// all runtime state is synchronized behind `OnceLock`/`RwLock`/`Mutex`.
unsafe impl Sync for WildRtpServiceV1 {}

// SAFETY: `WildRtpServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 initialized via
// `ServiceHeader::for_table::<WildRtpServiceV1>(1)` and contains only ABI-safe fields.
unsafe impl ServiceTable for WildRtpServiceV1 {
    const NAME: &'static str = SERVICE_WILDRTP_V1;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

static GLOBAL_STATE: OnceLock<RwLock<Option<Arc<RtpServiceState>>>> = OnceLock::new();

/// Installs or inspired by the runtime state backing [`WILDRTP_SERVICE_V1`].
pub fn set_global_state(state: Arc<RtpServiceState>) {
    if let Some(cell) = GLOBAL_STATE.get() {
        *cell.write() = Some(state);
    } else {
        let _ = GLOBAL_STATE.set(RwLock::new(Some(state)));
    }
}

/// Clears the global service state on plugin disable.
pub fn clear_global_state() {
    if let Some(cell) = GLOBAL_STATE.get() {
        *cell.write() = None;
    }
}

/// Returns a clone of the current global service state, if active.
pub fn current_state() -> Option<Arc<RtpServiceState>> {
    GLOBAL_STATE
        .get()
        .and_then(|cell| cell.read().as_ref().map(Arc::clone))
}

/// Static vtable registered with Soulshale under `"wildrtp.v1"`.
pub static WILDRTP_SERVICE_V1: WildRtpServiceV1 = WildRtpServiceV1 {
    header: ServiceHeader::for_table::<WildRtpServiceV1>(SERVICE_VERSION),
    is_world_enabled: ffi_is_world_enabled,
    get_cooldown_remaining_secs: ffi_get_cooldown_remaining_secs,
    get_player_rtp_count: ffi_get_player_rtp_count,
    record_rtp_event: ffi_record_rtp_event,
    register_listener: ffi_register_listener,
    trigger_rtp: ffi_trigger_rtp,
    ctx: ptr::null(),
};

/// Registers `wildrtp.v1` with the Soulshale host service registry.
pub fn provide() -> soulshale_plugin::Result<()> {
    service::provide(&WILDRTP_SERVICE_V1)
}

/// Withdraws `wildrtp.v1` from the Soulshale host service registry.
pub fn withdraw() -> soulshale_plugin::Result<()> {
    service::withdraw::<WildRtpServiceV1>()
}

/// Reads a UTF-8 slice from raw C-ABI `(ptr, len)` arguments.
///
/// # Safety
///
/// If `len > 0` and `!ptr.is_null()`, `ptr` must be valid for reads of `len` bytes for `'a`.
unsafe fn read_utf8<'a>(ptr: *const u8, len: usize) -> Option<&'a str> {
    if len == 0 {
        return Some("");
    }
    if ptr.is_null() {
        return None;
    }
    // SAFETY: Caller guarantees `ptr` is valid for `len` readable bytes when non-null.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    std::str::from_utf8(bytes).ok()
}

/// Reads a 16-byte big-endian UUID from a raw pointer.
///
/// # Safety
///
/// If `!ptr.is_null()`, `ptr` must point to at least 16 readable bytes.
unsafe fn read_uuid(ptr: *const u8) -> Option<Uuid> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: Caller guarantees `ptr` points to 16 valid readable bytes.
    let slice = unsafe { std::slice::from_raw_parts(ptr, 16) };
    let mut arr = [0u8; 16];
    arr.copy_from_slice(slice);
    Some(Uuid::from_bytes(arr))
}

extern "C" fn ffi_is_world_enabled(
    _ctx: *const c_void,
    world_ptr: *const u8,
    world_len: usize,
) -> u8 {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(state) = current_state() else {
            return 0;
        };
        // SAFETY: C-ABI caller passes valid `(world_ptr, world_len)` for this call.
        let Some(world) = (unsafe { read_utf8(world_ptr, world_len) }) else {
            return 0;
        };
        if world.is_empty() {
            return 0;
        }
        let rt = state.runtime.read().clone();
        u8::from(rt.bundle.is_world_enabled(world))
    }))
    .unwrap_or(0)
}

extern "C" fn ffi_get_cooldown_remaining_secs(
    _ctx: *const c_void,
    uuid_bytes: *const u8,
    world_ptr: *const u8,
    world_len: usize,
) -> i64 {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(state) = current_state() else {
            return -1;
        };
        // SAFETY: C-ABI caller passes valid 16-byte `uuid_bytes` pointer.
        let Some(uuid) = (unsafe { read_uuid(uuid_bytes) }) else {
            return -1;
        };
        // SAFETY: C-ABI caller passes valid `(world_ptr, world_len)` for this call.
        let Some(world) = (unsafe { read_utf8(world_ptr, world_len) }) else {
            return -1;
        };
        let rt = state.runtime.read().clone();
        let params = rt.bundle.resolve_world_params(world, &[], None);
        let cd = &rt.bundle.main.settings.cooldown;
        match state.storage.check_cooldown(
            uuid,
            &params.world,
            cd.enabled,
            params.cooldown_secs,
            cd.per_world,
            cd.lock_after,
            now_epoch_ms(),
        ) {
            Ok(CooldownStatus::Ready) => 0,
            Ok(CooldownStatus::CoolingDown(secs)) => secs,
            Ok(CooldownStatus::Locked) | Err(_) => -1,
        }
    }))
    .unwrap_or(-1)
}

extern "C" fn ffi_get_player_rtp_count(_ctx: *const c_void, uuid_bytes: *const u8) -> i64 {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(state) = current_state() else {
            return -1;
        };
        // SAFETY: C-ABI caller passes valid 16-byte `uuid_bytes` pointer.
        let Some(uuid) = (unsafe { read_uuid(uuid_bytes) }) else {
            return -1;
        };
        state.storage.get_player_rtp_count(uuid).unwrap_or(-1)
    }))
    .unwrap_or(-1)
}

#[allow(clippy::too_many_arguments)]
extern "C" fn ffi_record_rtp_event(
    _ctx: *const c_void,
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
) -> u8 {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(state) = current_state() else {
            return 0;
        };
        // SAFETY: C-ABI caller passes valid 16-byte `uuid_bytes` pointer.
        let Some(uuid) = (unsafe { read_uuid(uuid_bytes) }) else {
            return 0;
        };
        // SAFETY: C-ABI caller passes valid UTF-8 byte slices for world names.
        let Some(from_world) = (unsafe { read_utf8(from_world_ptr, from_world_len) }) else {
            return 0;
        };
        // SAFETY: C-ABI caller passes valid UTF-8 byte slices for world names.
        let Some(to_world) = (unsafe { read_utf8(to_world_ptr, to_world_len) }) else {
            return 0;
        };
        if to_world.is_empty() {
            return 0;
        }
        if state
            .storage
            .record_player_rtp(uuid, to_world, now_epoch_ms())
            .is_err()
        {
            return 0;
        }
        let player_name = uuid.hyphenated().to_string();
        state.notify_listeners(
            uuid,
            &player_name,
            from_world,
            from_x,
            from_y,
            from_z,
            to_world,
            to_x,
            to_y,
            to_z,
        );
        1
    }))
    .unwrap_or(0)
}

extern "C" fn ffi_register_listener(
    _ctx: *const c_void,
    cb_ctx: *const c_void,
    on_rtp: OnRtpCallback,
) -> u8 {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(state) = current_state() else {
            return 0;
        };
        state.add_listener(cb_ctx, on_rtp);
        1
    }))
    .unwrap_or(0)
}

extern "C" fn ffi_trigger_rtp(
    _ctx: *const c_void,
    uuid_bytes: *const u8,
    world_ptr: *const u8,
    world_len: usize,
    bypass_cooldown: u8,
    bypass_cost: u8,
) -> u8 {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(state) = current_state() else {
            return 0;
        };
        // SAFETY: C-ABI caller passes valid 16-byte `uuid_bytes` pointer.
        let Some(uuid) = (unsafe { read_uuid(uuid_bytes) }) else {
            return 0;
        };
        // SAFETY: C-ABI caller passes valid `(world_ptr, world_len)` (len == 0 allowed).
        let Some(world_str) = (unsafe { read_utf8(world_ptr, world_len) }) else {
            return 0;
        };
        let target_world = (!world_str.is_empty()).then(|| world_str.to_owned());
        let hook = state.trigger_hook.read().clone();
        match hook {
            Some(f) => u8::from(f(uuid, target_world, bypass_cooldown != 0, bypass_cost != 0)),
            None => 0,
        }
    }))
    .unwrap_or(0)
}
