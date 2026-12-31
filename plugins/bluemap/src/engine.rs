//! In-memory BlueMap state engine: live players, persistent markers, region cache
//! metadata, and render queue progress counters.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use chrono::Utc;
use dashmap::DashMap;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::config::{BlueMapConfig, MapConfig};

/// Live player snapshot tracked in `DashMap` and serialized to BlueMap's
/// `/maps/:map/live/players.json` format.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LivePlayer {
    pub uuid: String,
    pub name: String,
    pub foreign: bool,
    pub position: Position3D,
    pub rotation: Rotation3D,
    pub world: String,
    pub map_id: String,
    pub gamemode: String,
    pub hidden: bool,
    #[serde(skip_serializing)]
    pub last_update_ms: i64,
}

/// 3D world position matching BlueMap's live player JSON schema.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Position3D {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

/// Rotation object matching BlueMap's live player JSON schema.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rotation3D {
    pub pitch: f64,
    pub yaw: f64,
    pub roll: f64,
}

/// BlueMap-compatible `/maps/:map/live/players.json` payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayersPayload {
    pub players: Vec<PlayerJsonEntry>,
}

/// Single player entry serialized in BlueMap's live `players.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerJsonEntry {
    pub uuid: String,
    pub name: String,
    pub foreign: bool,
    pub position: Position3D,
    pub rotation: Rotation3D,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub world: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gamemode: Option<String>,
}

/// Persistent custom POI / marker stored per map in `markers.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MapMarker {
    pub id: String,
    #[serde(default = "default_marker_set")]
    pub set: String,
    pub label: String,
    #[serde(default = "default_marker_type")]
    pub marker_type: String,
    pub position: Position3D,
    #[serde(default)]
    pub detail: String,
    #[serde(default = "default_marker_color")]
    pub color: String,
    #[serde(default = "default_true")]
    pub listed: bool,
    #[serde(default)]
    pub updated_at: String,
}

fn default_marker_set() -> String {
    "poi".to_owned()
}

fn default_marker_type() -> String {
    "poi".to_owned()
}

fn default_marker_color() -> String {
    "#38bdf8".to_owned()
}

fn default_true() -> bool {
    true
}

/// BlueMap-compatible marker set grouping inside `markers.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarkerSetJson {
    pub label: String,
    #[serde(rename = "toggleable")]
    pub toggleable: bool,
    #[serde(rename = "defaultHidden")]
    pub default_hidden: bool,
    pub sorting: i32,
    pub markers: BTreeMap<String, MapMarker>,
}

/// Metadata for a cached region tile (`r.X.Z.mca`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegionTileMeta {
    pub map_id: String,
    pub region_x: i32,
    pub region_z: i32,
    pub last_rendered_ms: i64,
    pub chunk_count: u32,
}

/// Render queue progress snapshot for a single map or global status.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderStatus {
    pub paused: bool,
    pub active_threads: i32,
    pub queued_regions: u64,
    pub rendered_regions: u64,
    pub failed_regions: u64,
    pub current_map: Option<String>,
    pub updated_at: String,
}

/// Map definition + live stats returned by `GET /maps/api/maps`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MapApiEntry {
    #[serde(flatten)]
    pub config: MapConfig,
    pub online_players: usize,
    pub marker_count: usize,
    pub cached_regions: usize,
}

/// Broadcast event pushed to WebSocket clients when live state changes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LiveEvent {
    Players {
        map: String,
        players: Vec<PlayerJsonEntry>,
    },
    Markers {
        map: String,
        count: usize,
    },
    Render {
        status: RenderStatus,
    },
}

/// Central thread-safe BlueMap state shared between plugin hooks, commands, and Axum server.
#[derive(Debug)]
pub struct BlueMapEngine {
    data_dir: PathBuf,
    config: RwLock<BlueMapConfig>,
    players: DashMap<u128, LivePlayer>,
    markers: DashMap<String, BTreeMap<String, MapMarker>>,
    region_cache: DashMap<String, RegionTileMeta>,
    tile_cache: crate::tiles::TileCache,
    paused: AtomicBool,
    queued_regions: AtomicU64,
    rendered_regions: AtomicU64,
    failed_regions: AtomicU64,
    current_map: RwLock<Option<String>>,
    server_url: RwLock<Option<String>>,
    started_at: String,
    events: broadcast::Sender<LiveEvent>,
}

impl BlueMapEngine {
    /// Creates a new engine rooted at `data_dir` and loads persisted markers for configured maps.
    pub fn new(data_dir: PathBuf, config: BlueMapConfig) -> Self {
        let (events, _) = broadcast::channel(256);
        let engine = Self {
            data_dir,
            config: RwLock::new(config),
            players: DashMap::new(),
            markers: DashMap::new(),
            region_cache: DashMap::new(),
            tile_cache: crate::tiles::TileCache::new(),
            paused: AtomicBool::new(false),
            queued_regions: AtomicU64::new(0),
            rendered_regions: AtomicU64::new(0),
            failed_regions: AtomicU64::new(0),
            current_map: RwLock::new(None),
            server_url: RwLock::new(None),
            started_at: Utc::now().to_rfc3339(),
            events,
        };
        engine.load_all_markers();
        engine
    }

    /// Returns a cloned snapshot of the current config.
    pub fn config(&self) -> BlueMapConfig {
        self.config.read().clone()
    }

    /// Atomically replaces the active configuration and loads markers for any newly added maps.
    pub fn reload_config(&self) -> BlueMapConfig {
        let fresh = BlueMapConfig::load_from_dir(&self.data_dir);
        *self.config.write() = fresh.clone();
        self.load_all_markers();
        fresh
    }

    /// Returns the plugin data directory.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// Returns the terrain tile cache backing `/maps/:map/tiles/...`.
    pub fn tiles(&self) -> &crate::tiles::TileCache {
        &self.tile_cache
    }

    /// Stores the bound HTTP URL once the embedded Axum server is listening.
    pub fn set_server_url(&self, url: Option<String>) {
        *self.server_url.write() = url;
    }

    /// Returns the currently listening HTTP URL, if active.
    pub fn server_url(&self) -> Option<String> {
        self.server_url.read().clone()
    }

    /// Returns ISO-8601 startup timestamp.
    pub fn started_at(&self) -> &str {
        &self.started_at
    }

    /// Subscribes to live WebSocket broadcast events.
    pub fn subscribe(&self) -> broadcast::Receiver<LiveEvent> {
        self.events.subscribe()
    }

    /// Checks whether a player with the given gamemode should be hidden per `plugin.conf`.
    pub fn should_hide_gamemode(&self, gamemode: &str) -> bool {
        let cfg = self.config.read();
        let gm = gamemode.to_ascii_lowercase();
        cfg.plugin.hidden_game_modes.iter().any(|h| h == &gm)
    }

    /// Inserts or updates a player on join.
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_player_join(
        &self,
        uuid_key: u128,
        uuid_str: String,
        name: String,
        world: String,
        pos: Position3D,
        rot: Rotation3D,
        gamemode: String,
    ) {
        let map_id = self.config.read().map_id_for_world(&world);
        let hidden = self.should_hide_gamemode(&gamemode);
        let now_ms = Utc::now().timestamp_millis();
        self.players.insert(
            uuid_key,
            LivePlayer {
                uuid: uuid_str,
                name,
                foreign: false,
                position: pos,
                rotation: rot,
                world,
                map_id: map_id.clone(),
                gamemode,
                hidden,
                last_update_ms: now_ms,
            },
        );
        self.broadcast_players_for(&map_id);
    }

    /// Removes a player on leave.
    pub fn remove_player(&self, uuid_key: u128) -> Option<LivePlayer> {
        let removed = self.players.remove(&uuid_key).map(|(_, p)| p);
        if let Some(ref p) = removed {
            self.broadcast_players_for(&p.map_id);
        }
        removed
    }

    /// Throttled move update: mutates the existing `DashMap` entry in-place only if the
    /// position moved significantly (>= 0.15 blocks) or rotation changed (>= 2.5 deg) and
    /// at least `min_interval_ms` elapsed. Returns `true` if updated.
    pub fn update_player_move(
        &self,
        uuid_key: u128,
        world: &str,
        pos: Position3D,
        rot: Rotation3D,
        min_interval_ms: i64,
    ) -> bool {
        let now_ms = Utc::now().timestamp_millis();
        let mut updated_map: Option<String> = None;

        if let Some(mut entry) = self.players.get_mut(&uuid_key) {
            if now_ms - entry.last_update_ms < min_interval_ms {
                return false;
            }
            let pos_changed = (entry.position.x - pos.x).abs() >= 0.15
                || (entry.position.y - pos.y).abs() >= 0.15
                || (entry.position.z - pos.z).abs() >= 0.15;
            let rot_changed =
                (entry.rotation.yaw - rot.yaw).abs() >= 2.5 || (entry.rotation.pitch - rot.pitch).abs() >= 2.5;
            let world_changed = entry.world != world;
            if !pos_changed && !rot_changed && !world_changed {
                return false;
            }

            entry.position = pos;
            entry.rotation = rot;
            entry.last_update_ms = now_ms;
            if world_changed {
                entry.world.clear();
                entry.world.push_str(world);
                entry.map_id = self.config.read().map_id_for_world(world);
            }
            updated_map = Some(entry.map_id.clone());
        }

        if let Some(map_id) = updated_map {
            self.broadcast_players_for(&map_id);
            return true;
        }
        false
    }

    /// Updates a player's gamemode and hidden state.
    pub fn update_player_gamemode(&self, uuid_key: u128, gamemode: &str) {
        let hidden = self.should_hide_gamemode(gamemode);
        let mut map_id = None;
        if let Some(mut entry) = self.players.get_mut(&uuid_key) {
            entry.gamemode.clear();
            entry.gamemode.push_str(gamemode);
            entry.hidden = hidden;
            map_id = Some(entry.map_id.clone());
        }
        if let Some(m) = map_id {
            self.broadcast_players_for(&m);
        }
    }

    /// Returns total tracked online players (including hidden).
    pub fn player_count(&self) -> usize {
        self.players.len()
    }

    /// Builds the BlueMap-compatible live `players.json` payload for a map.
    pub fn players_for_map(&self, map_id: &str) -> PlayersPayload {
        let cfg = self.config.read();
        if !cfg.plugin.live_player_markers {
            return PlayersPayload {
                players: Vec::new(),
            };
        }
        let hide_diff_world = cfg.plugin.hide_different_world;
        let mut players: Vec<PlayerJsonEntry> = self
            .players
            .iter()
            .filter(|entry| !entry.hidden)
            .filter(|entry| {
                !hide_diff_world
                    || entry.map_id.eq_ignore_ascii_case(map_id)
                    || entry.world.eq_ignore_ascii_case(map_id)
            })
            .map(|entry| {
                let p = entry.value();
                PlayerJsonEntry {
                    uuid: p.uuid.clone(),
                    name: p.name.clone(),
                    foreign: !p.map_id.eq_ignore_ascii_case(map_id),
                    position: p.position,
                    rotation: p.rotation,
                    world: Some(p.world.clone()),
                    gamemode: Some(p.gamemode.clone()),
                }
            })
            .collect();
        players.sort_by(|a, b| a.name.cmp(&b.name));
        PlayersPayload { players }
    }

    fn broadcast_players_for(&self, map_id: &str) {
        if self.events.receiver_count() == 0 {
            return;
        }
        let payload = self.players_for_map(map_id);
        let _ = self.events.send(LiveEvent::Players {
            map: map_id.to_owned(),
            players: payload.players,
        });
    }

    /// Adds or updates a persistent custom marker on `map_id` and saves `markers.json`.
    pub fn upsert_marker(&self, map_id: &str, mut marker: MapMarker) -> Result<MapMarker, String> {
        const MAX_MARKERS_PER_MAP: usize = 512;
        const MAX_MARKER_MAPS: usize = 32;
        let map_key = sanitize_id(map_id);
        if map_key.is_empty() {
            return Err("invalid map id".to_owned());
        }
        let id = sanitize_id(&marker.id);
        if id.is_empty() {
            return Err("marker id cannot be empty".to_owned());
        }
        if !self.markers.contains_key(&map_key) && self.markers.len() >= MAX_MARKER_MAPS {
            return Err("too many marker map buckets".to_owned());
        }
        marker.id = id.clone();
        if marker.set.trim().is_empty() {
            marker.set = default_marker_set();
        }
        if marker.marker_type.trim().is_empty() {
            marker.marker_type = default_marker_type();
        }
        if marker.color.trim().is_empty() {
            marker.color = default_marker_color();
        }
        marker.updated_at = Utc::now().to_rfc3339();

        let count = {
            let mut bucket = self.markers.entry(map_key.clone()).or_default();
            if !bucket.contains_key(&id) && bucket.len() >= MAX_MARKERS_PER_MAP {
                return Err("marker limit reached for this map".to_owned());
            }
            bucket.insert(id, marker.clone());
            bucket.len()
        };
        self.save_markers_for(&map_key)?;
        let _ = self.events.send(LiveEvent::Markers {
            map: map_key,
            count,
        });
        Ok(marker)
    }

    /// Removes a marker by id from `map_id` and persists `markers.json`.
    pub fn remove_marker(&self, map_id: &str, marker_id: &str) -> Result<bool, String> {
        let id = sanitize_id(marker_id);
        let (removed, count) = if let Some(mut bucket) = self.markers.get_mut(map_id) {
            let was = bucket.remove(&id).is_some();
            (was, bucket.len())
        } else {
            (false, 0)
        };
        if removed {
            self.save_markers_for(map_id)?;
            let _ = self.events.send(LiveEvent::Markers {
                map: map_id.to_owned(),
                count,
            });
        }
        Ok(removed)
    }

    /// Lists all markers for a given map id.
    pub fn list_markers(&self, map_id: &str) -> Vec<MapMarker> {
        self.markers
            .get(map_id)
            .map(|b| b.values().cloned().collect())
            .unwrap_or_default()
    }

    /// Builds BlueMap-compatible `markers.json` grouped by marker set id.
    pub fn markers_json_for_map(&self, map_id: &str) -> BTreeMap<String, MarkerSetJson> {
        let mut sets: BTreeMap<String, MarkerSetJson> = BTreeMap::new();
        for m in self.list_markers(map_id) {
            let set = sets.entry(m.set.clone()).or_insert_with(|| MarkerSetJson {
                label: if m.set == "poi" {
                    "Points of Interest".to_owned()
                } else {
                    m.set.clone()
                },
                toggleable: true,
                default_hidden: false,
                sorting: 0,
                markers: BTreeMap::new(),
            });
            set.markers.insert(m.id.clone(), m);
        }
        sets
    }

    fn markers_path(&self, map_id: &str) -> PathBuf {
        self.data_dir
            .join("maps")
            .join(sanitize_id(map_id))
            .join("markers.json")
    }

    fn load_all_markers(&self) {
        let map_ids: Vec<String> = self.config.read().maps.iter().map(|m| m.id.clone()).collect();
        for id in map_ids {
            let path = self.markers_path(&id);
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            if let Ok(list) = serde_json::from_str::<Vec<MapMarker>>(&raw) {
                let mut map = BTreeMap::new();
                for m in list {
                    map.insert(m.id.clone(), m);
                }
                self.markers.insert(id, map);
            } else if let Ok(sets) = serde_json::from_str::<BTreeMap<String, MarkerSetJson>>(&raw) {
                let mut map = BTreeMap::new();
                for set in sets.into_values() {
                    for (k, m) in set.markers {
                        map.insert(k, m);
                    }
                }
                self.markers.insert(id, map);
            }
        }
    }

    fn save_markers_for(&self, map_id: &str) -> Result<(), String> {
        let path = self.markers_path(map_id);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        }
        let sets = self.markers_json_for_map(map_id);
        let json =
            serde_json::to_string_pretty(&sets).map_err(|e| format!("serialize markers: {e}"))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, json).map_err(|e| format!("write {}: {e}", tmp.display()))?;
        if path.exists() {
            let _ = fs::remove_file(&path);
        }
        fs::rename(&tmp, &path).map_err(|e| format!("rename {}: {e}", path.display()))?;
        Ok(())
    }

    /// Queues a render task for `map_id` (or all configured maps when `None`).
    pub fn queue_render(&self, map_id: Option<&str>) -> u64 {
        let count = if let Some(id) = map_id {
            *self.current_map.write() = Some(id.to_owned());
            1u64
        } else {
            let maps = self.config.read().maps.clone();
            *self.current_map.write() = maps.first().map(|m| m.id.clone());
            maps.len() as u64
        };
        let total = self.queued_regions.fetch_add(count, Ordering::Relaxed) + count;
        let _ = self.events.send(LiveEvent::Render {
            status: self.render_status(),
        });
        total
    }

    /// Records metadata for a cached region tile.
    pub fn record_region_tile(&self, map_id: &str, rx: i32, rz: i32, chunk_count: u32) {
        let key = format!("{map_id}:{rx}:{rz}");
        self.region_cache.insert(
            key,
            RegionTileMeta {
                map_id: map_id.to_owned(),
                region_x: rx,
                region_z: rz,
                last_rendered_ms: Utc::now().timestamp_millis(),
                chunk_count,
            },
        );
        self.rendered_regions.fetch_add(1, Ordering::Relaxed);
    }

    /// Pauses or resumes render threads.
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
        let _ = self.events.send(LiveEvent::Render {
            status: self.render_status(),
        });
    }

    /// Returns whether rendering is currently paused.
    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    /// Returns the current render queue progress snapshot.
    pub fn render_status(&self) -> RenderStatus {
        let threads = self.config.read().core.render_thread_count.max(1);
        RenderStatus {
            paused: self.paused.load(Ordering::Relaxed),
            active_threads: if self.paused.load(Ordering::Relaxed) {
                0
            } else {
                threads
            },
            queued_regions: self.queued_regions.load(Ordering::Relaxed),
            rendered_regions: self.rendered_regions.load(Ordering::Relaxed),
            failed_regions: self.failed_regions.load(Ordering::Relaxed),
            current_map: self.current_map.read().clone(),
            updated_at: Utc::now().to_rfc3339(),
        }
    }

    /// Returns enriched map entries for `GET /maps/api/maps`.
    pub fn maps_api_payload(&self) -> Vec<MapApiEntry> {
        let cfg = self.config.read();
        cfg.maps
            .iter()
            .map(|m| {
                let online_players = self
                    .players
                    .iter()
                    .filter(|p| !p.hidden && p.map_id.eq_ignore_ascii_case(&m.id))
                    .count();
                let marker_count = self.markers.get(&m.id).map_or(0, |b| b.len());
                let cached_regions = self
                    .region_cache
                    .iter()
                    .filter(|r| r.map_id.eq_ignore_ascii_case(&m.id))
                    .count();
                MapApiEntry {
                    config: m.clone(),
                    online_players,
                    marker_count,
                    cached_regions,
                }
            })
            .collect()
    }
}

/// Sanitizes an identifier to safe ASCII characters for map/marker filenames.
/// Rejects dot-only traversal segments (`.`, `..`) and leading/trailing dots.
pub fn sanitize_id(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-' || *c == '.')
        .collect();
    let trimmed = cleaned.trim_matches('.');
    if trimmed.is_empty() || trimmed.contains("..") {
        String::new()
    } else {
        trimmed.to_owned()
    }
}
