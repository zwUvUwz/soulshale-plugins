//! Shared `jukeboxui.v1` C-ABI service exported for boombox/furniture plugins (e.g. `nieko`).

use std::ffi::c_void;
use std::ptr;
use std::slice;
use std::sync::{Arc, OnceLock};

use abi_support::ffi::uuid_from_bytes;
use abi_support::service::{ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use soulshale_plugin::{Owner, Player, scheduler};

use crate::gui::{open_music_gui, open_speaker_music_gui};
use crate::runtime::{RuntimeState, SpeakerTarget};
use crate::text::to_text;

/// Registered Soulshale service name for JukeBoxUI.
pub const SERVICE_JUKEBOXUI_V1: &str = "jukeboxui.v1";
/// Contract version for [`JukeBoxUiServiceV1`].
pub const SERVICE_VERSION: u32 = 1;

/// Static `#[repr(C)]` vtable published as `"jukeboxui.v1"`.
#[repr(C)]
#[derive(Debug)]
pub struct JukeBoxUiServiceV1 {
    pub header: ServiceHeader,
    pub open_personal_gui: extern "C" fn(ctx: *const c_void, player_uuid_bytes: *const u8) -> u8,
    pub open_speaker_gui: extern "C" fn(
        ctx: *const c_void,
        player_uuid_bytes: *const u8,
        key_ptr: *const u8,
        key_len: usize,
        world_ptr: *const u8,
        world_len: usize,
        x: i32,
        y: i32,
        z: i32,
        radius: f64,
        particles: u8,
        title_ptr: *const u8,
        title_len: usize,
    ) -> u8,
    pub ctx: *const c_void,
}

// SAFETY: immutable static vtable backed by `Arc<RuntimeState>`.
unsafe impl Sync for JukeBoxUiServiceV1 {}

// SAFETY: `header` is field 0 initialized via `ServiceHeader::for_table`.
unsafe impl ServiceTable for JukeBoxUiServiceV1 {
    const NAME: &'static str = SERVICE_JUKEBOXUI_V1;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

static GLOBAL_STATE: OnceLock<RwLock<Option<Arc<RuntimeState>>>> = OnceLock::new();

/// Binds the active [`RuntimeState`] to [`JUKEBOXUI_SERVICE_V1`].
pub fn set_global_state(state: Arc<RuntimeState>) {
    if let Some(cell) = GLOBAL_STATE.get() {
        *cell.write() = Some(state);
    } else {
        let _ = GLOBAL_STATE.set(RwLock::new(Some(state)));
    }
}

/// Clears the global runtime state reference on plugin disable.
pub fn clear_global_state() {
    if let Some(cell) = GLOBAL_STATE.get() {
        *cell.write() = None;
    }
}

fn current_state() -> Option<Arc<RuntimeState>> {
    GLOBAL_STATE
        .get()
        .and_then(|cell| cell.read().as_ref().map(Arc::clone))
}

/// # Safety
/// Pointer must point to 16 readable bytes when non-null.
unsafe fn read_uuid_bytes(ptr: *const u8) -> Option<[u8; 16]> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: caller guarantees 16 readable bytes.
    let slice = unsafe { slice::from_raw_parts(ptr, 16) };
    slice.try_into().ok()
}

/// # Safety
/// Pointer must point to `len` readable UTF-8 bytes when non-null.
unsafe fn read_utf8<'a>(ptr: *const u8, len: usize, max_len: usize) -> Option<&'a str> {
    if ptr.is_null() || len == 0 || len > max_len {
        return None;
    }
    // SAFETY: caller guarantees readability for `len` bytes.
    let slice = unsafe { slice::from_raw_parts(ptr, len) };
    std::str::from_utf8(slice).ok()
}

/// Static vtable instance published as `"jukeboxui.v1"`.
pub static JUKEBOXUI_SERVICE_V1: JukeBoxUiServiceV1 = JukeBoxUiServiceV1 {
    header: ServiceHeader::for_table::<JukeBoxUiServiceV1>(SERVICE_VERSION),
    open_personal_gui: ffi_open_personal_gui,
    open_speaker_gui: ffi_open_speaker_gui,
    ctx: ptr::null(),
};

extern "C" fn ffi_open_personal_gui(_ctx: *const c_void, player_uuid_bytes: *const u8) -> u8 {
    std::panic::catch_unwind(|| {
        let Some(state) = current_state() else {
            return 0;
        };
        // SAFETY: C-ABI caller provides 16 readable bytes.
        let Some(raw_bytes) = (unsafe { read_uuid_bytes(player_uuid_bytes) }) else {
            return 0;
        };
        let viewer = uuid_from_bytes(raw_bytes);
        let st = Arc::clone(&state);
        scheduler::run_on(Owner::of_entity(viewer), 0, move |pctx| {
            if let Err(err) = open_music_gui(&st, pctx, viewer, 0, false) {
                let _ = Player::new(viewer)
                    .send(to_text(&format!("§cFailed to open JukeBox GUI: {err}")));
            }
            Ok(())
        })
        .is_ok()
        .into()
    })
    .unwrap_or(0)
}

extern "C" fn ffi_open_speaker_gui(
    _ctx: *const c_void,
    player_uuid_bytes: *const u8,
    key_ptr: *const u8,
    key_len: usize,
    world_ptr: *const u8,
    world_len: usize,
    x: i32,
    y: i32,
    z: i32,
    radius: f64,
    particles: u8,
    title_ptr: *const u8,
    title_len: usize,
) -> u8 {
    std::panic::catch_unwind(|| {
        let Some(state) = current_state() else {
            return 0;
        };
        // SAFETY: C-ABI callers supply valid readable UUID & UTF-8 slices.
        let (Some(raw_bytes), Some(key), Some(world)) = (unsafe {
            (
                read_uuid_bytes(player_uuid_bytes),
                read_utf8(key_ptr, key_len, 256),
                read_utf8(world_ptr, world_len, 128),
            )
        }) else {
            return 0;
        };
        // SAFETY: title is optional (empty falls back to default).
        let title = (unsafe { read_utf8(title_ptr, title_len, 256) })
            .unwrap_or("§6Boombox")
            .to_owned();
        let viewer = uuid_from_bytes(raw_bytes);
        let target = SpeakerTarget {
            key: key.to_owned(),
            world: world.to_owned(),
            x,
            y,
            z,
            radius: if radius.is_finite() && radius > 0.0 {
                radius
            } else {
                18.0
            },
            particles: particles != 0,
            title,
        };
        let st = Arc::clone(&state);
        scheduler::run_on(Owner::of_entity(viewer), 0, move |pctx| {
            if let Err(err) = open_speaker_music_gui(&st, pctx, viewer, target, 0, false) {
                let _ = Player::new(viewer)
                    .send(to_text(&format!("§cFailed to open speaker GUI: {err}")));
            }
            Ok(())
        })
        .is_ok()
        .into()
    })
    .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use abi_support::service::validate_table_header;
    use std::mem::{offset_of, size_of};

    #[test]
    fn jukeboxui_abi_layout_is_valid() {
        assert_eq!(offset_of!(JukeBoxUiServiceV1, header), 0);
        let ptr = (&raw const JUKEBOXUI_SERVICE_V1).cast::<c_void>();
        // SAFETY: static valid table.
        let svc = unsafe { validate_table_header::<JukeBoxUiServiceV1>(ptr, 1, 1) }
            .expect("valid jukeboxui v1 table");
        assert_eq!(svc.header.size as usize, size_of::<JukeBoxUiServiceV1>());
    }
}
