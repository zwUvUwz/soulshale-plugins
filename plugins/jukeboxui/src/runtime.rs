//! Shared runtime state, player preferences persistence, and playback orchestration.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use abi_support::ffi::uuid_to_bytes;
use abi_support::menu::OpenMenuTracker;
use parking_lot::{Mutex, RwLock};
use rand::Rng;
use soulshale_plugin::Uuid;
use uuid::Uuid as StdUuid;

use crate::config::{LoadedBundle, PlayerPrefs};
use crate::gui::JukeBoxMenuSession;
use crate::noteblock::{self, AudioResult};
use crate::songs::{self, SongEntry};

/// In-memory playback state tracked per player for UI & prev/next navigation.
#[derive(Clone, Debug, Default)]
pub struct PlayerPlayback {
    /// Key of the currently selected/playing song.
    pub current_key: Option<String>,
    /// Display title of the current song.
    pub current_title: Option<String>,
    /// Whether playback is currently paused.
    pub paused: bool,
}

/// World-anchored speaker target controlled by the JukeBox chest GUI.
#[derive(Clone, Debug, PartialEq)]
pub struct SpeakerTarget {
    /// Unique speaker key (typically `"<world>:<x>:<y>:<z>"`).
    pub key: String,
    /// World folder name.
    pub world: String,
    /// Block X coordinate.
    pub x: i32,
    /// Block Y coordinate.
    pub y: i32,
    /// Block Z coordinate.
    pub z: i32,
    /// Audible radius in blocks.
    pub radius: f64,
    /// Whether to emit note particles while playing.
    pub particles: bool,
    /// Display title shown in the chest GUI header.
    pub title: String,
}

/// In-memory playback state tracked per placed spatial speaker.
#[derive(Clone, Debug)]
pub struct SpeakerPlayback {
    pub current_key: Option<String>,
    pub current_title: Option<String>,
    pub paused: bool,
    pub volume: u8,
    pub repeat: bool,
    pub shuffle: bool,
}

impl Default for SpeakerPlayback {
    fn default() -> Self {
        Self {
            current_key: None,
            current_title: None,
            paused: false,
            volume: 85,
            repeat: true,
            shuffle: false,
        }
    }
}

/// Shared concurrent runtime state owned by [`crate::JukeBoxUi`].
#[derive(Debug)]
pub struct RuntimeState {
    /// Plugin data directory (`plugins/jukeboxui`).
    pub data_dir: PathBuf,
    /// Hot-reloadable JukeBox config & messages bundle.
    pub bundle: RwLock<Arc<LoadedBundle>>,
    /// Scanned `songs/**/*.nbs` library sorted by key.
    pub songs: RwLock<Arc<Vec<SongEntry>>>,
    /// Per-player preferences synced with `datas.yml`.
    pub prefs: RwLock<BTreeMap<StdUuid, PlayerPrefs>>,
    /// Per-player transient playback status.
    pub playback: RwLock<BTreeMap<StdUuid, PlayerPlayback>>,
    /// Per-speaker transient playback status.
    pub speaker_playback: RwLock<BTreeMap<String, SpeakerPlayback>>,
    /// Tracked open Chest GUI sessions.
    pub sessions: OpenMenuTracker<JukeBoxMenuSession>,
    /// Serializes `datas.yml` temp-file write+rename.
    save_lock: Mutex<()>,
}

impl RuntimeState {
    /// Builds runtime state loading `../JukeBox/` when present, else `data_dir`.
    #[must_use]
    pub fn new(data_dir: PathBuf) -> Self {
        let cfg_dir = LoadedBundle::resolve_config_dir(&data_dir);
        let bundle = Arc::new(LoadedBundle::load_from_dir(&cfg_dir));
        let library = Arc::new(songs::scan_songs(&bundle.songs_dir));
        let prefs = bundle.load_datas();
        Self {
            data_dir,
            bundle: RwLock::new(bundle),
            songs: RwLock::new(library),
            prefs: RwLock::new(prefs),
            playback: RwLock::new(BTreeMap::new()),
            speaker_playback: RwLock::new(BTreeMap::new()),
            sessions: OpenMenuTracker::new(),
            save_lock: Mutex::new(()),
        }
    }

    /// Cheap snapshot of the current config/messages bundle.
    #[must_use]
    pub fn bundle(&self) -> Arc<LoadedBundle> {
        Arc::clone(&self.bundle.read())
    }

    /// Cheap snapshot of the scanned song library.
    #[must_use]
    pub fn songs(&self) -> Arc<Vec<SongEntry>> {
        Arc::clone(&self.songs.read())
    }

    /// Hot-reloads `config.yml`, `<lang>.yml`, `datas.yml`, and rescans `songs/**/*.nbs`.
    pub fn reload(&self) -> (Arc<LoadedBundle>, usize) {
        let cfg_dir = LoadedBundle::resolve_config_dir(&self.data_dir);
        let fresh_bundle = Arc::new(LoadedBundle::load_from_dir(&cfg_dir));
        let fresh_songs = Arc::new(songs::scan_songs(&fresh_bundle.songs_dir));
        let count = fresh_songs.len();
        let fresh_prefs = fresh_bundle.load_datas();
        *self.bundle.write() = Arc::clone(&fresh_bundle);
        *self.songs.write() = fresh_songs;
        if !fresh_prefs.is_empty() {
            *self.prefs.write() = fresh_prefs;
        }
        (fresh_bundle, count)
    }

    /// Returns a cloned copy of `player`'s preferences, creating defaults if absent.
    #[must_use]
    pub fn get_prefs(&self, player: Uuid) -> PlayerPrefs {
        let id = to_std_uuid(player);
        if let Some(existing) = self.prefs.read().get(&id) {
            return existing.clone();
        }
        let defaults = self.bundle().config.default_player_options.clone();
        PlayerPrefs::from_defaults(id.to_string(), &defaults)
    }

    /// Mutates `player`'s preferences and persists `datas.yml`.
    pub fn update_prefs<R>(&self, player: Uuid, f: impl FnOnce(&mut PlayerPrefs) -> R) -> R {
        let id = to_std_uuid(player);
        let defaults = self.bundle().config.default_player_options.clone();
        let out = {
            let mut map = self.prefs.write();
            let entry = map
                .entry(id)
                .or_insert_with(|| PlayerPrefs::from_defaults(id.to_string(), &defaults));
            f(entry)
        };
        if let Err(err) = self.save_datas() {
            soulshale_plugin::warn!("jukeboxui: failed to save datas.yml: {err}");
        }
        out
    }

    /// Stops playback if `player` changes to a world not in `enabledWorlds`.
    pub fn check_world_allowed(&self, world_name: &str) -> bool {
        self.bundle().config.is_world_enabled(world_name)
    }

    /// Flushes `datas.yml` to disk under a dedicated save mutex.
    pub fn save_datas(&self) -> std::io::Result<()> {
        let _io = self.save_lock.lock();
        let bundle = self.bundle();
        let snapshot = self.prefs.read().clone();
        bundle.save_datas(&snapshot)
    }

    /// Returns the player's tracked playback state.
    #[must_use]
    pub fn playback_of(&self, player: Uuid) -> PlayerPlayback {
        let id = to_std_uuid(player);
        let mut local = self.playback.read().get(&id).cloned().unwrap_or_default();
        if let AudioResult::Ok(Some(remote_title)) = noteblock::get_playing_title(player) {
            local.current_title = Some(remote_title);
        }
        local
    }

    /// Starts playing `song` for `player` via `noteblocklib.v1`.
    pub fn play_song(&self, player: Uuid, song: &SongEntry) -> AudioResult<()> {
        let prefs = self.get_prefs(player);
        let volume = prefs.volume;
        let path_str = song.path.to_string_lossy();
        let res = noteblock::play_song_file_with_loop(player, &path_str, volume, prefs.repeat);
        if matches!(res, AudioResult::Ok(())) {
            let id = to_std_uuid(player);
            self.playback.write().insert(
                id,
                PlayerPlayback {
                    current_key: Some(song.key.clone()),
                    current_title: Some(song.title.clone()),
                    paused: false,
                },
            );
            self.update_prefs(player, |p| {
                p.song = Some(song.key.clone());
            });
        }
        res
    }

    /// Stops playback for `player`.
    pub fn stop_song(&self, player: Uuid) -> AudioResult<()> {
        let res = noteblock::stop_player(player);
        self.playback.write().remove(&to_std_uuid(player));
        res
    }

    /// Toggles pause/resume for `player`. Returns `(new_paused_state, result)`.
    pub fn toggle_pause(&self, player: Uuid) -> (bool, AudioResult<()>) {
        let id = to_std_uuid(player);
        let next_paused = {
            let map = self.playback.read();
            !map.get(&id).is_some_and(|p| p.paused)
        };
        let res = noteblock::pause_player(player, next_paused);
        if matches!(res, AudioResult::Ok(())) {
            let mut map = self.playback.write();
            map.entry(id).or_default().paused = next_paused;
        }
        (next_paused, res)
    }

    /// Adjusts volume by signed `delta` (`-100..=100`), clamped to `0..=100`.
    pub fn adjust_volume(&self, player: Uuid, delta: i16) -> (u8, AudioResult<()>) {
        let new_vol = self.update_prefs(player, |p| {
            let next = (i16::from(p.volume) + delta).clamp(0, 100) as u8;
            p.set_volume(next)
        });
        let res = noteblock::set_volume(player, new_vol);
        (new_vol, res)
    }

    /// Sets volume explicitly (`0..=100`).
    pub fn set_volume(&self, player: Uuid, volume: u8) -> (u8, AudioResult<()>) {
        let clamped = self.update_prefs(player, |p| p.set_volume(volume));
        let res = noteblock::set_volume(player, clamped);
        (clamped, res)
    }

    /// Selects and plays the next song (honoring shuffle/repeat preferences).
    pub fn play_next(&self, player: Uuid, favorites_only: bool) -> Option<(SongEntry, AudioResult<()>)> {
        let all = self.songs();
        let prefs = self.get_prefs(player);
        let pool: Vec<&SongEntry> = if favorites_only {
            all.iter().filter(|s| prefs.is_favorite(&s.key)).collect()
        } else {
            all.iter().collect()
        };
        if pool.is_empty() {
            return None;
        }
        let current = self.playback.read().get(&to_std_uuid(player)).and_then(|p| p.current_key.clone());
        let next = if prefs.shuffle && pool.len() > 1 {
            let mut rng = rand::rng();
            let pick = rng.random_range(0..pool.len());
            pool[pick].clone()
        } else {
            let cur_pos = current
                .as_deref()
                .and_then(|k| pool.iter().position(|s| s.key == k));
            let next_pos = cur_pos.map_or(0, |i| (i + 1) % pool.len());
            pool[next_pos].clone()
        };
        let res = self.play_song(player, &next);
        Some((next, res))
    }

    /// Selects and plays the previous song in the pool.
    pub fn play_prev(&self, player: Uuid, favorites_only: bool) -> Option<(SongEntry, AudioResult<()>)> {
        let all = self.songs();
        let prefs = self.get_prefs(player);
        let pool: Vec<&SongEntry> = if favorites_only {
            all.iter().filter(|s| prefs.is_favorite(&s.key)).collect()
        } else {
            all.iter().collect()
        };
        if pool.is_empty() {
            return None;
        }
        let current = self.playback.read().get(&to_std_uuid(player)).and_then(|p| p.current_key.clone());
        let cur_pos = current
            .as_deref()
            .and_then(|k| pool.iter().position(|s| s.key == k));
        let prev_pos = cur_pos.map_or(0, |i| if i == 0 { pool.len() - 1 } else { i - 1 });
        let prev = pool[prev_pos].clone();
        let res = self.play_song(player, &prev);
        Some((prev, res))
    }

    /// Picks a random song from the library and plays it.
    pub fn play_random(&self, player: Uuid) -> Option<(SongEntry, AudioResult<()>)> {
        let all = self.songs();
        if all.is_empty() {
            return None;
        }
        let mut rng = rand::rng();
        let idx = rng.random_range(0..all.len());
        let song = all[idx].clone();
        let res = self.play_song(player, &song);
        Some((song, res))
    }

    /// Returns the tracked playback state of a world-anchored speaker, synced with `noteblocklib.spatial.v1`.
    #[must_use]
    pub fn speaker_playback_of(&self, speaker_key: &str) -> SpeakerPlayback {
        let mut local = self
            .speaker_playback
            .read()
            .get(speaker_key)
            .cloned()
            .unwrap_or_default();
        if let AudioResult::Ok(Some(remote_title)) = noteblock::spatial_get_title(speaker_key) {
            local.current_title = Some(remote_title);
        }
        if let AudioResult::Ok(playing) = noteblock::spatial_is_playing(speaker_key)
            && !playing
            && local.current_key.is_some()
            && matches!(noteblock::spatial_get_title(speaker_key), AudioResult::Ok(None))
        {
            local.current_key = None;
            local.current_title = None;
            local.paused = false;
        }
        local
    }

    /// Starts playing `song` on a placed spatial speaker.
    pub fn play_speaker_song(&self, target: &SpeakerTarget, song: &SongEntry) -> AudioResult<()> {
        let sp = self.speaker_playback_of(&target.key);
        let path_str = song.path.to_string_lossy();
        let res = noteblock::spatial_play(
            &target.key,
            &target.world,
            target.x,
            target.y,
            target.z,
            target.radius,
            &path_str,
            sp.volume,
            sp.repeat,
            target.particles,
        );
        if matches!(res, AudioResult::Ok(())) {
            let mut map = self.speaker_playback.write();
            let entry = map.entry(target.key.clone()).or_default();
            entry.current_key = Some(song.key.clone());
            entry.current_title = Some(song.title.clone());
            entry.paused = false;
        }
        res
    }

    /// Stops playback on a placed spatial speaker.
    pub fn stop_speaker(&self, speaker_key: &str) -> AudioResult<()> {
        let res = noteblock::spatial_stop(speaker_key);
        if let Some(entry) = self.speaker_playback.write().get_mut(speaker_key) {
            entry.current_key = None;
            entry.current_title = None;
            entry.paused = false;
        }
        res
    }

    /// Toggles pause/resume on a placed spatial speaker.
    pub fn toggle_speaker_pause(&self, speaker_key: &str) -> (bool, AudioResult<()>) {
        let next_paused = {
            let map = self.speaker_playback.read();
            !map.get(speaker_key).is_some_and(|p| p.paused)
        };
        let res = noteblock::spatial_pause(speaker_key, next_paused);
        if matches!(res, AudioResult::Ok(())) {
            self.speaker_playback
                .write()
                .entry(speaker_key.to_owned())
                .or_default()
                .paused = next_paused;
        }
        (next_paused, res)
    }

    /// Adjusts volume (`0..=100`) on a placed spatial speaker.
    pub fn adjust_speaker_volume(&self, speaker_key: &str, delta: i16) -> (u8, AudioResult<()>) {
        let new_vol = {
            let mut map = self.speaker_playback.write();
            let entry = map.entry(speaker_key.to_owned()).or_default();
            let next = (i16::from(entry.volume) + delta).clamp(0, 100) as u8;
            entry.volume = next;
            next
        };
        let res = noteblock::spatial_set_volume(speaker_key, new_vol);
        (new_vol, res)
    }

    /// Toggles repeat/loop on a placed spatial speaker.
    pub fn toggle_speaker_repeat(&self, speaker_key: &str) -> bool {
        let mut map = self.speaker_playback.write();
        let entry = map.entry(speaker_key.to_owned()).or_default();
        entry.repeat = !entry.repeat;
        entry.repeat
    }

    /// Toggles shuffle on a placed spatial speaker.
    pub fn toggle_speaker_shuffle(&self, speaker_key: &str) -> bool {
        let mut map = self.speaker_playback.write();
        let entry = map.entry(speaker_key.to_owned()).or_default();
        entry.shuffle = !entry.shuffle;
        entry.shuffle
    }

    /// Picks and plays the next track on a spatial speaker.
    pub fn play_speaker_next(
        &self,
        viewer: Uuid,
        target: &SpeakerTarget,
        favorites_only: bool,
    ) -> Option<(SongEntry, AudioResult<()>)> {
        let all = self.songs();
        let prefs = self.get_prefs(viewer);
        let sp = self.speaker_playback_of(&target.key);
        let pool: Vec<&SongEntry> = if favorites_only {
            all.iter().filter(|s| prefs.is_favorite(&s.key)).collect()
        } else {
            all.iter().collect()
        };
        if pool.is_empty() {
            return None;
        }
        let next = if sp.shuffle && pool.len() > 1 {
            let mut rng = rand::rng();
            pool[rng.random_range(0..pool.len())].clone()
        } else {
            let cur_pos = sp
                .current_key
                .as_deref()
                .and_then(|k| pool.iter().position(|s| s.key == k));
            pool[cur_pos.map_or(0, |i| (i + 1) % pool.len())].clone()
        };
        let res = self.play_speaker_song(target, &next);
        Some((next, res))
    }

    /// Picks and plays the previous track on a spatial speaker.
    pub fn play_speaker_prev(
        &self,
        viewer: Uuid,
        target: &SpeakerTarget,
        favorites_only: bool,
    ) -> Option<(SongEntry, AudioResult<()>)> {
        let all = self.songs();
        let prefs = self.get_prefs(viewer);
        let sp = self.speaker_playback_of(&target.key);
        let pool: Vec<&SongEntry> = if favorites_only {
            all.iter().filter(|s| prefs.is_favorite(&s.key)).collect()
        } else {
            all.iter().collect()
        };
        if pool.is_empty() {
            return None;
        }
        let cur_pos = sp
            .current_key
            .as_deref()
            .and_then(|k| pool.iter().position(|s| s.key == k));
        let prev_pos = cur_pos.map_or(0, |i| if i == 0 { pool.len() - 1 } else { i - 1 });
        let prev = pool[prev_pos].clone();
        let res = self.play_speaker_song(target, &prev);
        Some((prev, res))
    }

    /// Picks and plays a random track on a spatial speaker.
    pub fn play_speaker_random(&self, target: &SpeakerTarget) -> Option<(SongEntry, AudioResult<()>)> {
        let all = self.songs();
        if all.is_empty() {
            return None;
        }
        let mut rng = rand::rng();
        let song = all[rng.random_range(0..all.len())].clone();
        let res = self.play_speaker_song(target, &song);
        Some((song, res))
    }
}

/// Converts a Soulshale ABI [`Uuid`] to [`uuid::Uuid`].
#[must_use]
pub fn to_std_uuid(raw: Uuid) -> StdUuid {
    StdUuid::from_bytes(uuid_to_bytes(raw))
}
