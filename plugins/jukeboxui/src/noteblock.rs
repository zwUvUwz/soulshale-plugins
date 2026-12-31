//! Consumer binding for optional C-ABI service `"noteblocklib.v1"`.
//!
//! Layout MUST match `noteblocklib::service::NoteBlockServiceV1` byte-for-byte:
//! `ServiceHeader` at offset 0 followed by 7 `extern "C"` callbacks taking `ctx` + `uuid_bytes`
//! and a trailing `ctx: *const c_void`.

use std::ffi::c_void;

use abi_support::ffi::uuid_to_bytes;
use abi_support::service::{ServiceHeader, find_named};
use soulshale_plugin::abi::{Status, Uuid, status};

/// Registered service name exported by `noteblocklib`.
pub const SERVICE_NOTEBLOCKLIB_V1: &str = "noteblocklib.v1";

/// Expected contract version for `noteblocklib.v1`.
pub const SERVICE_VERSION: u32 = 1;

/// Consumer `#[repr(C)]` vtable view of `noteblocklib.v1`.
#[repr(C)]
#[derive(Debug)]
pub struct NoteBlockLibServiceV1 {
    /// Header placed at offset 0 for version and byte-size validation.
    pub header: ServiceHeader,
    /// Starts playing the `.nbs` file at `path` for `player` at `volume` (`0.0..=1.0`).
    pub play_song_file: extern "C" fn(
        ctx: *const c_void,
        uuid_bytes: *const u8,
        path_ptr: *const u8,
        path_len: usize,
        volume: f32,
        loop_mode: u8,
    ) -> u8,
    /// Stops playback for `player`. Returns `1` if stopped, `0` otherwise.
    pub stop_player: extern "C" fn(ctx: *const c_void, uuid_bytes: *const u8) -> u8,
    /// Pauses (`paused != 0`) or resumes (`paused == 0`) playback for `player`.
    pub pause_player: extern "C" fn(ctx: *const c_void, uuid_bytes: *const u8, paused: u8) -> u8,
    /// Returns `1` (playing) or `0` (not playing) for `player`.
    pub is_playing: extern "C" fn(ctx: *const c_void, uuid_bytes: *const u8) -> u8,
    /// Updates playback volume (`0.0..=1.0`) for `player`.
    pub set_volume: extern "C" fn(ctx: *const c_void, uuid_bytes: *const u8, volume: f32) -> u8,
    /// Writes the currently playing song title UTF-8 bytes into `out_buf` and returns bytes written.
    pub get_playing_title: extern "C" fn(
        ctx: *const c_void,
        uuid_bytes: *const u8,
        out_buf: *mut u8,
        out_cap: usize,
    ) -> usize,
    /// Returns the number of players currently playing audio.
    pub active_players: extern "C" fn(ctx: *const c_void) -> u32,
    /// Opaque provider context pointer passed as the first argument to every callback.
    pub ctx: *const c_void,
}

// SAFETY: `NoteBlockLibServiceV1` is an immutable static vtable owned by `noteblocklib` whose
// function pointers and `ctx` are thread-safe across concurrent Soulshale threads.
unsafe impl Sync for NoteBlockLibServiceV1 {}

/// Outcome of calling a `noteblocklib.v1` function with graceful degradation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AudioResult<T> {
    /// Service responded with success.
    Ok(T),
    /// `noteblocklib.v1` is not registered or incompatible.
    Unavailable,
    /// Service returned a non-OK [`Status`] code.
    Failed(Status),
}

/// Looks up the optional `noteblocklib.v1` service table from the host registry.
#[must_use]
pub fn find_service() -> Option<&'static NoteBlockLibServiceV1> {
    // SAFETY: `NoteBlockLibServiceV1` starts with `ServiceHeader` at offset 0 and matches the
    // exact `#[repr(C)]` layout of `noteblocklib::service::NoteBlockServiceV1` version 1.
    unsafe { find_named::<NoteBlockLibServiceV1>(SERVICE_NOTEBLOCKLIB_V1, SERVICE_VERSION) }
        .ok()
        .flatten()
}

/// Returns `true` when `noteblocklib.v1` is currently available.
#[must_use]
pub fn is_available() -> bool {
    find_service().is_some()
}

/// Starts playing `path` for `player` at `volume` (`0..=100`) without looping.
#[must_use]
pub fn play_song_file(player: Uuid, path: &str, volume: u8) -> AudioResult<()> {
    play_song_file_with_loop(player, path, volume, false)
}

/// Starts playing `path` for `player` at `volume` (`0..=100`) with optional looping.
#[must_use]
pub fn play_song_file_with_loop(
    player: Uuid,
    path: &str,
    volume: u8,
    loop_song: bool,
) -> AudioResult<()> {
    let Some(svc) = find_service() else {
        return AudioResult::Unavailable;
    };
    play_song_file_with_mode(svc, player, path, volume, loop_song)
}

/// Direct vtable call for [`play_song_file`] (also used in unit tests).
#[must_use]
pub fn play_song_file_with(
    svc: &NoteBlockLibServiceV1,
    player: Uuid,
    path: &str,
    volume: u8,
) -> AudioResult<()> {
    play_song_file_with_mode(svc, player, path, volume, false)
}

/// Direct vtable call for [`play_song_file_with_loop`].
#[must_use]
pub fn play_song_file_with_mode(
    svc: &NoteBlockLibServiceV1,
    player: Uuid,
    path: &str,
    volume: u8,
    loop_song: bool,
) -> AudioResult<()> {
    let uuid_bytes = uuid_to_bytes(player);
    let path_bytes = path.as_bytes();
    let vol_f32 = f32::from(volume.min(100)) / 100.0;
    let ok = (svc.play_song_file)(
        svc.ctx,
        uuid_bytes.as_ptr(),
        path_bytes.as_ptr(),
        path_bytes.len(),
        vol_f32,
        u8::from(loop_song),
    );
    map_bool_flag(ok)
}

/// Stops playback for `player`.
#[must_use]
pub fn stop_player(player: Uuid) -> AudioResult<()> {
    let Some(svc) = find_service() else {
        return AudioResult::Unavailable;
    };
    stop_player_with(svc, player)
}

/// Direct vtable call for [`stop_player`].
#[must_use]
pub fn stop_player_with(svc: &NoteBlockLibServiceV1, player: Uuid) -> AudioResult<()> {
    let uuid_bytes = uuid_to_bytes(player);
    let _ = (svc.stop_player)(svc.ctx, uuid_bytes.as_ptr());
    AudioResult::Ok(())
}

/// Pauses or resumes playback for `player`.
#[must_use]
pub fn pause_player(player: Uuid, paused: bool) -> AudioResult<()> {
    let Some(svc) = find_service() else {
        return AudioResult::Unavailable;
    };
    pause_player_with(svc, player, paused)
}

/// Direct vtable call for [`pause_player`].
#[must_use]
pub fn pause_player_with(
    svc: &NoteBlockLibServiceV1,
    player: Uuid,
    paused: bool,
) -> AudioResult<()> {
    let uuid_bytes = uuid_to_bytes(player);
    let ok = (svc.pause_player)(svc.ctx, uuid_bytes.as_ptr(), u8::from(paused));
    map_bool_flag(ok)
}

/// Queries whether `player` is currently playing a song.
#[must_use]
pub fn is_playing(player: Uuid) -> AudioResult<bool> {
    let Some(svc) = find_service() else {
        return AudioResult::Unavailable;
    };
    is_playing_with(svc, player)
}

/// Direct vtable call for [`is_playing`].
#[must_use]
pub fn is_playing_with(svc: &NoteBlockLibServiceV1, player: Uuid) -> AudioResult<bool> {
    let uuid_bytes = uuid_to_bytes(player);
    let flag = (svc.is_playing)(svc.ctx, uuid_bytes.as_ptr());
    AudioResult::Ok(flag != 0)
}

/// Updates playback volume (`0..=100`) for `player`.
#[must_use]
pub fn set_volume(player: Uuid, volume: u8) -> AudioResult<()> {
    let Some(svc) = find_service() else {
        return AudioResult::Unavailable;
    };
    set_volume_with(svc, player, volume)
}

/// Direct vtable call for [`set_volume`].
#[must_use]
pub fn set_volume_with(svc: &NoteBlockLibServiceV1, player: Uuid, volume: u8) -> AudioResult<()> {
    let uuid_bytes = uuid_to_bytes(player);
    let vol_f32 = f32::from(volume.min(100)) / 100.0;
    let ok = (svc.set_volume)(svc.ctx, uuid_bytes.as_ptr(), vol_f32);
    map_bool_flag(ok)
}

/// Reads the currently playing song title for `player`.
#[must_use]
pub fn get_playing_title(player: Uuid) -> AudioResult<Option<String>> {
    let Some(svc) = find_service() else {
        return AudioResult::Unavailable;
    };
    get_playing_title_with(svc, player)
}

/// Direct vtable call for [`get_playing_title`].
#[must_use]
pub fn get_playing_title_with(
    svc: &NoteBlockLibServiceV1,
    player: Uuid,
) -> AudioResult<Option<String>> {
    let uuid_bytes = uuid_to_bytes(player);
    let mut buf_data = [0u8; 256];
    let written = (svc.get_playing_title)(
        svc.ctx,
        uuid_bytes.as_ptr(),
        buf_data.as_mut_ptr(),
        buf_data.len(),
    );
    if written == 0 {
        return AudioResult::Ok(None);
    }
    let slice_len = written.min(buf_data.len());
    let title = String::from_utf8_lossy(&buf_data[..slice_len]).into_owned();
    AudioResult::Ok(Some(title))
}

/// Returns the number of players currently listening to music.
#[must_use]
pub fn active_players() -> AudioResult<u32> {
    let Some(svc) = find_service() else {
        return AudioResult::Unavailable;
    };
    active_players_with(svc)
}

/// Direct vtable call for [`active_players`].
#[must_use]
pub fn active_players_with(svc: &NoteBlockLibServiceV1) -> AudioResult<u32> {
    let count = (svc.active_players)(svc.ctx);
    AudioResult::Ok(count)
}

fn map_bool_flag(flag: u8) -> AudioResult<()> {
    if flag != 0 {
        AudioResult::Ok(())
    } else {
        AudioResult::Failed(status::ERROR)
    }
}

// ── Optional spatial speaker service (`noteblocklib.spatial.v1`) ──────────────

/// Registered service name for spatial NoteBlockLib speakers.
pub const SERVICE_NOTEBLOCKLIB_SPATIAL_V1: &str = "noteblocklib.spatial.v1";

/// Consumer `#[repr(C)]` vtable view matching `noteblocklib::spatial::NoteBlockSpatialServiceV1`.
#[repr(C)]
#[derive(Debug)]
pub struct NoteBlockSpatialServiceV1 {
    pub header: ServiceHeader,
    pub play_at_pos: extern "C" fn(
        ctx: *const c_void,
        key_ptr: *const u8,
        key_len: usize,
        world_ptr: *const u8,
        world_len: usize,
        x: i32,
        y: i32,
        z: i32,
        radius: f64,
        path_ptr: *const u8,
        path_len: usize,
        volume: f32,
        loop_mode: u8,
        particles: u8,
    ) -> u8,
    pub stop_at_pos: extern "C" fn(ctx: *const c_void, key_ptr: *const u8, key_len: usize) -> u8,
    pub pause_at_pos:
        extern "C" fn(ctx: *const c_void, key_ptr: *const u8, key_len: usize, paused: u8) -> u8,
    pub set_volume_at_pos:
        extern "C" fn(ctx: *const c_void, key_ptr: *const u8, key_len: usize, volume: f32) -> u8,
    pub is_playing_at_pos:
        extern "C" fn(ctx: *const c_void, key_ptr: *const u8, key_len: usize) -> u8,
    pub get_title_at_pos: extern "C" fn(
        ctx: *const c_void,
        key_ptr: *const u8,
        key_len: usize,
        out_buf: *mut u8,
        out_cap: usize,
    ) -> usize,
    pub active_speakers: extern "C" fn(ctx: *const c_void) -> u32,
    pub ctx: *const c_void,
}

// SAFETY: immutable static vtable published by `noteblocklib`.
unsafe impl Sync for NoteBlockSpatialServiceV1 {}

/// Looks up the optional `noteblocklib.spatial.v1` service table.
#[must_use]
pub fn find_spatial_service() -> Option<&'static NoteBlockSpatialServiceV1> {
    // SAFETY: exact `#[repr(C)]` mirror of `noteblocklib::spatial::NoteBlockSpatialServiceV1` v1.
    unsafe { find_named::<NoteBlockSpatialServiceV1>(SERVICE_NOTEBLOCKLIB_SPATIAL_V1, SERVICE_VERSION) }
        .ok()
        .flatten()
}

/// Returns `true` when `noteblocklib.spatial.v1` is available.
#[must_use]
pub fn spatial_is_available() -> bool {
    find_spatial_service().is_some()
}

/// Starts spatial playback anchored at `(world, x, y, z)`.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn spatial_play(
    key: &str,
    world: &str,
    x: i32,
    y: i32,
    z: i32,
    radius: f64,
    path: &str,
    volume: u8,
    loop_song: bool,
    particles: bool,
) -> AudioResult<()> {
    let Some(svc) = find_spatial_service() else {
        return AudioResult::Unavailable;
    };
    let vol = f32::from(volume.min(100)) / 100.0;
    let ok = (svc.play_at_pos)(
        svc.ctx,
        key.as_bytes().as_ptr(),
        key.len(),
        world.as_bytes().as_ptr(),
        world.len(),
        x,
        y,
        z,
        radius,
        path.as_bytes().as_ptr(),
        path.len(),
        vol,
        u8::from(loop_song),
        u8::from(particles),
    );
    map_bool_flag(ok)
}

/// Stops playback for spatial speaker `key`.
#[must_use]
pub fn spatial_stop(key: &str) -> AudioResult<()> {
    let Some(svc) = find_spatial_service() else {
        return AudioResult::Unavailable;
    };
    let _ = (svc.stop_at_pos)(svc.ctx, key.as_bytes().as_ptr(), key.len());
    AudioResult::Ok(())
}

/// Pauses or resumes spatial speaker `key`.
#[must_use]
pub fn spatial_pause(key: &str, paused: bool) -> AudioResult<()> {
    let Some(svc) = find_spatial_service() else {
        return AudioResult::Unavailable;
    };
    let ok = (svc.pause_at_pos)(svc.ctx, key.as_bytes().as_ptr(), key.len(), u8::from(paused));
    map_bool_flag(ok)
}

/// Updates volume (`0..=100`) for spatial speaker `key`.
#[must_use]
pub fn spatial_set_volume(key: &str, volume: u8) -> AudioResult<()> {
    let Some(svc) = find_spatial_service() else {
        return AudioResult::Unavailable;
    };
    let vol = f32::from(volume.min(100)) / 100.0;
    let ok = (svc.set_volume_at_pos)(svc.ctx, key.as_bytes().as_ptr(), key.len(), vol);
    map_bool_flag(ok)
}

/// Queries whether spatial speaker `key` is actively playing.
#[must_use]
pub fn spatial_is_playing(key: &str) -> AudioResult<bool> {
    let Some(svc) = find_spatial_service() else {
        return AudioResult::Unavailable;
    };
    let flag = (svc.is_playing_at_pos)(svc.ctx, key.as_bytes().as_ptr(), key.len());
    AudioResult::Ok(flag != 0)
}

/// Reads the currently playing song title for spatial speaker `key`.
#[must_use]
pub fn spatial_get_title(key: &str) -> AudioResult<Option<String>> {
    let Some(svc) = find_spatial_service() else {
        return AudioResult::Unavailable;
    };
    let mut buf = [0u8; 256];
    let n = (svc.get_title_at_pos)(
        svc.ctx,
        key.as_bytes().as_ptr(),
        key.len(),
        buf.as_mut_ptr(),
        buf.len(),
    );
    if n == 0 {
        return AudioResult::Ok(None);
    }
    let slice_len = n.min(buf.len());
    AudioResult::Ok(Some(String::from_utf8_lossy(&buf[..slice_len]).into_owned()))
}
