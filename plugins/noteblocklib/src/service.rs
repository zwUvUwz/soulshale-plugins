//! Shared `noteblocklib.v1` C-ABI service contract and provider callbacks.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr;
use std::slice;
use std::sync::{Arc, OnceLock};

use abi_support::service::{ServiceHeader, ServiceTable};
use parking_lot::RwLock;

use crate::engine::{LoopMode, PlaybackEngine};
use crate::nbs::{load_nbs_file, Song};

/// Registered Soulshale service name for NoteBlockLib.
pub const SERVICE_NAME: &str = "noteblocklib.v1";
/// Contract version for [`NoteBlockServiceV1`].
pub const SERVICE_VERSION: u32 = 1;

/// Shared `#[repr(C)]` service table exported under `"noteblocklib.v1"`.
///
/// Matches the exact layout expected by `jukeboxui`.
#[repr(C)]
#[derive(Debug)]
pub struct NoteBlockServiceV1 {
    pub header: ServiceHeader,
    pub play_song_file: extern "C" fn(
        ctx: *const c_void,
        uuid_bytes: *const u8,
        path_ptr: *const u8,
        path_len: usize,
        volume: f32,
        loop_mode: u8,
    ) -> u8,
    pub stop_player: extern "C" fn(ctx: *const c_void, uuid_bytes: *const u8) -> u8,
    pub pause_player: extern "C" fn(ctx: *const c_void, uuid_bytes: *const u8, paused: u8) -> u8,
    pub is_playing: extern "C" fn(ctx: *const c_void, uuid_bytes: *const u8) -> u8,
    pub set_volume: extern "C" fn(ctx: *const c_void, uuid_bytes: *const u8, volume: f32) -> u8,
    pub get_playing_title: extern "C" fn(
        ctx: *const c_void,
        uuid_bytes: *const u8,
        out_buf: *mut u8,
        out_cap: usize,
    ) -> usize,
    pub active_players: extern "C" fn(ctx: *const c_void) -> u32,
    pub ctx: *const c_void,
}

// SAFETY: `NoteBlockServiceV1` is immutable after construction and all function pointers are
// thread-safe `extern "C"` callbacks backed by `Arc<PlaybackEngine>`.
unsafe impl Sync for NoteBlockServiceV1 {}

// SAFETY: `header` is the first field at offset 0 and initialized via `ServiceHeader::for_table`.
unsafe impl ServiceTable for NoteBlockServiceV1 {
    const NAME: &'static str = SERVICE_NAME;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

/// Global engine reference backing the stateless `extern "C"` service table.
static GLOBAL_ENGINE: OnceLock<RwLock<Option<Arc<PlaybackEngine>>>> = OnceLock::new();

/// Binds the active [`PlaybackEngine`] to [`NOTEBLOCK_SERVICE_V1`].
pub fn set_global_engine(engine: Arc<PlaybackEngine>) {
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

/// Allowed root directories for C-ABI `play_song_file` calls (`plugins/noteblocklib/songs` and `plugins/JukeBox/songs`).
static ALLOWED_ROOTS: OnceLock<RwLock<Vec<PathBuf>>> = OnceLock::new();

/// Registers an allowed root directory (canonicalized if it exists) for `noteblocklib.v1::play_song_file`.
pub fn register_allowed_root(dir: PathBuf) {
    let entry = std::fs::canonicalize(&dir).unwrap_or(dir);
    let cell = ALLOWED_ROOTS.get_or_init(|| RwLock::new(Vec::new()));
    let mut guard = cell.write();
    if !guard.iter().any(|p| p == &entry) {
        guard.push(entry);
    }
}

/// Clears registered allowed roots (used by tests / disable).
pub fn clear_allowed_roots() {
    if let Some(cell) = ALLOWED_ROOTS.get() {
        cell.write().clear();
    }
}

pub(crate) fn is_allowed_nbs_path(path: &Path) -> Option<PathBuf> {
    if path.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return None;
    }
    let is_nbs = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("nbs"));
    if !is_nbs {
        return None;
    }
    let canon = std::fs::canonicalize(path).ok()?;
    if !canon.is_file() {
        return None;
    }
    let roots = ALLOWED_ROOTS.get()?.read();
    if roots.is_empty() {
        return None;
    }
    for root in roots.iter() {
        let canon_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
        if canon.starts_with(&canon_root) {
            return Some(canon);
        }
    }
    None
}

fn current_engine(_ctx: *const c_void) -> Option<Arc<PlaybackEngine>> {
    GLOBAL_ENGINE
        .get()
        .and_then(|cell| cell.read().as_ref().map(Arc::clone))
}

/// Static `#[repr(C)]` vtable published as `"noteblocklib.v1"`.
pub static NOTEBLOCK_SERVICE_V1: NoteBlockServiceV1 = NoteBlockServiceV1 {
    header: ServiceHeader::for_table::<NoteBlockServiceV1>(SERVICE_VERSION),
    play_song_file: ffi_play_song_file,
    stop_player: ffi_stop_player,
    pause_player: ffi_pause_player,
    is_playing: ffi_is_playing,
    set_volume: ffi_set_volume,
    get_playing_title: ffi_get_playing_title,
    active_players: ffi_active_players,
    ctx: ptr::null(),
};

/// Reads a 16-byte UUID from a raw pointer safely.
///
/// # Safety
/// `uuid_bytes` must either be null or point to at least 16 readable bytes.
unsafe fn read_uuid(uuid_bytes: *const u8) -> Option<uuid::Uuid> {
    if uuid_bytes.is_null() {
        return None;
    }
    // SAFETY: Caller guarantees 16 readable bytes when non-null.
    let bytes = unsafe { slice::from_raw_parts(uuid_bytes, 16) };
    uuid::Uuid::from_slice(bytes).ok()
}

/// Loads a song from disk and starts playback in `engine`.
pub fn play_file_with_engine(
    engine: &PlaybackEngine,
    player_uuid: uuid::Uuid,
    path: &Path,
    volume: f32,
    loop_mode: LoopMode,
) -> Result<Arc<Song>, crate::nbs::NbsError> {
    let song = Arc::new(load_nbs_file(path)?);
    engine.play(player_uuid, Arc::clone(&song), volume, loop_mode);
    Ok(song)
}

extern "C" fn ffi_play_song_file(
    ctx: *const c_void,
    uuid_bytes: *const u8,
    path_ptr: *const u8,
    path_len: usize,
    volume: f32,
    loop_mode: u8,
) -> u8 {
    let res = std::panic::catch_unwind(|| {
        let Some(engine) = current_engine(ctx) else {
            return 0;
        };
        // SAFETY: C-ABI caller provides a valid 16-byte UUID pointer.
        let Some(player_uuid) = (unsafe { read_uuid(uuid_bytes) }) else {
            return 0;
        };
        if path_ptr.is_null() || path_len == 0 || path_len > 4096 {
            return 0;
        }
        // SAFETY: C-ABI caller guarantees `path_ptr` is readable for `path_len` bytes.
        let raw_path = unsafe { slice::from_raw_parts(path_ptr, path_len) };
        let Ok(path_str) = std::str::from_utf8(raw_path) else {
            return 0;
        };
        let path = Path::new(path_str);
        let Some(safe_path) = is_allowed_nbs_path(path) else {
            soulshale_plugin::warn!("noteblocklib: rejected disallowed NBS path request");
            return 0;
        };
        match play_file_with_engine(&engine, player_uuid, &safe_path, volume, LoopMode::from_abi(loop_mode)) {
            Ok(_) => 1,
            Err(err) => {
                soulshale_plugin::warn!("noteblocklib: failed to play NBS file: {err}");
                0
            }
        }
    });
    res.unwrap_or(0)
}

extern "C" fn ffi_stop_player(ctx: *const c_void, uuid_bytes: *const u8) -> u8 {
    let res = std::panic::catch_unwind(|| {
        let Some(engine) = current_engine(ctx) else {
            return 0;
        };
        // SAFETY: C-ABI caller provides a valid 16-byte UUID pointer.
        let Some(player_uuid) = (unsafe { read_uuid(uuid_bytes) }) else {
            return 0;
        };
        u8::from(engine.stop(&player_uuid))
    });
    res.unwrap_or(0)
}

extern "C" fn ffi_pause_player(ctx: *const c_void, uuid_bytes: *const u8, paused: u8) -> u8 {
    let res = std::panic::catch_unwind(|| {
        let Some(engine) = current_engine(ctx) else {
            return 0;
        };
        // SAFETY: C-ABI caller provides a valid 16-byte UUID pointer.
        let Some(player_uuid) = (unsafe { read_uuid(uuid_bytes) }) else {
            return 0;
        };
        u8::from(engine.set_paused(&player_uuid, paused != 0))
    });
    res.unwrap_or(0)
}

extern "C" fn ffi_is_playing(ctx: *const c_void, uuid_bytes: *const u8) -> u8 {
    let res = std::panic::catch_unwind(|| {
        let Some(engine) = current_engine(ctx) else {
            return 0;
        };
        // SAFETY: C-ABI caller provides a valid 16-byte UUID pointer.
        let Some(player_uuid) = (unsafe { read_uuid(uuid_bytes) }) else {
            return 0;
        };
        u8::from(engine.is_playing(&player_uuid))
    });
    res.unwrap_or(0)
}

extern "C" fn ffi_set_volume(ctx: *const c_void, uuid_bytes: *const u8, volume: f32) -> u8 {
    let res = std::panic::catch_unwind(|| {
        let Some(engine) = current_engine(ctx) else {
            return 0;
        };
        // SAFETY: C-ABI caller provides a valid 16-byte UUID pointer.
        let Some(player_uuid) = (unsafe { read_uuid(uuid_bytes) }) else {
            return 0;
        };
        u8::from(engine.set_volume(&player_uuid, volume))
    });
    res.unwrap_or(0)
}

extern "C" fn ffi_get_playing_title(
    ctx: *const c_void,
    uuid_bytes: *const u8,
    out_buf: *mut u8,
    out_cap: usize,
) -> usize {
    let res = std::panic::catch_unwind(|| {
        let Some(engine) = current_engine(ctx) else {
            return 0;
        };
        // SAFETY: C-ABI caller provides a valid 16-byte UUID pointer.
        let Some(player_uuid) = (unsafe { read_uuid(uuid_bytes) }) else {
            return 0;
        };
        let Some(title) = engine.playing_title(&player_uuid) else {
            return 0;
        };
        let bytes = title.as_bytes();
        if out_buf.is_null() || out_cap == 0 {
            return 0;
        }
        // Truncate safely on a UTF-8 char boundary.
        let mut n = bytes.len().min(out_cap);
        while n > 0 && !title.is_char_boundary(n) {
            n -= 1;
        }
        // SAFETY: C-ABI caller guarantees `out_buf` is writable for `out_cap` bytes.
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf, n);
        }
        n
    });
    res.unwrap_or(0)
}

extern "C" fn ffi_active_players(ctx: *const c_void) -> u32 {
    let res = std::panic::catch_unwind(|| {
        let Some(engine) = current_engine(ctx) else {
            return 0;
        };
        engine.active_count()
    });
    res.unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use abi_support::service::validate_table_header;
    use std::mem::{align_of, offset_of, size_of};

    #[test]
    fn service_v1_abi_layout_is_valid() {
        assert_eq!(offset_of!(NoteBlockServiceV1, header), 0);
        assert_eq!(SERVICE_NAME, "noteblocklib.v1");
        assert_eq!(SERVICE_VERSION, 1);
        assert!(size_of::<NoteBlockServiceV1>() > size_of::<ServiceHeader>());
        assert!(align_of::<NoteBlockServiceV1>() >= align_of::<ServiceHeader>());

        let ptr = (&raw const NOTEBLOCK_SERVICE_V1).cast::<c_void>();
        // SAFETY: `NOTEBLOCK_SERVICE_V1` is a valid static `#[repr(C)]` table.
        let svc = unsafe { validate_table_header::<NoteBlockServiceV1>(ptr, 1, 1) }
            .expect("valid v1 table");
        assert_eq!(svc.header.version, 1);
        assert_eq!(svc.header.size as usize, size_of::<NoteBlockServiceV1>());
    }

    #[test]
    fn service_callbacks_round_trip() {
        let engine = Arc::new(PlaybackEngine::new());
        set_global_engine(Arc::clone(&engine));

        let temp_path = std::env::temp_dir().join("noteblocklib_abi_test.nbs");
        register_allowed_root(std::env::temp_dir());
        let mut buf = Vec::new();
        buf.extend_from_slice(&2u16.to_le_bytes()); // classic v0 length 2
        buf.extend_from_slice(&1u16.to_le_bytes()); // 1 layer
        for s in ["ABI Song", "Author", "", "desc"] {
            buf.extend_from_slice(&(s.len() as i32).to_le_bytes());
            buf.extend_from_slice(s.as_bytes());
        }
        buf.extend_from_slice(&1000u16.to_le_bytes()); // 10 TPS
        buf.push(0);
        buf.push(10);
        buf.push(4);
        for _ in 0..5 {
            buf.extend_from_slice(&0i32.to_le_bytes());
        }
        buf.extend_from_slice(&0i32.to_le_bytes()); // midi name
        buf.extend_from_slice(&0u16.to_le_bytes()); // end notes
        std::fs::write(&temp_path, &buf).expect("write temp nbs");

        let player_id = uuid::Uuid::new_v4();
        let path_str = temp_path.to_string_lossy();
        let path_bytes = path_str.as_bytes();
        let uuid_bytes = player_id.as_bytes();

        let started = (NOTEBLOCK_SERVICE_V1.play_song_file)(
            NOTEBLOCK_SERVICE_V1.ctx,
            uuid_bytes.as_ptr(),
            path_bytes.as_ptr(),
            path_bytes.len(),
            0.75,
            1,
        );
        assert_eq!(started, 1);
        assert_eq!((NOTEBLOCK_SERVICE_V1.active_players)(ptr::null()), 1);
        assert_eq!((NOTEBLOCK_SERVICE_V1.is_playing)(ptr::null(), uuid_bytes.as_ptr()), 1);

        let mut title_buf = [0u8; 64];
        let written = (NOTEBLOCK_SERVICE_V1.get_playing_title)(
            ptr::null(),
            uuid_bytes.as_ptr(),
            title_buf.as_mut_ptr(),
            title_buf.len(),
        );
        assert_eq!(&title_buf[..written], b"ABI Song");

        assert_eq!((NOTEBLOCK_SERVICE_V1.pause_player)(ptr::null(), uuid_bytes.as_ptr(), 1), 1);
        assert_eq!((NOTEBLOCK_SERVICE_V1.is_playing)(ptr::null(), uuid_bytes.as_ptr()), 0);
        assert_eq!((NOTEBLOCK_SERVICE_V1.set_volume)(ptr::null(), uuid_bytes.as_ptr(), 0.4), 1);
        assert_eq!((NOTEBLOCK_SERVICE_V1.stop_player)(ptr::null(), uuid_bytes.as_ptr()), 1);
        assert_eq!((NOTEBLOCK_SERVICE_V1.active_players)(ptr::null()), 0);

        let _ = std::fs::remove_file(&temp_path);
        clear_allowed_roots();
        clear_global_engine();
    }

    #[test]
    fn rejects_path_traversal_and_non_nbs() {
        let root = std::env::temp_dir().join("noteblocklib_sec_test");
        let _ = std::fs::create_dir_all(&root);
        let secret = std::env::temp_dir().join("secret.nbs");
        let _ = std::fs::write(&secret, b"dummy");
        assert!(crate::commands::resolve_safe_nbs_path(&root, "../secret.nbs").is_none());
        assert!(crate::commands::resolve_safe_nbs_path(&root, &secret.to_string_lossy()).is_none());
        assert!(crate::commands::resolve_safe_nbs_path(&root, "song.txt").is_none());
        let _ = std::fs::remove_file(&secret);
        let _ = std::fs::remove_dir_all(&root);
    }
}
