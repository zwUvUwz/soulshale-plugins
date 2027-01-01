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

fn default_shape_set() -> String {
    "claims".to_owned()
}

fn default_shape_type() -> String {
    "shape".to_owned()
}

fn default_line_color() -> String {
    "#facc15".to_owned()
}

fn default_line_width() -> f64 {
    2.0
}

fn default_fill_color() -> String {
    "#facc15".to_owned()
}

fn default_fill_opacity() -> f64 {
    0.22
}

/// Metadata describing a toggleable BlueMap marker layer/set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MarkerSetMeta {
    pub id: String,
    pub label: String,
    #[serde(default = "default_true")]
    pub toggleable: bool,
    #[serde(rename = "defaultHidden", default)]
    pub default_hidden: bool,
    #[serde(default)]
    pub sorting: i32,
}

/// BlueMap-compatible polygon (`shape`), 3D extruded region (`extrude`), or POI marker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShapeMarker {
    pub id: String,
    #[serde(default = "default_shape_set")]
    pub set: String,
    #[serde(rename = "type", default = "default_shape_type")]
    pub marker_type: String,
    pub label: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<Position3D>,
    #[serde(default)]
    pub shape: Vec<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holes: Vec<Vec<[f64; 2]>>,
    #[serde(rename = "minY", default, skip_serializing_if = "Option::is_none")]
    pub min_y: Option<f64>,
    #[serde(rename = "maxY", default, skip_serializing_if = "Option::is_none")]
    pub max_y: Option<f64>,
    #[serde(rename = "lineColor", default = "default_line_color")]
    pub line_color: String,
    #[serde(rename = "lineWidth", default = "default_line_width")]
    pub line_width: f64,
    #[serde(rename = "fillColor", default = "default_fill_color")]
    pub fill_color: String,
    #[serde(rename = "fillOpacity", default = "default_fill_opacity")]
    pub fill_opacity: f64,
    #[serde(default)]
    pub sorting: i32,
    #[serde(default = "default_true")]
    pub listed: bool,
    #[serde(rename = "minZoom", default, skip_serializing_if = "Option::is_none")]
    pub min_zoom: Option<f64>,
    /// Optional structured metadata key/value pairs for clean Info Card badges & search.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub props: BTreeMap<String, String>,
    #[serde(default)]
    pub updated_at: String,
}

/// Persisted shape marker set stored inside `maps/<map>/shapes.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShapeSetJson {
    pub label: String,
    #[serde(rename = "toggleable")]
    pub toggleable: bool,
    #[serde(rename = "defaultHidden")]
    pub default_hidden: bool,
    pub sorting: i32,
    pub markers: BTreeMap<String, ShapeMarker>,
}

/// Combined BlueMap-compatible marker set JSON returned by `/maps/:map/live/markers.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CombinedMarkerSetJson {
    pub label: String,
    #[serde(rename = "toggleable")]
    pub toggleable: bool,
    #[serde(rename = "defaultHidden")]
    pub default_hidden: bool,
    pub sorting: i32,
    pub markers: BTreeMap<String, serde_json::Value>,
}

/// Escapes HTML special characters to neutralize stored XSS in popup fields.
pub fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Validates a shape marker's color string and falls back to `#facc15` if unsafe/invalid.
fn sanitize_css_color(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if let Some(hex) = trimmed.strip_prefix('#')
        && matches!(hex.len(), 3 | 4 | 6 | 8)
        && hex.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return trimmed.to_owned();
    }
    fallback.to_owned()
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
    pub cached_tiles: usize,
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
    Shapes {
        map: String,
        set: String,
        count: usize,
    },
    Tiles {
        map: String,
        updated: u32,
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
    shapes: DashMap<String, BTreeMap<String, ShapeSetJson>>,
    region_cache: DashMap<String, RegionTileMeta>,
    tile_cache: crate::tiles::TileCache,
    mesh_runtime: crate::mesh::MeshRuntime,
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
        let db_path = data_dir.join(&config.storage.db_filename);
        let tile_cache = crate::tiles::TileCache::new();
        if let Ok(store) = crate::storage::TileStore::open(&db_path, config.storage.use_compression()) {
            tile_cache.attach_store(std::sync::Arc::new(store), config.storage.max_ram_tiles);
        } else {
            tile_cache.set_max_ram_tiles(config.storage.max_ram_tiles);
        }

        let mesh_runtime = crate::mesh::MeshRuntime::new();
        if config.core.enable_3d_meshes {
            let mesh_db = data_dir.join(&config.core.meshes_db_filename);
            if let Ok(mstore) = crate::mesh::storage::MeshStore::open(&mesh_db, config.core.max_db_mb) {
                mesh_runtime.attach_store(std::sync::Arc::new(mstore));
            }
        }

        let engine = Self {
            data_dir,
            config: RwLock::new(config),
            players: DashMap::new(),
            markers: DashMap::new(),
            shapes: DashMap::new(),
            region_cache: DashMap::new(),
            tile_cache,
            mesh_runtime,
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

    /// Atomically inspired by the active configuration and loads markers for any newly added maps.
    pub fn reload_config(&self) -> BlueMapConfig {
        let fresh = BlueMapConfig::load_from_dir(&self.data_dir);
        self.tile_cache.set_max_ram_tiles(fresh.storage.max_ram_tiles);
        if let Some(mstore) = self.mesh_runtime.store() {
            mstore.set_max_db_mb(fresh.core.max_db_mb);
        }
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

    /// Returns the 3D `.b3m` mesh runtime and persistent store.
    pub fn meshes(&self) -> &crate::mesh::MeshRuntime {
        &self.mesh_runtime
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
        let hide_uuids = cfg.plugin.hide_player_uuids;
        let round_coords = cfg.plugin.round_player_coords;
        let hide_gm = cfg.plugin.hide_gamemode;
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
                let pos = if round_coords {
                    Position3D {
                        x: (p.position.x / 16.0).floor() * 16.0 + 8.0,
                        y: (p.position.y / 16.0).floor() * 16.0,
                        z: (p.position.z / 16.0).floor() * 16.0 + 8.0,
                    }
                } else {
                    p.position
                };
                PlayerJsonEntry {
                    uuid: if hide_uuids {
                        String::new()
                    } else {
                        p.uuid.clone()
                    },
                    name: p.name.clone(),
                    foreign: !p.map_id.eq_ignore_ascii_case(map_id),
                    position: pos,
                    rotation: p.rotation,
                    world: Some(p.world.clone()),
                    gamemode: (!hide_gm).then(|| p.gamemode.clone()),
                }
            })
            .collect();
        players.sort_by(|a, b| a.name.cmp(&b.name));
        PlayersPayload { players }
    }

    /// Broadcasts a tile-batch refresh event to connected WebSocket clients.
    pub fn broadcast_tiles(&self, map_id: &str, updated: u32) {
        if self.events.receiver_count() == 0 {
            return;
        }
        let _ = self.events.send(LiveEvent::Tiles {
            map: map_id.to_owned(),
            updated,
        });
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

    /// Upserts a polygon/extrude `ShapeMarker` into `map_id` under marker set `meta`.
    pub fn upsert_shape(
        &self,
        map_id: &str,
        meta: MarkerSetMeta,
        mut marker: ShapeMarker,
    ) -> Result<ShapeMarker, String> {
        const MAX_SHAPES_PER_SET: usize = 4096;
        const MAX_SETS_PER_MAP: usize = 32;
        let map_key = sanitize_id(map_id);
        let set_key = sanitize_id(&meta.id);
        let id = sanitize_id(&marker.id);
        if map_key.is_empty() || set_key.is_empty() || id.is_empty() {
            return Err("invalid map, set, or marker id".to_owned());
        }
        if marker.marker_type != "poi" && marker.shape.len() < 3 {
            return Err("shape marker requires at least 3 vertices".to_owned());
        }
        marker.id = id.clone();
        marker.set = set_key.clone();
        if marker.marker_type != "shape"
            && marker.marker_type != "extrude"
            && marker.marker_type != "poi"
        {
            marker.marker_type = default_shape_type();
        }
        marker.line_color = sanitize_css_color(&marker.line_color, "#facc15");
        marker.fill_color = sanitize_css_color(&marker.fill_color, "#facc15");
        marker.line_width = marker.line_width.clamp(0.5, 16.0);
        marker.fill_opacity = marker.fill_opacity.clamp(0.0, 1.0);
        marker.updated_at = Utc::now().to_rfc3339();

        let count = {
            let mut map_sets = self.shapes.entry(map_key.clone()).or_default();
            if !map_sets.contains_key(&set_key) && map_sets.len() >= MAX_SETS_PER_MAP {
                return Err("shape set limit reached for this map".to_owned());
            }
            let set = map_sets.entry(set_key.clone()).or_insert_with(|| ShapeSetJson {
                label: if meta.label.trim().is_empty() {
                    set_key.clone()
                } else {
                    meta.label
                },
                toggleable: meta.toggleable,
                default_hidden: meta.default_hidden,
                sorting: meta.sorting,
                markers: BTreeMap::new(),
            });
            if !set.markers.contains_key(&id) && set.markers.len() >= MAX_SHAPES_PER_SET {
                return Err("shape marker limit reached for this set".to_owned());
            }
            set.markers.insert(id, marker.clone());
            set.markers.len()
        };
        let _ = self.save_shapes_for(&map_key);
        let _ = self.events.send(LiveEvent::Shapes {
            map: map_key,
            set: set_key,
            count,
        });
        Ok(marker)
    }

    /// Atomically inspired by all markers inside a shape set on `map_id`.
    pub fn replace_shape_set(
        &self,
        map_id: &str,
        meta: MarkerSetMeta,
        markers: Vec<ShapeMarker>,
    ) -> Result<usize, String> {
        const MAX_SHAPES_PER_SET: usize = 4096;
        let map_key = sanitize_id(map_id);
        let set_key = sanitize_id(&meta.id);
        if map_key.is_empty() || set_key.is_empty() {
            return Err("invalid map or set id".to_owned());
        }
        let now = Utc::now().to_rfc3339();
        let mut next = BTreeMap::new();
        for mut m in markers.into_iter().take(MAX_SHAPES_PER_SET) {
            let id = sanitize_id(&m.id);
            if id.is_empty() {
                continue;
            }
            if m.marker_type != "poi" && m.shape.len() < 3 {
                continue;
            }
            m.id = id.clone();
            m.set = set_key.clone();
            if m.marker_type != "shape" && m.marker_type != "extrude" && m.marker_type != "poi" {
                m.marker_type = default_shape_type();
            }
            m.line_color = sanitize_css_color(&m.line_color, "#facc15");
            m.fill_color = sanitize_css_color(&m.fill_color, "#facc15");
            m.line_width = m.line_width.clamp(0.5, 16.0);
            m.fill_opacity = m.fill_opacity.clamp(0.0, 1.0);
            m.updated_at = now.clone();
            next.insert(id, m);
        }
        let count = next.len();
        let unchanged = self
            .shapes
            .get(&map_key)
            .and_then(|sets| sets.get(&set_key).map(|prev| shape_sets_equal_ignoring_ts(prev, &meta, &next)))
            .unwrap_or(false);
        if unchanged {
            return Ok(count);
        }
        {
            let mut map_sets = self.shapes.entry(map_key.clone()).or_default();
            map_sets.insert(
                set_key.clone(),
                ShapeSetJson {
                    label: if meta.label.trim().is_empty() {
                        set_key.clone()
                    } else {
                        meta.label
                    },
                    toggleable: meta.toggleable,
                    default_hidden: meta.default_hidden,
                    sorting: meta.sorting,
                    markers: next,
                },
            );
        }
        let _ = self.save_shapes_for(&map_key);
        let _ = self.events.send(LiveEvent::Shapes {
            map: map_key,
            set: set_key,
            count,
        });
        Ok(count)
    }

    /// Removes a marker from either the POI bucket or the named shape set on `map_id`.
    pub fn remove_marker_in_set(
        &self,
        map_id: &str,
        set_id: &str,
        marker_id: &str,
    ) -> Result<bool, String> {
        let map_key = sanitize_id(map_id);
        let set_key = sanitize_id(set_id);
        let id = sanitize_id(marker_id);
        if map_key.is_empty() || id.is_empty() {
            return Ok(false);
        }
        let mut removed_shape = None;
        if let Some(mut map_sets) = self.shapes.get_mut(&map_key)
            && let Some(set) = map_sets.get_mut(&set_key)
            && set.markers.remove(&id).is_some()
        {
            removed_shape = Some(set.markers.len());
        }
        if let Some(count) = removed_shape {
            let _ = self.save_shapes_for(&map_key);
            let _ = self.events.send(LiveEvent::Shapes {
                map: map_key,
                set: set_key,
                count,
            });
            return Ok(true);
        }
        self.remove_marker(&map_key, &id)
    }

    /// Returns all persisted shape sets for `map_id`.
    pub fn shapes_json_for_map(&self, map_id: &str) -> BTreeMap<String, ShapeSetJson> {
        self.shapes
            .get(map_id)
            .map(|sets| sets.clone())
            .unwrap_or_default()
    }

    /// Builds combined BlueMap-compatible `markers.json` containing both POI sets and shape sets.
    pub fn combined_markers_json_for_map(
        &self,
        map_id: &str,
    ) -> BTreeMap<String, CombinedMarkerSetJson> {
        let mut out: BTreeMap<String, CombinedMarkerSetJson> = BTreeMap::new();
        for (set_id, set) in self.markers_json_for_map(map_id) {
            let entry = out.entry(set_id).or_insert_with(|| CombinedMarkerSetJson {
                label: set.label,
                toggleable: set.toggleable,
                default_hidden: set.default_hidden,
                sorting: set.sorting,
                markers: BTreeMap::new(),
            });
            for (mid, m) in set.markers {
                if let Ok(val) = serde_json::to_value(m) {
                    entry.markers.insert(mid, val);
                }
            }
        }
        for (set_id, set) in self.shapes_json_for_map(map_id) {
            let entry = out.entry(set_id).or_insert_with(|| CombinedMarkerSetJson {
                label: set.label,
                toggleable: set.toggleable,
                default_hidden: set.default_hidden,
                sorting: set.sorting,
                markers: BTreeMap::new(),
            });
            for (mid, m) in set.markers {
                if let Ok(val) = serde_json::to_value(m) {
                    entry.markers.insert(mid, val);
                }
            }
        }
        out
    }

    fn shapes_path(&self, map_id: &str) -> PathBuf {
        self.data_dir
            .join("maps")
            .join(sanitize_id(map_id))
            .join("shapes.json")
    }

    fn save_shapes_for(&self, map_id: &str) -> Result<(), String> {
        let path = self.shapes_path(map_id);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        }
        let sets: BTreeMap<String, ShapeSetJson> = self
            .shapes_json_for_map(map_id)
            .into_iter()
            .filter(|(k, _)| k != "nieko_custom")
            .collect();
        let json =
            serde_json::to_string_pretty(&sets).map_err(|e| format!("serialize shapes: {e}"))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, json).map_err(|e| format!("write {}: {e}", tmp.display()))?;
        if path.exists() {
            let _ = fs::remove_file(&path);
        }
        fs::rename(&tmp, &path).map_err(|e| format!("rename {}: {e}", path.display()))?;
        Ok(())
    }

    fn markers_path(&self, map_id: &str) -> PathBuf {
        self.data_dir
            .join("maps")
            .join(sanitize_id(map_id))
            .join("markers.json")
    }

    fn load_all_markers(&self) {
        let cfg = self.config.read().clone();
        let map_ids: Vec<String> = cfg.maps.iter().map(|m| m.id.clone()).collect();
        for id in map_ids {
            let path = self.markers_path(&id);
            if let Ok(raw) = fs::read_to_string(&path) {
                if let Ok(list) = serde_json::from_str::<Vec<MapMarker>>(&raw) {
                    let mut map = BTreeMap::new();
                    for m in list {
                        map.insert(m.id.clone(), m);
                    }
                    self.markers.insert(id.clone(), map);
                } else if let Ok(sets) = serde_json::from_str::<BTreeMap<String, MarkerSetJson>>(&raw) {
                    let mut map = BTreeMap::new();
                    for set in sets.into_values() {
                        for (k, m) in set.markers {
                            map.insert(k, m);
                        }
                    }
                    self.markers.insert(id.clone(), map);
                }
            }
            let shapes_path = self.shapes_path(&id);
            if let Ok(raw_shapes) = fs::read_to_string(&shapes_path)
                && let Ok(sets) = serde_json::from_str::<BTreeMap<String, ShapeSetJson>>(&raw_shapes)
            {
                self.shapes.insert(id, sets);
            }
        }
        if cfg.core.scan_for_mod_resources {
            self.load_nieko_readonly_overlay(&cfg);
        }
    }

    /// Reads `../Nieko/data/placed_{blocks,furniture,crops}.json` (read-only, zero Nieko changes)
    /// into a toggleable `nieko_custom` marker layer (`defaultHidden: true`, capped at 256 items).
    fn load_nieko_readonly_overlay(&self, cfg: &BlueMapConfig) {
        const MAX_NIEKO_ITEMS: usize = 256;
        let Some(plugins_dir) = self.data_dir.parent() else {
            return;
        };
        let nieko_data = [
            plugins_dir.join("Nieko").join("data"),
            plugins_dir.join("nieko").join("data"),
        ]
        .into_iter()
        .find(|p| p.is_dir());
        let Some(ndir) = nieko_data else {
            return;
        };
        let mut by_map: BTreeMap<String, BTreeMap<String, ShapeMarker>> = BTreeMap::new();
        let mut total = 0usize;

        let parse_key = |k: &str| -> Option<(String, f64, f64, f64)> {
            let mut parts = k.split(':');
            let w = parts.next()?.to_owned();
            let x = parts.next()?.parse::<f64>().ok()?;
            let y = parts.next()?.parse::<f64>().ok()?;
            let z = parts.next()?.parse::<f64>().ok()?;
            Some((w, x, y, z))
        };

        // 1. placed_blocks.json
        if let Ok(raw) = fs::read_to_string(ndir.join("placed_blocks.json"))
            && let Ok(map) = serde_json::from_str::<BTreeMap<String, String>>(&raw)
        {
            for (k, id) in map {
                if total >= MAX_NIEKO_ITEMS {
                    break;
                }
                let Some((w, x, y, z)) = parse_key(&k) else {
                    continue;
                };
                let mid = cfg.map_id_for_world(&w);
                let slug = sanitize_id(&format!("nb_{x}_{y}_{z}"));
                let mut props = BTreeMap::new();
                props.insert("kind".to_owned(), "custom_block".to_owned());
                props.insert("item".to_owned(), id.clone());
                by_map.entry(mid).or_default().insert(
                    slug.clone(),
                    ShapeMarker {
                        id: slug,
                        set: "nieko_custom".to_owned(),
                        marker_type: "poi".to_owned(),
                        label: id.rsplit(':').next().unwrap_or(&id).to_owned(),
                        detail: format!("Nieko block: {id}\n({x:.0}, {y:.0}, {z:.0})"),
                        link: None,
                        position: Some(Position3D { x, y, z }),
                        shape: Vec::new(),
                        holes: Vec::new(),
                        min_y: None,
                        max_y: None,
                        line_color: "#f59e0b".to_owned(),
                        line_width: 1.5,
                        fill_color: "#f59e0b".to_owned(),
                        fill_opacity: 0.25,
                        sorting: 50,
                        listed: true,
                        min_zoom: None,
                        props,
                        updated_at: Utc::now().to_rfc3339(),
                    },
                );
                total += 1;
            }
        }

        // 2. placed_furniture.json
        if let Ok(raw) = fs::read_to_string(ndir.join("placed_furniture.json"))
            && let Ok(map) = serde_json::from_str::<BTreeMap<String, serde_json::Value>>(&raw)
        {
            for (k, v) in map {
                if total >= MAX_NIEKO_ITEMS {
                    break;
                }
                let Some((w, x, y, z)) = parse_key(&k) else {
                    continue;
                };
                let fid = v
                    .get("furniture_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("furniture");
                let mid = cfg.map_id_for_world(&w);
                let slug = sanitize_id(&format!("nf_{x}_{y}_{z}"));
                let mut props = BTreeMap::new();
                props.insert("kind".to_owned(), "furniture".to_owned());
                props.insert("item".to_owned(), fid.to_owned());
                by_map.entry(mid).or_default().insert(
                    slug.clone(),
                    ShapeMarker {
                        id: slug,
                        set: "nieko_custom".to_owned(),
                        marker_type: "poi".to_owned(),
                        label: fid.rsplit(':').next().unwrap_or(fid).to_owned(),
                        detail: format!("Nieko furniture: {fid}\n({x:.0}, {y:.0}, {z:.0})"),
                        link: None,
                        position: Some(Position3D { x, y, z }),
                        shape: Vec::new(),
                        holes: Vec::new(),
                        min_y: None,
                        max_y: None,
                        line_color: "#f472b6".to_owned(),
                        line_width: 1.5,
                        fill_color: "#f472b6".to_owned(),
                        fill_opacity: 0.25,
                        sorting: 51,
                        listed: true,
                        min_zoom: None,
                        props,
                        updated_at: Utc::now().to_rfc3339(),
                    },
                );
                total += 1;
            }
        }

        // 3. placed_crops.json
        if let Ok(raw) = fs::read_to_string(ndir.join("placed_crops.json"))
            && let Ok(map) = serde_json::from_str::<BTreeMap<String, serde_json::Value>>(&raw)
        {
            for (k, v) in map {
                if total >= MAX_NIEKO_ITEMS {
                    break;
                }
                let Some((w, x, y, z)) = parse_key(&k) else {
                    continue;
                };
                let cid = v
                    .get("visual_model")
                    .or_else(|| v.get("seed_id"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("crop");
                let mid = cfg.map_id_for_world(&w);
                let slug = sanitize_id(&format!("nc_{x}_{y}_{z}"));
                let mut props = BTreeMap::new();
                props.insert("kind".to_owned(), "crop".to_owned());
                props.insert("item".to_owned(), cid.to_owned());
                by_map.entry(mid).or_default().insert(
                    slug.clone(),
                    ShapeMarker {
                        id: slug,
                        set: "nieko_custom".to_owned(),
                        marker_type: "poi".to_owned(),
                        label: cid.rsplit(':').next().unwrap_or(cid).to_owned(),
                        detail: format!("Nieko crop: {cid}\n({x:.0}, {y:.0}, {z:.0})"),
                        link: None,
                        position: Some(Position3D { x, y, z }),
                        shape: Vec::new(),
                        holes: Vec::new(),
                        min_y: None,
                        max_y: None,
                        line_color: "#4ade80".to_owned(),
                        line_width: 1.5,
                        fill_color: "#4ade80".to_owned(),
                        fill_opacity: 0.25,
                        sorting: 52,
                        listed: true,
                        min_zoom: None,
                        props,
                        updated_at: Utc::now().to_rfc3339(),
                    },
                );
                total += 1;
            }
        }

        for (mid, markers) in by_map {
            let mut map_sets = self.shapes.entry(mid).or_default();
            map_sets.insert(
                "nieko_custom".to_owned(),
                ShapeSetJson {
                    label: "Nieko Custom Blocks & Furniture".to_owned(),
                    toggleable: true,
                    default_hidden: true,
                    sorting: 80,
                    markers,
                },
            );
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
                let poi_count = self.markers.get(&m.id).map_or(0, |b| b.len());
                let shape_count = self
                    .shapes
                    .get(&m.id)
                    .map_or(0, |sets| sets.values().map(|s| s.markers.len()).sum());
                let marker_count = poi_count + shape_count;
                let cached_regions = self
                    .region_cache
                    .iter()
                    .filter(|r| r.map_id.eq_ignore_ascii_case(&m.id))
                    .count();
                let cached_tiles = self.tile_cache.len_for_map(&m.id);
                MapApiEntry {
                    config: m.clone(),
                    online_players,
                    marker_count,
                    cached_regions,
                    cached_tiles,
                }
            })
            .collect()
    }

    /// Prunes expired/excess persisted terrain tiles and 3D mesh regions, checkpointing WAL.
    pub fn prune_storage(&self) -> u64 {
        let cfg = self.config.read().clone();
        let now_ms = Utc::now().timestamp_millis();
        let tiles_removed = self.tile_cache.prune_store(
            cfg.storage.max_db_tiles_per_map,
            cfg.storage.tile_ttl_days,
            now_ms,
        );
        let meshes_removed = self.mesh_runtime.prune(cfg.core.mesh_ttl_days, now_ms);
        tiles_removed + meshes_removed
    }

    /// Purges all cached tiles and 3D meshes (RAM + SQLite) for `map_id` or all maps when `None`.
    pub fn purge_tiles(&self, map_id: Option<&str>) -> u64 {
        let removed = self.tile_cache.clear(map_id);
        let _ = self.mesh_runtime.purge(map_id);
        if let Some(id) = map_id {
            self.region_cache
                .retain(|_, v| !v.map_id.eq_ignore_ascii_case(id));
        } else {
            self.region_cache.clear();
        }
        removed
    }

    /// Returns combined RAM + SQLite tile storage metrics.
    pub fn storage_stats(&self) -> (usize, usize, crate::storage::TileStorageStats) {
        let max_ram = self.config.read().storage.max_ram_tiles;
        (self.tile_cache.len(), max_ram, self.tile_cache.storage_stats())
    }
}

fn shape_sets_equal_ignoring_ts(
    prev: &ShapeSetJson,
    meta: &MarkerSetMeta,
    next: &BTreeMap<String, ShapeMarker>,
) -> bool {
    let want_label = if meta.label.trim().is_empty() {
        meta.id.as_str()
    } else {
        meta.label.as_str()
    };
    if prev.label != want_label
        || prev.toggleable != meta.toggleable
        || prev.default_hidden != meta.default_hidden
        || prev.sorting != meta.sorting
        || prev.markers.len() != next.len()
    {
        return false;
    }
    prev.markers.iter().all(|(k, a)| {
        next.get(k).is_some_and(|b| {
            a.id == b.id
                && a.set == b.set
                && a.marker_type == b.marker_type
                && a.label == b.label
                && a.detail == b.detail
                && a.link == b.link
                && a.position == b.position
                && a.shape == b.shape
                && a.holes == b.holes
                && a.min_y == b.min_y
                && a.max_y == b.max_y
                && a.line_color == b.line_color
                && (a.line_width - b.line_width).abs() < f64::EPSILON
                && a.fill_color == b.fill_color
                && (a.fill_opacity - b.fill_opacity).abs() < f64::EPSILON
                && a.sorting == b.sorting
                && a.listed == b.listed
                && a.min_zoom == b.min_zoom
                && a.props == b.props
        })
    })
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
