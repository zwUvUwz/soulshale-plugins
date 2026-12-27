//! Shared runtime state, player preferences persistence, and playback orchestration.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use abi_support::ffi::uuid_to_bytes;
use abi_support::menu::OpenMenuTracker;
use parking_lot::RwLock;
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
    /// Tracked open Chest GUI sessions.
    pub sessions: OpenMenuTracker<JukeBoxMenuSession>,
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
            sessions: OpenMenuTracker::new(),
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
        let _ = self.save_datas();
        out
    }

    /// Stops playback if `player` changes to a world not in `enabledWorlds`.
    pub fn check_world_allowed(&self, world_name: &str) -> bool {
        self.bundle().config.is_world_enabled(world_name)
    }

    /// Flushes `datas.yml` to disk.
    pub fn save_datas(&self) -> std::io::Result<()> {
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
        let next = if prefs.repeat
            && let Some(ref cur) = current
            && let Some(found) = pool.iter().copied().find(|s| s.key == *cur)
        {
            found.clone()
        } else if prefs.shuffle && pool.len() > 1 {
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
}

/// Converts a Soulshale ABI [`Uuid`] to [`uuid::Uuid`].
#[must_use]
pub fn to_std_uuid(raw: Uuid) -> StdUuid {
    StdUuid::from_bytes(uuid_to_bytes(raw))
}
