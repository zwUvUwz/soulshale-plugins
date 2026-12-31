//! Spatial world-anchored speaker playback (`noteblocklib.spatial.v1`).
//!
//! Lets furniture/boombox plugins (`nieko`, `jukeboxui`) attach looping or one-shot `.nbs`
//! playback to a world block coordinate `(world, x, y, z)` so every player within `radius`
//! hears the song with smooth distance attenuation and optional `minecraft:note` particles.

use std::ffi::c_void;
use std::fs;
use std::path::Path;
use std::ptr;
use std::slice;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use abi_support::service::{ServiceHeader, ServiceTable};
use dashmap::DashMap;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use soulshale_plugin::abi::players::sound_source;
use soulshale_plugin::abi::Vec3;
use soulshale_plugin::prelude::*;
use soulshale_plugin::Particles;

use crate::engine::{EmittedNote, LoopMode, PlayerSession};
use crate::nbs::{Song, load_nbs_file};
use crate::service::is_allowed_nbs_path;

/// Registered Soulshale service name for spatial NoteBlockLib speakers.
pub const SERVICE_SPATIAL_NAME: &str = "noteblocklib.spatial.v1";
/// Contract version for [`NoteBlockSpatialServiceV1`].
pub const SERVICE_SPATIAL_VERSION: u32 = 1;

/// Default YAML written to `plugins/noteblocklib/config.yml` when absent.
const DEFAULT_CONFIG_YML: &str = "\
# NoteBlockLib spatial speaker configuration
spatial:
  max_speakers: 64
  default_radius: 18.0
  min_radius: 4.0
  max_radius: 64.0
  particles_enabled: true
  particle_interval_ticks: 6
";

/// Root configuration schema for `plugins/noteblocklib/config.yml`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NoteBlockConfig {
    pub spatial: SpatialConfig,
}

/// Configurable bounds and particle settings for spatial speakers.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SpatialConfig {
    pub max_speakers: usize,
    pub default_radius: f64,
    pub min_radius: f64,
    pub max_radius: f64,
    pub particles_enabled: bool,
    pub particle_interval_ticks: u64,
}

impl Default for SpatialConfig {
    fn default() -> Self {
        Self {
            max_speakers: 64,
            default_radius: 18.0,
            min_radius: 4.0,
            max_radius: 64.0,
            particles_enabled: true,
            particle_interval_ticks: 6,
        }
    }
}

impl NoteBlockConfig {
    /// Loads `config.yml` from `data_dir`, writing defaults if missing.
    #[must_use]
    pub fn load_or_create(data_dir: &Path) -> Self {
        let path = data_dir.join("config.yml");
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(cfg) = serde_yaml::from_str::<Self>(&raw) {
                return cfg;
            }
            soulshale_plugin::warn!("noteblocklib: invalid config.yml, using defaults");
            return Self::default();
        }
        let _ = fs::write(&path, DEFAULT_CONFIG_YML);
        Self::default()
    }
}

/// Active world-anchored speaker session.
#[derive(Clone, Debug)]
pub struct SpatialSpeaker {
    pub session: PlayerSession,
    pub world: String,
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub radius: f64,
    pub particles: bool,
}

/// Collected emission batch for a single speaker on a server tick.
#[derive(Clone, Debug)]
pub struct SpatialTickBatch {
    pub key: String,
    pub world: String,
    pub origin: Vec3,
    pub radius: f64,
    pub particles: bool,
    pub notes: Vec<EmittedNote>,
}

/// Computes smooth distance-attenuated volume in `[0.0, 1.0]`.
#[must_use]
pub fn attenuated_volume(base_volume: f32, distance: f64, radius: f64) -> f32 {
    if !base_volume.is_finite() || !distance.is_finite() || !radius.is_finite() || radius <= 0.0 {
        return 0.0;
    }
    if distance >= radius {
        return 0.0;
    }
    let norm = (distance / radius).clamp(0.0, 1.0);
    let falloff = (1.0 - norm.powf(1.25)) as f32;
    (base_volume.clamp(0.0, 1.0) * falloff).clamp(0.0, 1.0)
}

/// Concurrent spatial speaker engine driven alongside [`crate::engine::PlaybackEngine`].
#[derive(Debug)]
pub struct SpatialEngine {
    speakers: DashMap<String, SpatialSpeaker>,
    config: RwLock<SpatialConfig>,
    tick_counter: AtomicU64,
}

impl Default for SpatialEngine {
    fn default() -> Self {
        Self::new(SpatialConfig::default())
    }
}

impl SpatialEngine {
    /// Creates an empty spatial speaker engine with `config`.
    #[must_use]
    pub fn new(config: SpatialConfig) -> Self {
        Self {
            speakers: DashMap::new(),
            config: RwLock::new(config),
            tick_counter: AtomicU64::new(0),
        }
    }

    /// Starts (or replaces) playback on the speaker identified by `key`.
    ///
    /// Returns `false` if `max_speakers` would be exceeded by inserting a brand new speaker.
    #[allow(clippy::too_many_arguments)]
    pub fn play(
        &self,
        key: String,
        world: String,
        x: i32,
        y: i32,
        z: i32,
        radius: f64,
        song: Arc<Song>,
        volume: f32,
        loop_mode: LoopMode,
        particles: bool,
    ) -> bool {
        let cfg = self.config.read().clone();
        if !self.speakers.contains_key(&key) && self.speakers.len() >= cfg.max_speakers {
            soulshale_plugin::warn!(
                "noteblocklib: spatial speaker cap reached ({})",
                cfg.max_speakers
            );
            return false;
        }
        let clamped_radius = if radius.is_finite() && radius > 0.0 {
            radius.clamp(cfg.min_radius.max(1.0), cfg.max_radius.max(cfg.min_radius))
        } else {
            cfg.default_radius
        };
        self.speakers.insert(
            key,
            SpatialSpeaker {
                session: PlayerSession::new(song, volume, loop_mode),
                world,
                x,
                y,
                z,
                radius: clamped_radius,
                particles: particles && cfg.particles_enabled,
            },
        );
        true
    }

    /// Stops playback for `key`. Returns `true` if a speaker session existed.
    pub fn stop(&self, key: &str) -> bool {
        self.speakers.remove(key).is_some()
    }

    /// Pauses or resumes speaker `key`. Returns `true` if active.
    pub fn set_paused(&self, key: &str, paused: bool) -> bool {
        if let Some(mut entry) = self.speakers.get_mut(key) {
            entry.session.paused = paused;
            true
        } else {
            false
        }
    }

    /// Updates playback volume (`0.0..=1.0`) for speaker `key`.
    pub fn set_volume(&self, key: &str, volume: f32) -> bool {
        if !volume.is_finite() {
            return false;
        }
        if let Some(mut entry) = self.speakers.get_mut(key) {
            entry.session.volume = volume.clamp(0.0, 1.0);
            true
        } else {
            false
        }
    }

    /// Returns `true` if `key` is actively playing (not paused).
    #[must_use]
    pub fn is_playing(&self, key: &str) -> bool {
        self.speakers.get(key).is_some_and(|s| !s.session.paused)
    }

    /// Returns the song title loaded on `key`, if any.
    #[must_use]
    pub fn playing_title(&self, key: &str) -> Option<String> {
        self.speakers
            .get(key)
            .map(|s| s.session.song.display_title().to_owned())
    }

    /// Returns the total number of active spatial speakers.
    #[must_use]
    pub fn active_count(&self) -> u32 {
        u32::try_from(self.speakers.len()).unwrap_or(u32::MAX)
    }

    /// Stops all spatial speakers (used on plugin disable).
    pub fn stop_all(&self) {
        self.speakers.clear();
    }

    /// Advances all spatial speakers by 1 server tick and returns batches ready to dispatch.
    pub fn tick_collect(&self) -> Vec<SpatialTickBatch> {
        let mut out = Vec::new();
        let mut finished = Vec::new();

        for mut entry in self.speakers.iter_mut() {
            let key = entry.key().clone();
            let sp = entry.value_mut();
            let (notes, done) = sp.session.advance_server_tick();
            if !notes.is_empty() {
                out.push(SpatialTickBatch {
                    key: key.clone(),
                    world: sp.world.clone(),
                    origin: Vec3 {
                        x: f64::from(sp.x) + 0.5,
                        y: f64::from(sp.y) + 0.65,
                        z: f64::from(sp.z) + 0.5,
                    },
                    radius: sp.radius,
                    particles: sp.particles,
                    notes,
                });
            }
            if done {
                finished.push(key);
            }
        }

        for k in finished {
            self.speakers.remove(&k);
        }
        out
    }

    /// Advances playback by one server tick and emits spatially attenuated sounds + note particles.
    pub fn tick_dispatch(&self) {
        let tick = self.tick_counter.fetch_add(1, Ordering::Relaxed);
        let batches = self.tick_collect();
        if batches.is_empty() {
            return;
        }
        let Ok(online) = Player::online() else {
            return;
        };
        if online.is_empty() {
            return;
        }

        let cfg = self.config.read().clone();
        let emit_particle = cfg.particles_enabled
            && cfg.particle_interval_ticks > 0
            && tick.is_multiple_of(cfg.particle_interval_ticks);

        // Snapshot each online player's world folder and position ONCE per tick (O(N), not O(N*M)).
        let listeners: Vec<(Player, String, Vec3)> = online
            .into_iter()
            .filter_map(|p| {
                let pos = p.position().ok()?;
                let folder = World(pos.world).folder().ok()?;
                Some((p, folder, pos.pos))
            })
            .collect();

        for batch in batches {
            let r2 = batch.radius * batch.radius;
            for (player, pworld, ppos) in &listeners {
                if pworld != &batch.world {
                    continue;
                }
                let dx = ppos.x - batch.origin.x;
                let dy = ppos.y - batch.origin.y;
                let dz = ppos.z - batch.origin.z;
                let dist2 = dx * dx + dy * dy + dz * dz;
                if dist2 > r2 {
                    continue;
                }
                let dist = dist2.sqrt();
                for note in &batch.notes {
                    let vol = attenuated_volume(note.volume, dist, batch.radius);
                    if vol > 0.005 {
                        let _ = player.sound(
                            note.sound,
                            sound_source::RECORD,
                            batch.origin,
                            vol,
                            note.pitch,
                        );
                    }
                }
                if emit_particle && batch.particles {
                    let pkt = Particles::new("minecraft:note")
                        .count(1)
                        .spread(Vec3 {
                            x: 0.25,
                            y: 0.15,
                            z: 0.25,
                        });
                    let _ = player.show_particles(
                        &pkt,
                        Vec3 {
                            x: batch.origin.x,
                            y: batch.origin.y + 0.45,
                            z: batch.origin.z,
                        },
                    );
                }
            }
        }
    }
}

/// Shared `#[repr(C)]` service table exported under `"noteblocklib.spatial.v1"`.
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

// SAFETY: `NoteBlockSpatialServiceV1` is immutable after init and all callbacks are thread-safe.
unsafe impl Sync for NoteBlockSpatialServiceV1 {}

// SAFETY: `header` is field 0 initialized via `ServiceHeader::for_table`.
unsafe impl ServiceTable for NoteBlockSpatialServiceV1 {
    const NAME: &'static str = SERVICE_SPATIAL_NAME;
    const VERSION: u32 = SERVICE_SPATIAL_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

static GLOBAL_SPATIAL: OnceLock<RwLock<Option<Arc<SpatialEngine>>>> = OnceLock::new();

/// Binds the active [`SpatialEngine`] to [`NOTEBLOCK_SPATIAL_SERVICE_V1`].
pub fn set_global_spatial_engine(engine: Arc<SpatialEngine>) {
    if let Some(cell) = GLOBAL_SPATIAL.get() {
        *cell.write() = Some(engine);
    } else {
        let _ = GLOBAL_SPATIAL.set(RwLock::new(Some(engine)));
    }
}

/// Clears the global spatial engine on disable.
pub fn clear_global_spatial_engine() {
    if let Some(cell) = GLOBAL_SPATIAL.get() {
        *cell.write() = None;
    }
}

fn current_spatial() -> Option<Arc<SpatialEngine>> {
    GLOBAL_SPATIAL
        .get()
        .and_then(|cell| cell.read().as_ref().map(Arc::clone))
}

/// # Safety
/// Pointer must be valid for `len` bytes when non-null.
unsafe fn read_utf8<'a>(ptr: *const u8, len: usize, max_len: usize) -> Option<&'a str> {
    if ptr.is_null() || len == 0 || len > max_len {
        return None;
    }
    // SAFETY: caller guarantees readability for `len` bytes.
    let bytes = unsafe { slice::from_raw_parts(ptr, len) };
    std::str::from_utf8(bytes).ok()
}

/// Static `#[repr(C)]` vtable published as `"noteblocklib.spatial.v1"`.
pub static NOTEBLOCK_SPATIAL_SERVICE_V1: NoteBlockSpatialServiceV1 = NoteBlockSpatialServiceV1 {
    header: ServiceHeader::for_table::<NoteBlockSpatialServiceV1>(SERVICE_SPATIAL_VERSION),
    play_at_pos: ffi_play_at_pos,
    stop_at_pos: ffi_stop_at_pos,
    pause_at_pos: ffi_pause_at_pos,
    set_volume_at_pos: ffi_set_volume_at_pos,
    is_playing_at_pos: ffi_is_playing_at_pos,
    get_title_at_pos: ffi_get_title_at_pos,
    active_speakers: ffi_active_speakers,
    ctx: ptr::null(),
};

extern "C" fn ffi_play_at_pos(
    _ctx: *const c_void,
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
) -> u8 {
    std::panic::catch_unwind(|| {
        let Some(engine) = current_spatial() else {
            return 0;
        };
        // SAFETY: C-ABI callers supply valid readable UTF-8 slices.
        let (Some(key), Some(world), Some(path_str)) = (unsafe {
            (
                read_utf8(key_ptr, key_len, 256),
                read_utf8(world_ptr, world_len, 128),
                read_utf8(path_ptr, path_len, 4096),
            )
        }) else {
            return 0;
        };
        let Some(safe_path) = is_allowed_nbs_path(Path::new(path_str)) else {
            soulshale_plugin::warn!("noteblocklib: rejected disallowed spatial NBS path");
            return 0;
        };
        let Ok(song) = load_nbs_file(&safe_path) else {
            return 0;
        };
        u8::from(engine.play(
            key.to_owned(),
            world.to_owned(),
            x,
            y,
            z,
            radius,
            Arc::new(song),
            volume,
            LoopMode::from_abi(loop_mode),
            particles != 0,
        ))
    })
    .unwrap_or(0)
}

extern "C" fn ffi_stop_at_pos(_ctx: *const c_void, key_ptr: *const u8, key_len: usize) -> u8 {
    std::panic::catch_unwind(|| {
        let Some(engine) = current_spatial() else {
            return 0;
        };
        // SAFETY: C-ABI caller guarantees readable bytes.
        let Some(key) = (unsafe { read_utf8(key_ptr, key_len, 256) }) else {
            return 0;
        };
        u8::from(engine.stop(key))
    })
    .unwrap_or(0)
}

extern "C" fn ffi_pause_at_pos(
    _ctx: *const c_void,
    key_ptr: *const u8,
    key_len: usize,
    paused: u8,
) -> u8 {
    std::panic::catch_unwind(|| {
        let Some(engine) = current_spatial() else {
            return 0;
        };
        // SAFETY: C-ABI caller guarantees readable bytes.
        let Some(key) = (unsafe { read_utf8(key_ptr, key_len, 256) }) else {
            return 0;
        };
        u8::from(engine.set_paused(key, paused != 0))
    })
    .unwrap_or(0)
}

extern "C" fn ffi_set_volume_at_pos(
    _ctx: *const c_void,
    key_ptr: *const u8,
    key_len: usize,
    volume: f32,
) -> u8 {
    std::panic::catch_unwind(|| {
        let Some(engine) = current_spatial() else {
            return 0;
        };
        // SAFETY: C-ABI caller guarantees readable bytes.
        let Some(key) = (unsafe { read_utf8(key_ptr, key_len, 256) }) else {
            return 0;
        };
        u8::from(engine.set_volume(key, volume))
    })
    .unwrap_or(0)
}

extern "C" fn ffi_is_playing_at_pos(_ctx: *const c_void, key_ptr: *const u8, key_len: usize) -> u8 {
    std::panic::catch_unwind(|| {
        let Some(engine) = current_spatial() else {
            return 0;
        };
        // SAFETY: C-ABI caller guarantees readable bytes.
        let Some(key) = (unsafe { read_utf8(key_ptr, key_len, 256) }) else {
            return 0;
        };
        u8::from(engine.is_playing(key))
    })
    .unwrap_or(0)
}

extern "C" fn ffi_get_title_at_pos(
    _ctx: *const c_void,
    key_ptr: *const u8,
    key_len: usize,
    out_buf: *mut u8,
    out_cap: usize,
) -> usize {
    std::panic::catch_unwind(|| {
        let Some(engine) = current_spatial() else {
            return 0;
        };
        // SAFETY: C-ABI caller guarantees readable bytes.
        let Some(key) = (unsafe { read_utf8(key_ptr, key_len, 256) }) else {
            return 0;
        };
        let Some(title) = engine.playing_title(key) else {
            return 0;
        };
        if out_buf.is_null() || out_cap == 0 {
            return 0;
        }
        let bytes = title.as_bytes();
        let mut n = bytes.len().min(out_cap);
        while n > 0 && !title.is_char_boundary(n) {
            n -= 1;
        }
        // SAFETY: caller guarantees `out_buf` is writable for `out_cap` bytes.
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf, n);
        }
        n
    })
    .unwrap_or(0)
}

extern "C" fn ffi_active_speakers(_ctx: *const c_void) -> u32 {
    std::panic::catch_unwind(|| current_spatial().map_or(0, |e| e.active_count())).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nbs::{Layer, Note};
    use abi_support::service::validate_table_header;
    use std::collections::BTreeMap;
    use std::mem::{offset_of, size_of};

    fn test_song() -> Arc<Song> {
        let mut notes_by_tick = BTreeMap::new();
        notes_by_tick.insert(
            0,
            vec![Note {
                layer: 0,
                instrument: 0,
                key: 45,
                velocity: 100,
                panning: 100,
                pitch: 0,
            }],
        );
        Arc::new(Song {
            version: 5,
            first_custom_instrument: 16,
            length: 4,
            layer_height: 1,
            title: "Boombox Jam".to_owned(),
            author: "Toka".to_owned(),
            original_author: String::new(),
            description: String::new(),
            speed_tps: 20.0,
            auto_save: false,
            auto_save_duration: 10,
            time_signature: 4,
            loop_enabled: false,
            max_loop_count: 0,
            loop_start_tick: 0,
            notes_by_tick,
            layers: vec![Layer {
                name: "Main".to_owned(),
                locked: false,
                volume: 100,
                stereo: 100,
            }],
            custom_instruments: Vec::new(),
        })
    }

    #[test]
    fn spatial_abi_layout_is_valid() {
        assert_eq!(offset_of!(NoteBlockSpatialServiceV1, header), 0);
        let ptr = (&raw const NOTEBLOCK_SPATIAL_SERVICE_V1).cast::<c_void>();
        // SAFETY: static valid table.
        let svc = unsafe { validate_table_header::<NoteBlockSpatialServiceV1>(ptr, 1, 1) }
            .expect("valid spatial v1 table");
        assert_eq!(svc.header.size as usize, size_of::<NoteBlockSpatialServiceV1>());
    }

    #[test]
    fn attenuation_falls_off_smoothly() {
        let near = attenuated_volume(1.0, 0.0, 20.0);
        let mid = attenuated_volume(1.0, 10.0, 20.0);
        let edge = attenuated_volume(1.0, 20.0, 20.0);
        assert!((near - 1.0).abs() < 1e-5);
        assert!(mid > 0.3 && mid < 0.7);
        assert_eq!(edge, 0.0);
        assert_eq!(attenuated_volume(1.0, 25.0, 20.0), 0.0);
    }

    #[test]
    fn speaker_lifecycle_and_cap() {
        let engine = SpatialEngine::new(SpatialConfig {
            max_speakers: 2,
            default_radius: 16.0,
            min_radius: 4.0,
            max_radius: 48.0,
            particles_enabled: true,
            particle_interval_ticks: 6,
        });
        assert!(engine.play("w:1:2:3".into(), "w".into(), 1, 2, 3, 20.0, test_song(), 0.8, LoopMode::Loop, true));
        assert!(engine.play("w:4:5:6".into(), "w".into(), 4, 5, 6, 20.0, test_song(), 0.8, LoopMode::Off, false));
        // 3rd speaker blocked by cap
        assert!(!engine.play("w:7:8:9".into(), "w".into(), 7, 8, 9, 20.0, test_song(), 0.8, LoopMode::Off, false));
        assert_eq!(engine.active_count(), 2);
        assert_eq!(engine.playing_title("w:1:2:3").as_deref(), Some("Boombox Jam"));
        assert!(engine.set_paused("w:1:2:3", true));
        assert!(!engine.is_playing("w:1:2:3"));
        assert!(engine.set_paused("w:1:2:3", false));
        assert!(engine.set_volume("w:1:2:3", 0.5));
        let batch = engine.tick_collect();
        assert_eq!(batch.len(), 2);
        assert!(engine.stop("w:1:2:3"));
        assert_eq!(engine.active_count(), 1);
        engine.stop_all();
        assert_eq!(engine.active_count(), 0);
    }
}
