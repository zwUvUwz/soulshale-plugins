//! Tick-accurate playback engine for NoteBlockLib.

use std::sync::Arc;

use dashmap::DashMap;
use soulshale_plugin::abi::players::sound_source;
use soulshale_plugin::abi::Vec3;
use soulshale_plugin::prelude::*;

use crate::instrument::{instrument_sound_key, note_pitch_clamped, note_volume};
use crate::nbs::Song;

/// Server tick rate used to convert NBS tempo (`speed_tps`) into server ticks.
pub const SERVER_TPS: f64 = 20.0;

/// Loop mode matching `noteblocklib.v1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopMode {
    /// Stop when the song reaches the end.
    Off,
    /// Restart from tick 0 (or `song.loop_start_tick` if enabled in OpenNBS).
    Loop,
}

impl LoopMode {
    /// Converts a raw ABI `u8` (`0` = off, non-zero = loop) into [`LoopMode`].
    pub const fn from_abi(raw: u8) -> Self {
        if raw == 0 {
            Self::Off
        } else {
            Self::Loop
        }
    }
}

/// A single note ready to be played to a listener.
#[derive(Clone, Debug, PartialEq)]
pub struct EmittedNote {
    pub sound: &'static str,
    pub volume: f32,
    pub pitch: f32,
}

/// Maximum notes emitted per player per server tick to avoid packet floods.
const MAX_NOTES_PER_TICK: usize = 64;
/// Maximum consecutive position lookup failures before stopping a session.
const MAX_POS_FAILURES: u32 = 40;

/// Per-player playback session state.
#[derive(Clone, Debug)]
pub struct PlayerSession {
    pub song: Arc<Song>,
    /// Fractional NBS tick accumulator advancing by `song.speed_tps / SERVER_TPS` per server tick.
    pub cursor_tick: f64,
    /// Last integer NBS tick already emitted (or `-1` before tick 0).
    pub last_emitted_tick: i64,
    /// Per-player volume multiplier (`0.0..=1.0`).
    pub volume: f32,
    /// Whether playback is currently paused.
    pub paused: bool,
    /// Loop mode for this session.
    pub loop_mode: LoopMode,
    /// Consecutive `player.position()` errors (transient during world transfers).
    pos_failures: u32,
}

impl PlayerSession {
    /// Creates a new playback session starting at tick 0.
    pub fn new(song: Arc<Song>, volume: f32, loop_mode: LoopMode) -> Self {
        let clamped_vol = if volume.is_finite() {
            volume.clamp(0.0, 1.0)
        } else {
            1.0
        };
        Self {
            song,
            cursor_tick: 0.0,
            last_emitted_tick: -1,
            volume: clamped_vol,
            paused: false,
            loop_mode,
            pos_failures: 0,
        }
    }

    /// Seeks the playback cursor to `tick`, clamped to `[0, song.length]`.
    pub fn seek(&mut self, tick: u32) {
        let max_tick = u32::from(self.song.length);
        let target = tick.min(max_tick);
        self.cursor_tick = f64::from(target);
        self.last_emitted_tick = i64::from(target) - 1;
    }

    /// Advances the session by one server tick (50 ms) and returns any notes due this tick.
    ///
    /// Returns `(notes, finished)` where `finished == true` means the song ended and should be
    /// removed from the active player table.
    pub fn advance_server_tick(&mut self) -> (Vec<EmittedNote>, bool) {
        if self.paused {
            return (Vec::new(), false);
        }

        let speed = f64::from(self.song.speed_tps);
        if !speed.is_finite() || speed <= 0.0 {
            return (Vec::new(), true);
        }

        let target_tick = self.cursor_tick.floor() as i64;
        let song_len = i64::from(self.song.length);
        let mut emitted = Vec::new();

        if target_tick > self.last_emitted_tick {
            let start = (self.last_emitted_tick + 1).max(0);
            let end = target_tick.min(song_len);
            'ticks: for tick in start..=end {
                if let Ok(t) = u32::try_from(tick) {
                    for note in self.song.notes_at(t) {
                        if emitted.len() >= MAX_NOTES_PER_TICK {
                            break 'ticks;
                        }
                        let layer_vol = self.song.layer_volume(note.layer);
                        let vol = note_volume(self.volume, layer_vol, note.velocity);
                        if vol > 0.0 {
                            emitted.push(EmittedNote {
                                sound: instrument_sound_key(note.instrument),
                                volume: vol,
                                pitch: note_pitch_clamped(note.key, note.pitch),
                            });
                        }
                    }
                }
            }
            self.last_emitted_tick = target_tick;
        }

        self.cursor_tick += (speed / SERVER_TPS).min(20.0);

        if self.cursor_tick > f64::from(self.song.length) {
            match self.loop_mode {
                LoopMode::Loop => {
                    let restart = if self.song.loop_enabled {
                        u32::from(self.song.loop_start_tick)
                    } else {
                        0
                    };
                    self.seek(restart);
                    return (emitted, false);
                }
                LoopMode::Off => {
                    return (emitted, true);
                }
            }
        }

        (emitted, false)
    }
}

/// Concurrent playback registry tracking all active listeners.
#[derive(Debug, Default)]
pub struct PlaybackEngine {
    sessions: DashMap<uuid::Uuid, PlayerSession>,
}

impl PlaybackEngine {
    /// Creates an empty playback engine.
    pub fn new() -> Self {
        Self {
            sessions: DashMap::new(),
        }
    }

    /// Starts (or replaces) song playback for `player_uuid`.
    pub fn play(&self, player_uuid: uuid::Uuid, song: Arc<Song>, volume: f32, loop_mode: LoopMode) {
        self.sessions
            .insert(player_uuid, PlayerSession::new(song, volume, loop_mode));
    }

    /// Stops playback for `player_uuid`. Returns `true` if a session was removed.
    pub fn stop(&self, player_uuid: &uuid::Uuid) -> bool {
        self.sessions.remove(player_uuid).is_some()
    }

    /// Sets the paused state for `player_uuid`. Returns `true` if the player had an active session.
    pub fn set_paused(&self, player_uuid: &uuid::Uuid, paused: bool) -> bool {
        if let Some(mut entry) = self.sessions.get_mut(player_uuid) {
            entry.paused = paused;
            true
        } else {
            false
        }
    }

    /// Sets the volume (`0.0..=1.0`) for `player_uuid`. Returns `true` if active.
    pub fn set_volume(&self, player_uuid: &uuid::Uuid, volume: f32) -> bool {
        if !volume.is_finite() {
            return false;
        }
        if let Some(mut entry) = self.sessions.get_mut(player_uuid) {
            entry.volume = volume.clamp(0.0, 1.0);
            true
        } else {
            false
        }
    }

    /// Seeks the active session for `player_uuid` to `tick`. Returns `true` if active.
    pub fn seek(&self, player_uuid: &uuid::Uuid, tick: u32) -> bool {
        if let Some(mut entry) = self.sessions.get_mut(player_uuid) {
            entry.seek(tick);
            true
        } else {
            false
        }
    }

    /// Returns `true` if `player_uuid` has a non-paused active session.
    pub fn is_playing(&self, player_uuid: &uuid::Uuid) -> bool {
        self.sessions
            .get(player_uuid)
            .is_some_and(|s| !s.paused)
    }

    /// Returns the currently loaded song title for `player_uuid`, if any.
    pub fn playing_title(&self, player_uuid: &uuid::Uuid) -> Option<String> {
        self.sessions
            .get(player_uuid)
            .map(|s| s.song.display_title().to_owned())
    }

    /// Returns the total number of active listener sessions.
    pub fn active_count(&self) -> u32 {
        u32::try_from(self.sessions.len()).unwrap_or(u32::MAX)
    }

    /// Stops all active sessions (used on plugin disable).
    pub fn stop_all(&self) {
        self.sessions.clear();
    }

    /// Advances every active session by one server tick and returns `(uuid, notes)` pairs to dispatch.
    pub fn tick_collect(&self) -> Vec<(uuid::Uuid, Vec<EmittedNote>)> {
        let mut out = Vec::new();
        let mut finished = Vec::new();

        for mut entry in self.sessions.iter_mut() {
            let uuid = *entry.key();
            let (notes, done) = entry.value_mut().advance_server_tick();
            if !notes.is_empty() {
                out.push((uuid, notes));
            }
            if done {
                finished.push(uuid);
            }
        }

        for uuid in finished {
            self.sessions.remove(&uuid);
        }

        out
    }

    /// Advances playback by one server tick and emits sounds via Soulshale native `Player::sound`.
    pub fn tick_dispatch(&self) {
        let batch = self.tick_collect();
        for (id, notes) in batch {
            let player = Player::new(abi_support::ffi::uuid_from_bytes(*id.as_bytes()));
            let Ok(pos) = player.position() else {
                let drop_session = self
                    .sessions
                    .get_mut(&id)
                    .is_some_and(|mut s| {
                        s.pos_failures = s.pos_failures.saturating_add(1);
                        s.pos_failures >= MAX_POS_FAILURES
                    });
                if drop_session {
                    self.sessions.remove(&id);
                }
                continue;
            };
            if let Some(mut s) = self.sessions.get_mut(&id) {
                s.pos_failures = 0;
            }
            let origin = Vec3 {
                x: pos.pos.x,
                y: pos.pos.y,
                z: pos.pos.z,
            };
            for note in notes {
                let _ = player.sound(
                    note.sound,
                    sound_source::RECORD,
                    origin,
                    note.volume,
                    note.pitch,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nbs::{Layer, Note};
    use std::collections::BTreeMap;

    fn sample_song(speed_tps: f32, length: u16, loop_enabled: bool, loop_start: u16) -> Arc<Song> {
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
        notes_by_tick.insert(
            2,
            vec![Note {
                layer: 0,
                instrument: 6,
                key: 57,
                velocity: 50,
                panning: 100,
                pitch: 0,
            }],
        );
        Arc::new(Song {
            version: 5,
            first_custom_instrument: 16,
            length,
            layer_height: 1,
            title: "Test Song".to_owned(),
            author: "Tester".to_owned(),
            original_author: String::new(),
            description: String::new(),
            speed_tps,
            auto_save: false,
            auto_save_duration: 10,
            time_signature: 4,
            loop_enabled,
            max_loop_count: 0,
            loop_start_tick: loop_start,
            notes_by_tick,
            layers: vec![Layer {
                name: "Main".to_owned(),
                locked: false,
                volume: 80,
                stereo: 100,
            }],
            custom_instruments: Vec::new(),
        })
    }

    #[test]
    fn advances_at_20_tps_and_stops_at_end() {
        let engine = PlaybackEngine::new();
        let id = uuid::Uuid::new_v4();
        engine.play(id, sample_song(20.0, 2, false, 0), 1.0, LoopMode::Off);
        assert!(engine.is_playing(&id));
        assert_eq!(engine.active_count(), 1);
        assert_eq!(engine.playing_title(&id).as_deref(), Some("Test Song"));

        // Tick 0
        let t0 = engine.tick_collect();
        assert_eq!(t0.len(), 1);
        assert_eq!(t0[0].1[0].sound, "minecraft:block.note_block.harp");
        assert!((t0[0].1[0].pitch - 1.0).abs() < 1e-6);
        assert!((t0[0].1[0].volume - 0.8).abs() < 1e-6);

        // Tick 1 (silent)
        assert!(engine.tick_collect().is_empty());

        // Tick 2 (emits note and finishes)
        let t2 = engine.tick_collect();
        assert_eq!(t2.len(), 1);
        assert_eq!(t2[0].1[0].sound, "minecraft:block.note_block.flute");
        assert!((t2[0].1[0].pitch - 2.0).abs() < 1e-6);
        assert!((t2[0].1[0].volume - 0.4).abs() < 1e-6);
        assert_eq!(engine.active_count(), 0);
    }

    #[test]
    fn supports_pause_volume_seek_and_loop() {
        let engine = PlaybackEngine::new();
        let id = uuid::Uuid::new_v4();
        engine.play(id, sample_song(20.0, 2, true, 0), 0.5, LoopMode::Loop);

        assert!(engine.set_paused(&id, true));
        assert!(!engine.is_playing(&id));
        assert!(engine.tick_collect().is_empty());

        assert!(engine.set_paused(&id, false));
        assert!(engine.set_volume(&id, 1.0));
        assert!(engine.seek(&id, 2));
        let t = engine.tick_collect();
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].1[0].sound, "minecraft:block.note_block.flute");
        // Still active because loop mode is Loop
        assert_eq!(engine.active_count(), 1);
        assert!(engine.stop(&id));
        assert_eq!(engine.active_count(), 0);
    }
}
