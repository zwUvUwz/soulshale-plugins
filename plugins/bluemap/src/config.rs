//! Lightweight HOCON / BlueMap `*.conf` parser and configuration model.
//!
//! Compatible with real BlueMap configuration files:
//! - `core.conf` (`data`, `render-thread-count`, `accept-download`, `metrics`)
//! - `plugin.conf` (`live-player-markers`, `hidden-game-modes`, `hide-vanished`,
//!   `hide-invisible`, `hide-sneaking`, `hide-different-world`, `player-render-limit`,
//!   `full-update-interval`)
//! - `webapp.conf` (`enabled`, `webroot`, `default-to-flat-view`, `min-zoom-distance`,
//!   `max-zoom-distance`, `title`)
//! - `webserver.conf` (`enabled`, `webroot`, `port`, `ip` / `bind`)
//! - `maps/*.conf` (`world`, `dimension`, `name`, `sorting`, `start-pos`, `sky-color`,
//!   `void-color`, `sky-light`, `ambient-light`, `remove-caves-below-y`, `enable-flat-view`,
//!   `enable-perspective-view`, `enable-free-flight-view`, `enable-hires`, `storage`)

use std::collections::BTreeMap;
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

/// Aggregated BlueMap configuration loaded from disk (or defaults).
#[derive(Debug, Clone)]
pub struct BlueMapConfig {
    /// Core engine settings (`core.conf`).
    pub core: CoreConfig,
    /// Plugin live-tracking settings (`plugin.conf`).
    pub plugin: PluginConfig,
    /// Webapp presentation settings (`webapp.conf`).
    pub webapp: WebappConfig,
    /// Embedded HTTP/WS server settings (`webserver.conf`).
    pub webserver: WebserverConfig,
    /// Tile storage, compression, and retention settings (`storages/sql.conf`).
    pub storage: StorageConfig,
    /// Configured maps (`maps/*.conf`), sorted by `(sorting, id)`.
    pub maps: Vec<MapConfig>,
    /// Non-fatal warnings encountered while parsing configs.
    pub warnings: Vec<String>,
}

impl Default for BlueMapConfig {
    fn default() -> Self {
        Self {
            core: CoreConfig::default(),
            plugin: PluginConfig::default(),
            webapp: WebappConfig::default(),
            webserver: WebserverConfig::default(),
            storage: StorageConfig::default(),
            maps: default_maps(),
            warnings: Vec::new(),
        }
    }
}

/// Settings from `core.conf`.
#[derive(Debug, Clone)]
pub struct CoreConfig {
    pub accept_download: bool,
    pub data_dir: String,
    pub render_thread_count: i32,
    pub scan_for_mod_resources: bool,
    pub metrics: bool,
    /// Optional local path to an operator-supplied Vanilla Minecraft client `.jar`.
    pub client_jar_path: String,
    /// Filename for the separate 3D `.b3m` mesh SQLite DB inside `data_dir`.
    pub meshes_db_filename: String,
    /// Hard disk budget cap in MiB for `bluemap_meshes.db` (`0` = unlimited).
    pub max_db_mb: u64,
    /// Optional TTL in days for 3D region meshes (`0` = keep until `max_db_mb`).
    pub mesh_ttl_days: u32,
    /// Chunk radius around spawn/player built for 3D `.b3m` meshes.
    pub hires_render_radius: i32,
    /// Distance in blocks at which the 3D viewer transitions from `.b3m` meshes to `hbin` LOD.
    pub hires_distance: f64,
    /// Master switch for compiling atlas + `.b3m` 3D meshes.
    pub enable_3d_meshes: bool,
    /// When `true`, renders `*_leaves` over a darkened opaque backing (eliminates snow alpha dots
    /// and enables greedy-merging/face-culling of interior foliage for 2x+ smaller meshes).
    pub fast_leaves: bool,
}

impl Default for CoreConfig {
    fn default() -> Self {
        Self {
            // Native Rust Soulshale BlueMap downloads ZERO Mojang client jars or assets.
            accept_download: false,
            data_dir: "bluemap".to_owned(),
            render_thread_count: 1,
            scan_for_mod_resources: false,
            metrics: false,
            client_jar_path: String::new(),
            meshes_db_filename: "bluemap_meshes.db".to_owned(),
            max_db_mb: 512,
            mesh_ttl_days: 0,
            hires_render_radius: 4,
            hires_distance: 160.0,
            enable_3d_meshes: true,
            fast_leaves: true,
        }
    }
}

/// Settings from `plugin.conf`.
#[derive(Debug, Clone)]
pub struct PluginConfig {
    pub live_player_markers: bool,
    pub hidden_game_modes: Vec<String>,
    pub hide_vanished: bool,
    pub hide_invisible: bool,
    pub hide_sneaking: bool,
    pub hide_different_world: bool,
    pub hide_below_sky_light: i32,
    pub hide_below_block_light: i32,
    pub player_render_limit: i32,
    pub full_update_interval: i32,
    /// Native Rust port never downloads skins from Mojang; kept for config compatibility.
    pub skin_download: bool,
    /// Redacts player UUIDs in `/maps/:map/live/players.json`.
    pub hide_player_uuids: bool,
    /// Rounds player coordinates to nearest 16 blocks (chunk-level) for privacy.
    pub round_player_coords: bool,
    /// Omits player gamemode from `/maps/:map/live/players.json`.
    pub hide_gamemode: bool,
    /// Optional token required for `POST/DELETE /maps/:map/live/markers` and `/shapes`.
    /// When empty, only loopback (`127.0.0.1` / `::1`) callers may mutate markers.
    pub marker_write_token: String,
}

impl Default for PluginConfig {
    fn default() -> Self {
        Self {
            live_player_markers: true,
            hidden_game_modes: vec!["spectator".to_owned()],
            hide_vanished: true,
            hide_invisible: true,
            hide_sneaking: false,
            hide_different_world: false,
            hide_below_sky_light: 0,
            hide_below_block_light: 0,
            player_render_limit: -1,
            full_update_interval: 1440,
            skin_download: false,
            hide_player_uuids: false,
            round_player_coords: false,
            hide_gamemode: false,
            marker_write_token: String::new(),
        }
    }
}

/// Persistent SQLite tile storage & bloat-control settings (`storages/sql.conf`).
#[derive(Debug, Clone)]
pub struct StorageConfig {
    pub storage_type: String,
    /// Safe basename inside plugin `data_dir` (never arbitrary traversal path).
    pub db_filename: String,
    /// `"deflate"` | `"gzip"` | `"none"` (native store uses DEFLATE when smaller than raw).
    pub compression: String,
    /// Maximum decoded tiles kept in RAM cache.
    pub max_ram_tiles: usize,
    /// Maximum tiles retained in SQLite per map (`0` = unlimited).
    pub max_db_tiles_per_map: usize,
    /// Drop tiles older than N days (`0` = keep until cap).
    pub tile_ttl_days: u32,
    /// Skip persisting empty/unpopulated air-only chunks.
    pub skip_empty_chunks: bool,
    /// Background retention prune & WAL checkpoint cadence in seconds.
    pub prune_interval_secs: u64,
    /// Radius (in chunks) captured around world spawn on boot & default `/bluemap render`.
    pub initial_render_radius: i32,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            storage_type: "sql".to_owned(),
            db_filename: "bluemap_tiles.db".to_owned(),
            compression: "deflate".to_owned(),
            max_ram_tiles: 2048,
            max_db_tiles_per_map: 50_000,
            tile_ttl_days: 0,
            skip_empty_chunks: true,
            prune_interval_secs: 1800,
            initial_render_radius: 6,
        }
    }
}

impl StorageConfig {
    pub fn use_compression(&self) -> bool {
        !self.compression.eq_ignore_ascii_case("none")
    }
}

/// Settings from `webapp.conf`.
#[derive(Debug, Clone)]
pub struct WebappConfig {
    pub enabled: bool,
    pub webroot: String,
    pub title: String,
    pub default_to_flat_view: bool,
    pub start_location: Option<String>,
    pub min_zoom_distance: f64,
    pub max_zoom_distance: f64,
    pub resolution_default: f64,
    pub use_cookies: bool,
}

impl Default for WebappConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            webroot: "bluemap/web".to_owned(),
            title: "Soulshale BlueMap".to_owned(),
            default_to_flat_view: false,
            start_location: None,
            min_zoom_distance: 5.0,
            max_zoom_distance: 100_000.0,
            resolution_default: 1.0,
            use_cookies: true,
        }
    }
}

/// Settings from `webserver.conf`.
#[derive(Debug, Clone)]
pub struct WebserverConfig {
    pub enabled: bool,
    pub webroot: String,
    pub ip: String,
    /// Port number. `0` means OS-assigned ephemeral port ("auto").
    pub port: u16,
    /// Explicit bind string override (e.g. `"127.0.0.1:0"`, `"0.0.0.0:8100"`, `"auto"`).
    pub bind: Option<String>,
}

impl Default for WebserverConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            webroot: "bluemap/web".to_owned(),
            ip: "127.0.0.1".to_owned(),
            port: 8100,
            bind: None,
        }
    }
}

impl WebserverConfig {
    /// Resolves the socket address to bind the embedded HTTP/WS server to.
    ///
    /// Supports:
    /// - `bind = "auto"` or `bind = "0"` or `port = 0` -> `127.0.0.1:0` (or configured `ip:0`)
    /// - `bind = "127.0.0.1:0"` -> parsed directly
    /// - default `ip:port` (`127.0.0.1:8100`)
    pub fn bind_addr(&self) -> SocketAddr {
        if let Some(raw) = &self.bind {
            let trimmed = raw.trim();
            if trimmed.eq_ignore_ascii_case("auto") || trimmed == "0" {
                let ip = self.ip.parse().unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
                return SocketAddr::new(ip, 0);
            }
            if let Ok(addr) = trimmed.parse::<SocketAddr>() {
                return addr;
            }
            if let Ok(p) = trimmed.parse::<u16>() {
                let ip = self.ip.parse().unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
                return SocketAddr::new(ip, p);
            }
        }
        let ip = self
            .ip
            .parse()
            .unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
        SocketAddr::new(ip, self.port)
    }
}

/// Settings parsed from a single `maps/<id>.conf` file.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MapConfig {
    pub id: String,
    pub world: String,
    pub dimension: String,
    pub name: String,
    pub sorting: i32,
    pub start_pos: [f64; 2],
    pub sky_color: String,
    pub void_color: String,
    pub sky_light: f64,
    pub ambient_light: f64,
    pub remove_caves_below_y: i32,
    /// Whether to include ceiling layers (default `false` in Nether to skip bedrock roof).
    pub render_ceiling: bool,
    /// Optional upper Y clip for 3D meshing (e.g. `Some(118)` in Nether when `render-ceiling: false`).
    pub max_render_y: Option<i32>,
    pub enable_perspective_view: bool,
    pub enable_flat_view: bool,
    pub enable_free_flight_view: bool,
    pub enable_hires: bool,
    pub storage: String,
}

impl MapConfig {
    /// Creates a sensible default map configuration for a world id.
    pub fn default_for(id: &str, world: &str, dimension: &str, name: &str, sorting: i32) -> Self {
        let (sky_color, void_color, ambient_light, remove_caves_below_y, render_ceiling, max_render_y) = match dimension {
            "minecraft:the_nether" => ("#290000", "#150000", 0.6, -10_000, false, Some(118)),
            "minecraft:the_end" => ("#080010", "#080010", 0.6, -10_000, true, None),
            _ => ("#7dabff", "#000000", 0.1, 55, true, None),
        };
        Self {
            id: id.to_owned(),
            world: world.to_owned(),
            dimension: dimension.to_owned(),
            name: name.to_owned(),
            sorting,
            start_pos: [0.0, 0.0],
            sky_color: sky_color.to_owned(),
            void_color: void_color.to_owned(),
            sky_light: 1.0,
            ambient_light,
            remove_caves_below_y,
            render_ceiling,
            max_render_y,
            enable_perspective_view: true,
            enable_flat_view: true,
            enable_free_flight_view: true,
            enable_hires: true,
            storage: "file".to_owned(),
        }
    }
}

/// Default trio of maps matching standard Minecraft dimensions.
pub fn default_maps() -> Vec<MapConfig> {
    vec![
        MapConfig::default_for(
            "overworld",
            "Overworld",
            "minecraft:overworld",
            "Overworld (overworld)",
            0,
        ),
        MapConfig::default_for(
            "overworld_the_nether",
            "Overworld",
            "minecraft:the_nether",
            "Overworld (the_nether)",
            100,
        ),
        MapConfig::default_for(
            "overworld_the_end",
            "Overworld",
            "minecraft:the_end",
            "Overworld (the_end)",
            200,
        ),
    ]
}

impl BlueMapConfig {
    /// Resolves the effective config root, preferring a sibling `../BlueMap/` directory
    /// if it contains `.conf` files and `data_dir` does not.
    pub fn resolve_root(data_dir: &Path) -> PathBuf {
        if data_dir.join("webserver.conf").is_file() || data_dir.join("core.conf").is_file() {
            return data_dir.to_path_buf();
        }
        if let Some(parent) = data_dir.parent() {
            let sibling = parent.join("BlueMap");
            if sibling.join("webserver.conf").is_file() || sibling.join("core.conf").is_file() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Loads all BlueMap `*.conf` files from `data_dir` (or sibling `../BlueMap/`).
    /// Falls back cleanly to defaults for any missing file or unparseable value.
    pub fn load_from_dir(data_dir: &Path) -> Self {
        let root = Self::resolve_root(data_dir);
        let mut cfg = Self::default();

        if let Ok(text) = fs::read_to_string(root.join("core.conf")) {
            cfg.core = parse_core_conf(&text);
        }
        if let Ok(text) = fs::read_to_string(root.join("plugin.conf")) {
            cfg.plugin = parse_plugin_conf(&text);
        }
        if let Ok(text) = fs::read_to_string(root.join("webapp.conf")) {
            cfg.webapp = parse_webapp_conf(&text);
        }
        if let Ok(text) = fs::read_to_string(root.join("webserver.conf")) {
            cfg.webserver = parse_webserver_conf(&text);
        }
        if let Ok(text) = fs::read_to_string(root.join("storages").join("sql.conf")) {
            cfg.storage = parse_storage_conf(&text);
        } else if let Ok(text) = fs::read_to_string(root.join("storage.conf")) {
            cfg.storage = parse_storage_conf(&text);
        }

        let maps_dir = root.join("maps");
        if maps_dir.is_dir() {
            let mut loaded = Vec::new();
            match fs::read_dir(&maps_dir) {
                Ok(entries) => {
                    for entry in entries.flatten() {
                        let path = entry.path();
                        if path.extension().and_then(|e| e.to_str()) != Some("conf") {
                            continue;
                        }
                        let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
                            continue;
                        };
                        match fs::read_to_string(&path) {
                            Ok(text) => loaded.push(parse_map_conf(id, &text)),
                            Err(err) => cfg
                                .warnings
                                .push(format!("failed reading {}: {err}", path.display())),
                        }
                    }
                }
                Err(err) => cfg
                    .warnings
                    .push(format!("failed listing {}: {err}", maps_dir.display())),
            }
            if !loaded.is_empty() {
                loaded.sort_by(|a, b| a.sorting.cmp(&b.sorting).then_with(|| a.id.cmp(&b.id)));
                cfg.maps = loaded;
            }
        }

        cfg
    }

    /// Writes minimal default `.conf` files into `dir` if none exist yet.
    pub fn ensure_default_files(dir: &Path) -> std::io::Result<()> {
        if dir.join("webserver.conf").is_file() {
            return Ok(());
        }
        fs::create_dir_all(dir.join("maps"))?;
        let webserver = "\
# BlueMap Webserver Config (Soulshale native port)
enabled: true
webroot: \"bluemap/web\"
ip: \"127.0.0.1\"
port: 8100
# bind: \"127.0.0.1:0\" # use \"auto\" or \"0\" for ephemeral port
";
        let core = "\
# BlueMap Core Config (Soulshale native port — zero Mojang asset download required)
accept-download: false
data: \"bluemap\"
render-thread-count: 1
scan-for-mod-resources: false
metrics: false
client-jar-path: \"\"
meshes-db-filename: \"bluemap_meshes.db\"
max-db-mb: 512
mesh-ttl-days: 0
hires-render-radius: 4
hires-distance: 160
enable-3d-meshes: true
fast-leaves: true
";
        let plugin = "\
# BlueMap Plugin Config (Soulshale native port)
live-player-markers: true
hidden-game-modes: [
  \"spectator\"
]
hide-vanished: true
hide-invisible: true
hide-sneaking: false
hide-different-world: false
hide-player-uuids: false
round-player-coords: false
hide-gamemode: false
skin-download: false
player-render-limit: -1
full-update-interval: 1440
";
        let storage = "\
# BlueMap SQLite Tile Storage (Soulshale native port — compact DEFLATE + hash dedup + bounded cap)
storage-type: sql
connection-url: \"jdbc:sqlite:bluemap_tiles.db\"
compression: deflate
max-ram-tiles: 2048
max-db-tiles-per-map: 50000
tile-ttl-days: 0
skip-empty-chunks: true
prune-interval-secs: 1800
initial-render-radius: 6
";
        fs::create_dir_all(dir.join("storages"))?;
        fs::write(dir.join("storages").join("sql.conf"), storage)?;
        let webapp = "\
# BlueMap Webapp Config (Soulshale native port)
enabled: true
webroot: \"bluemap/web\"
title: \"Soulshale BlueMap\"
default-to-flat-view: false
min-zoom-distance: 5
max-zoom-distance: 100000
resolution-default: 1
use-cookies: true
";
        fs::write(dir.join("webserver.conf"), webserver)?;
        fs::write(dir.join("core.conf"), core)?;
        fs::write(dir.join("plugin.conf"), plugin)?;
        fs::write(dir.join("webapp.conf"), webapp)?;
        Ok(())
    }

    /// Returns a map config by id (case-insensitive).
    pub fn find_map(&self, id: &str) -> Option<&MapConfig> {
        self.maps.iter().find(|m| m.id.eq_ignore_ascii_case(id))
    }

    /// Resolves the best map id for a Minecraft world/folder name.
    pub fn map_id_for_world(&self, world: &str) -> String {
        let lower = world.to_ascii_lowercase();
        if let Some(m) = self.maps.iter().find(|m| m.id.eq_ignore_ascii_case(&lower)) {
            return m.id.clone();
        }
        if lower.contains("nether")
            && let Some(m) = self
                .maps
                .iter()
                .find(|m| m.dimension.eq_ignore_ascii_case("minecraft:the_nether"))
        {
            return m.id.clone();
        }
        if lower.contains("end")
            && let Some(m) = self
                .maps
                .iter()
                .find(|m| m.dimension.eq_ignore_ascii_case("minecraft:the_end"))
        {
            return m.id.clone();
        }
        if let Some(m) = self
            .maps
            .iter()
            .find(|m| m.world.eq_ignore_ascii_case(world) && m.dimension == "minecraft:overworld")
        {
            return m.id.clone();
        }
        self.maps
            .first()
            .map_or_else(|| world.to_owned(), |m| m.id.clone())
    }
}

/// Lightweight parsed HOCON key-value map.
#[derive(Debug, Clone, Default)]
pub struct HoconMap {
    values: BTreeMap<String, HoconValue>,
}

/// Minimal HOCON value representation.
#[derive(Debug, Clone, PartialEq)]
pub enum HoconValue {
    Scalar(String),
    List(Vec<String>),
    Object(BTreeMap<String, String>),
}

impl HoconMap {
    /// Parses a BlueMap-style HOCON file supporting `#` / `//` comments, `key: value` and
    /// `key = value`, quoted strings, inline `{ ... }` objects, and `[ ... ]` lists.
    pub fn parse(input: &str) -> Self {
        let mut values = BTreeMap::new();
        let cleaned = strip_comments(input);
        let chars: Vec<char> = cleaned.chars().collect();
        let mut i = 0;

        while i < chars.len() {
            skip_ws_and_commas(&chars, &mut i);
            if i >= chars.len() {
                break;
            }
            if chars[i] == '}' {
                i += 1;
                continue;
            }

            let key = read_key(&chars, &mut i);
            skip_ws(&chars, &mut i);
            if key.is_empty() {
                // Skip unknown token to end of line to guarantee forward progress.
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            if i < chars.len() && (chars[i] == ':' || chars[i] == '=') {
                i += 1;
            } else {
                // Nested block without colon e.g. `log { ... }`
                if i < chars.len() && chars[i] == '{' {
                    let obj = read_flat_object(&chars, &mut i);
                    values.insert(key, HoconValue::Object(obj));
                    continue;
                }
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            skip_ws(&chars, &mut i);
            if i >= chars.len() {
                break;
            }

            let val = match chars[i] {
                '[' => HoconValue::List(read_list(&chars, &mut i)),
                '{' => HoconValue::Object(read_flat_object(&chars, &mut i)),
                '"' => HoconValue::Scalar(read_quoted(&chars, &mut i)),
                _ => HoconValue::Scalar(read_bare_value(&chars, &mut i)),
            };
            values.insert(key, val);
        }

        Self { values }
    }

    pub fn get_str(&self, key: &str) -> Option<&str> {
        match self.values.get(key)? {
            HoconValue::Scalar(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn get_bool(&self, key: &str) -> Option<bool> {
        let s = self.get_str(key)?.trim();
        if s.eq_ignore_ascii_case("true") || s.eq_ignore_ascii_case("yes") || s.eq_ignore_ascii_case("on") {
            Some(true)
        } else if s.eq_ignore_ascii_case("false") || s.eq_ignore_ascii_case("no") || s.eq_ignore_ascii_case("off") {
            Some(false)
        } else {
            None
        }
    }

    pub fn get_i32(&self, key: &str) -> Option<i32> {
        self.get_str(key)?.trim().parse::<i32>().ok()
    }

    pub fn get_u16(&self, key: &str) -> Option<u16> {
        let s = self.get_str(key)?.trim();
        if s.eq_ignore_ascii_case("auto") {
            return Some(0);
        }
        s.parse::<u16>().ok()
    }

    pub fn get_f64(&self, key: &str) -> Option<f64> {
        self.get_str(key)?.trim().parse::<f64>().ok()
    }

    pub fn get_list(&self, key: &str) -> Option<&[String]> {
        match self.values.get(key)? {
            HoconValue::List(list) => Some(list.as_slice()),
            _ => None,
        }
    }

    pub fn get_object(&self, key: &str) -> Option<&BTreeMap<String, String>> {
        match self.values.get(key)? {
            HoconValue::Object(obj) => Some(obj),
            _ => None,
        }
    }
}

/// Parses `core.conf`.
pub fn parse_core_conf(input: &str) -> CoreConfig {
    let map = HoconMap::parse(input);
    let mut cfg = CoreConfig::default();
    if let Some(v) = map.get_bool("accept-download") {
        cfg.accept_download = v;
    }
    if let Some(v) = map.get_str("data") {
        cfg.data_dir = v.to_owned();
    }
    if let Some(v) = map.get_i32("render-thread-count") {
        cfg.render_thread_count = v;
    }
    if let Some(v) = map.get_bool("scan-for-mod-resources") {
        cfg.scan_for_mod_resources = v;
    }
    if let Some(v) = map.get_bool("metrics") {
        cfg.metrics = v;
    }
    if let Some(v) = map.get_str("client-jar-path") {
        cfg.client_jar_path = v.to_owned();
    }
    if let Some(v) = map.get_str("meshes-db-filename") {
        let base = v.rsplit(['/', '\\']).next().unwrap_or(v).trim();
        let clean: String = base
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            .collect();
        if !clean.is_empty() && !clean.contains("..") && clean.ends_with(".db") {
            cfg.meshes_db_filename = clean;
        }
    }
    if let Some(v) = map.get_i32("max-db-mb") {
        cfg.max_db_mb = v.max(0) as u64;
    }
    if let Some(v) = map.get_i32("mesh-ttl-days") {
        cfg.mesh_ttl_days = v.max(0) as u32;
    }
    if let Some(v) = map.get_i32("hires-render-radius") {
        cfg.hires_render_radius = v.clamp(0, 12);
    }
    if let Some(v) = map.get_f64("hires-distance") {
        cfg.hires_distance = v.clamp(32.0, 1024.0);
    }
    if let Some(v) = map.get_bool("enable-3d-meshes") {
        cfg.enable_3d_meshes = v;
    }
    if let Some(v) = map.get_bool("fast-leaves") {
        cfg.fast_leaves = v;
    }
    cfg
}

/// Parses `plugin.conf`.
pub fn parse_plugin_conf(input: &str) -> PluginConfig {
    let map = HoconMap::parse(input);
    let mut cfg = PluginConfig::default();
    if let Some(v) = map.get_bool("live-player-markers") {
        cfg.live_player_markers = v;
    }
    if let Some(list) = map.get_list("hidden-game-modes") {
        cfg.hidden_game_modes = list.iter().map(|s| s.to_ascii_lowercase()).collect();
    }
    if let Some(v) = map.get_bool("hide-vanished") {
        cfg.hide_vanished = v;
    }
    if let Some(v) = map.get_bool("hide-invisible") {
        cfg.hide_invisible = v;
    }
    if let Some(v) = map.get_bool("hide-sneaking") {
        cfg.hide_sneaking = v;
    }
    if let Some(v) = map.get_bool("hide-different-world") {
        cfg.hide_different_world = v;
    }
    if let Some(v) = map.get_i32("hide-below-sky-light") {
        cfg.hide_below_sky_light = v;
    }
    if let Some(v) = map.get_i32("hide-below-block-light") {
        cfg.hide_below_block_light = v;
    }
    if let Some(v) = map.get_i32("player-render-limit") {
        cfg.player_render_limit = v;
    }
    if let Some(v) = map.get_i32("full-update-interval") {
        cfg.full_update_interval = v;
    }
    if let Some(v) = map.get_bool("skin-download") {
        cfg.skin_download = v;
    }
    if let Some(v) = map.get_bool("hide-player-uuids") {
        cfg.hide_player_uuids = v;
    }
    if let Some(v) = map.get_bool("round-player-coords") {
        cfg.round_player_coords = v;
    }
    if let Some(v) = map.get_bool("hide-gamemode") {
        cfg.hide_gamemode = v;
    }
    if let Some(v) = map.get_str("marker-write-token") {
        cfg.marker_write_token = v.to_owned();
    }
    cfg
}

/// Parses `storages/sql.conf` (or `storage.conf`).
pub fn parse_storage_conf(input: &str) -> StorageConfig {
    let map = HoconMap::parse(input);
    let mut cfg = StorageConfig::default();
    if let Some(v) = map.get_str("storage-type") {
        cfg.storage_type = v.to_ascii_lowercase();
    }
    if let Some(v) = map.get_str("connection-url") {
        // Extract safe basename from `jdbc:sqlite:<path>` without allowing path traversal.
        let raw = v.strip_prefix("jdbc:sqlite:").unwrap_or(v);
        let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw).trim();
        let clean: String = base
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            .collect();
        if !clean.is_empty() && !clean.contains("..") && clean.ends_with(".db") {
            cfg.db_filename = clean;
        }
    }
    if let Some(v) = map.get_str("compression") {
        cfg.compression = v.to_ascii_lowercase();
    }
    if let Some(v) = map.get_i32("max-ram-tiles") {
        cfg.max_ram_tiles = v.clamp(64, 65_536) as usize;
    }
    if let Some(v) = map.get_i32("max-db-tiles-per-map") {
        cfg.max_db_tiles_per_map = v.max(0) as usize;
    }
    if let Some(v) = map.get_i32("tile-ttl-days") {
        cfg.tile_ttl_days = v.max(0) as u32;
    }
    if let Some(v) = map.get_bool("skip-empty-chunks") {
        cfg.skip_empty_chunks = v;
    }
    if let Some(v) = map.get_i32("prune-interval-secs") {
        cfg.prune_interval_secs = v.clamp(60, 86_400) as u64;
    }
    if let Some(v) = map.get_i32("initial-render-radius") {
        cfg.initial_render_radius = v.clamp(0, 12);
    }
    cfg
}

/// Parses `webapp.conf`.
pub fn parse_webapp_conf(input: &str) -> WebappConfig {
    let map = HoconMap::parse(input);
    let mut cfg = WebappConfig::default();
    if let Some(v) = map.get_bool("enabled") {
        cfg.enabled = v;
    }
    if let Some(v) = map.get_str("webroot") {
        cfg.webroot = v.to_owned();
    }
    if let Some(v) = map.get_str("title") {
        cfg.title = v.to_owned();
    }
    if let Some(v) = map.get_bool("default-to-flat-view") {
        cfg.default_to_flat_view = v;
    }
    if let Some(v) = map.get_str("start-location") {
        cfg.start_location = Some(v.to_owned());
    }
    if let Some(v) = map.get_f64("min-zoom-distance") {
        cfg.min_zoom_distance = v;
    }
    if let Some(v) = map.get_f64("max-zoom-distance") {
        cfg.max_zoom_distance = v;
    }
    if let Some(v) = map.get_f64("resolution-default") {
        cfg.resolution_default = v;
    }
    if let Some(v) = map.get_bool("use-cookies") {
        cfg.use_cookies = v;
    }
    cfg
}

/// Parses `webserver.conf`.
pub fn parse_webserver_conf(input: &str) -> WebserverConfig {
    let map = HoconMap::parse(input);
    let mut cfg = WebserverConfig::default();
    if let Some(v) = map.get_bool("enabled") {
        cfg.enabled = v;
    }
    if let Some(v) = map.get_str("webroot") {
        cfg.webroot = v.to_owned();
    }
    if let Some(v) = map.get_str("ip") {
        cfg.ip = v.to_owned();
    }
    if let Some(v) = map.get_u16("port") {
        cfg.port = v;
    }
    if let Some(v) = map.get_str("bind") {
        cfg.bind = Some(v.to_owned());
    }
    cfg
}

/// Parses a `maps/<id>.conf` file.
pub fn parse_map_conf(id: &str, input: &str) -> MapConfig {
    let map = HoconMap::parse(input);
    let world = map.get_str("world").unwrap_or("Overworld").to_owned();
    let dimension = map
        .get_str("dimension")
        .unwrap_or("minecraft:overworld")
        .to_owned();
    let name = map.get_str("name").unwrap_or(id).to_owned();
    let sorting = map.get_i32("sorting").unwrap_or(0);
    let mut cfg = MapConfig::default_for(id, &world, &dimension, &name, sorting);

    if let Some(obj) = map.get_object("start-pos") {
        let x = obj.get("x").and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
        let z = obj.get("z").and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
        cfg.start_pos = [x, z];
    }
    if let Some(v) = map.get_str("sky-color") {
        cfg.sky_color = v.to_owned();
    }
    if let Some(v) = map.get_str("void-color") {
        cfg.void_color = v.to_owned();
    }
    if let Some(v) = map.get_f64("sky-light") {
        cfg.sky_light = v;
    }
    if let Some(v) = map.get_f64("ambient-light") {
        cfg.ambient_light = v;
    }
    if let Some(v) = map.get_i32("remove-caves-below-y") {
        cfg.remove_caves_below_y = v;
    }
    if let Some(v) = map.get_bool("render-ceiling") {
        cfg.render_ceiling = v;
        if v {
            cfg.max_render_y = None;
        } else if cfg.max_render_y.is_none() {
            cfg.max_render_y = Some(118);
        }
    }
    if let Some(v) = map.get_i32("max-y") {
        cfg.max_render_y = Some(v);
    }
    if let Some(v) = map.get_bool("enable-perspective-view") {
        cfg.enable_perspective_view = v;
    }
    if let Some(v) = map.get_bool("enable-flat-view") {
        cfg.enable_flat_view = v;
    }
    if let Some(v) = map.get_bool("enable-free-flight-view") {
        cfg.enable_free_flight_view = v;
    }
    if let Some(v) = map.get_bool("enable-hires") {
        cfg.enable_hires = v;
    }
    if let Some(v) = map.get_str("storage") {
        cfg.storage = v.to_owned();
    }
    cfg
}

/// Strips `#` and `//` line comments outside of double-quoted strings.
fn strip_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for line in input.lines() {
        let mut in_quotes = false;
        let mut escaped = false;
        let mut prev_slash = false;
        let mut cut = line.len();
        for (idx, ch) in line.char_indices() {
            if escaped {
                escaped = false;
                prev_slash = false;
                continue;
            }
            if in_quotes {
                if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    in_quotes = false;
                }
                continue;
            }
            if ch == '"' {
                in_quotes = true;
                prev_slash = false;
            } else if ch == '#' {
                cut = idx;
                break;
            } else if ch == '/' && prev_slash {
                cut = idx - 1;
                break;
            } else {
                prev_slash = ch == '/';
            }
        }
        out.push_str(&line[..cut]);
        out.push('\n');
    }
    out
}

fn skip_ws(chars: &[char], i: &mut usize) {
    while *i < chars.len() && (chars[*i].is_ascii_whitespace()) {
        *i += 1;
    }
}

fn skip_ws_and_commas(chars: &[char], i: &mut usize) {
    while *i < chars.len() && (chars[*i].is_ascii_whitespace() || chars[*i] == ',' || chars[*i] == ';') {
        *i += 1;
    }
}

fn read_key(chars: &[char], i: &mut usize) -> String {
    let mut key = String::new();
    if *i < chars.len() && chars[*i] == '"' {
        return read_quoted(chars, i);
    }
    while *i < chars.len() {
        let ch = chars[*i];
        if ch.is_ascii_whitespace() || ch == ':' || ch == '=' || ch == '{' || ch == '}' {
            break;
        }
        key.push(ch);
        *i += 1;
    }
    key
}

fn read_quoted(chars: &[char], i: &mut usize) -> String {
    let mut out = String::new();
    if *i < chars.len() && chars[*i] == '"' {
        *i += 1;
    }
    while *i < chars.len() {
        let ch = chars[*i];
        *i += 1;
        if ch == '\\' && *i < chars.len() {
            let esc = chars[*i];
            *i += 1;
            match esc {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => out.push(other),
            }
        } else if ch == '"' {
            break;
        } else {
            out.push(ch);
        }
    }
    out
}

fn read_bare_value(chars: &[char], i: &mut usize) -> String {
    let mut out = String::new();
    while *i < chars.len() {
        let ch = chars[*i];
        if ch == '\n' || ch == '\r' || ch == ',' || ch == '}' || ch == ']' {
            break;
        }
        out.push(ch);
        *i += 1;
    }
    out.trim().to_owned()
}

fn read_list(chars: &[char], i: &mut usize) -> Vec<String> {
    let mut items = Vec::new();
    let mut depth = 0usize;
    if *i < chars.len() && chars[*i] == '[' {
        *i += 1;
    }
    while *i < chars.len() {
        skip_ws_and_commas(chars, i);
        if *i >= chars.len() {
            break;
        }
        let ch = chars[*i];
        if ch == ']' {
            *i += 1;
            break;
        }
        if ch == '{' {
            // Skip nested object elements cleanly (e.g. render-mask entries).
            depth += 1;
            *i += 1;
            while *i < chars.len() && depth > 0 {
                match chars[*i] {
                    '{' => depth += 1,
                    '}' => depth -= 1,
                    '"' => {
                        let _ = read_quoted(chars, i);
                        continue;
                    }
                    _ => {}
                }
                *i += 1;
            }
            continue;
        }
        if ch == '"' {
            items.push(read_quoted(chars, i));
        } else {
            let val = read_bare_value(chars, i);
            if !val.is_empty() {
                items.push(val);
            }
        }
    }
    items
}

fn read_flat_object(chars: &[char], i: &mut usize) -> BTreeMap<String, String> {
    let mut obj = BTreeMap::new();
    if *i < chars.len() && chars[*i] == '{' {
        *i += 1;
    }
    while *i < chars.len() {
        skip_ws_and_commas(chars, i);
        if *i >= chars.len() {
            break;
        }
        if chars[*i] == '}' {
            *i += 1;
            break;
        }
        let key = read_key(chars, i);
        skip_ws(chars, i);
        if key.is_empty() {
            *i += 1;
            continue;
        }
        if *i < chars.len() && (chars[*i] == ':' || chars[*i] == '=') {
            *i += 1;
        }
        skip_ws(chars, i);
        if *i >= chars.len() {
            break;
        }
        let val = match chars[*i] {
            '"' => read_quoted(chars, i),
            '{' => {
                let nested = read_flat_object(chars, i);
                format!("{nested:?}")
            }
            '[' => {
                let list = read_list(chars, i);
                list.join(",")
            }
            _ => read_bare_value(chars, i),
        };
        obj.insert(key, val);
    }
    obj
}
