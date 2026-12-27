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
