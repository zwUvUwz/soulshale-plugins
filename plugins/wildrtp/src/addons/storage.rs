//! SQLite storage with exact 1:1 BetterRTPAddons `BRTP_Data` table parity for
//! `data/addon_logger.db` and `data/addon_portals.db`, plus optional `log.txt` logging.

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use chrono::Local;
use parking_lot::Mutex;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid as StdUuid;

use crate::addons::config::java_date_format_to_chrono;
use crate::addons::error::{AddonsError, AddonsResult};

/// Exact BetterRTPAddons `addon_logger.db` table DDL.
pub const LOGGER_TABLE_DDL: &str = "CREATE TABLE IF NOT EXISTS BRTP_Data (\
    `log_id` integer PRIMARY KEY AUTOINCREMENT,\
    `uuid` varchar(255),\
    `name` varchar(255),\
    `location_from` longtext,\
    `location_to` longtext\
)";

/// Exact BetterRTPAddons `addon_portals.db` table DDL.
pub const PORTALS_TABLE_DDL: &str = "CREATE TABLE IF NOT EXISTS BRTP_Data (\
    `name` varchar(255) PRIMARY KEY,\
    `location_1` longtext,\
    `location_2` longtext,\
    `world` text\
)";

/// Serializable world location stored in BetterRTPAddons SQLite `LONGTEXT` columns.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredLocation {
    /// World name / folder (e.g. `world`, `world_nether`).
    pub world: String,
    /// X coordinate.
    pub x: f64,
    /// Y coordinate.
    pub y: f64,
    /// Z coordinate.
    pub z: f64,
    /// Yaw in degrees.
    pub yaw: f32,
    /// Pitch in degrees.
    pub pitch: f32,
}

impl StoredLocation {
    /// Constructs a new [`StoredLocation`].
    pub fn new(
        world: impl Into<String>,
        x: f64,
        y: f64,
        z: f64,
        yaw: f32,
        pitch: f32,
    ) -> Self {
        Self {
            world: world.into(),
            x,
            y,
            z,
            yaw,
            pitch,
        }
    }

    /// Constructs a block-aligned location (`yaw = 0`, `pitch = 0`).
    pub fn block(world: impl Into<String>, x: i64, y: i64, z: i64) -> Self {
        Self::new(world, x as f64, y as f64, z as f64, 0.0, 0.0)
    }

    /// Returns the floored block coordinates `(bx, by, bz)`.
    pub fn block_coords(&self) -> (i64, i64, i64) {
        (
            self.x.floor() as i64,
            self.y.floor() as i64,
            self.z.floor() as i64,
        )
    }

    /// Serializes to compact CSV (`world,x,y,z` or `world,x,y,z,yaw,pitch`) compatible with
    /// BetterRTPAddons SQLite text columns.
    pub fn encode(&self) -> String {
        if self.yaw == 0.0 && self.pitch == 0.0 {
            format!("{},{:.2},{:.2},{:.2}", self.world, self.x, self.y, self.z)
        } else {
            format!(
                "{},{:.2},{:.2},{:.2},{:.2},{:.2}",
                self.world, self.x, self.y, self.z, self.yaw, self.pitch
            )
        }
    }

    /// Serializes as integer block CSV (`world,bx,by,bz`) for portal corners.
    pub fn encode_block(&self) -> String {
        let (bx, by, bz) = self.block_coords();
        format!("{},{bx},{by},{bz}", self.world)
    }

    /// Human-readable short display string (`world (x, y, z)`).
    pub fn display_short(&self) -> String {
        let (bx, by, bz) = self.block_coords();
        format!("{} ({bx}, {by}, {bz})", self.world)
    }

    /// Parses a location from CSV (`world,x,y,z[,yaw,pitch]`), JSON, or Bukkit key-value
    /// (`x: 1, y: 2, z: 3, world: world`) strings.
    pub fn parse(raw: &str) -> AddonsResult<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(AddonsError::InvalidLocation("empty location string".to_owned()));
        }

        // 1. JSON format (e.g. `{"world":"world","x":1,"y":64,"z":-2}`)
        if trimmed.starts_with('{')
            && let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed)
        {
            let world = val
                .get("world")
                .and_then(|v| v.as_str())
                .unwrap_or("world")
                .to_owned();
            let x = val.get("x").and_then(|v| v.as_f64());
            let y = val.get("y").and_then(|v| v.as_f64());
            let z = val.get("z").and_then(|v| v.as_f64());
            if let (Some(x), Some(y), Some(z)) = (x, y, z) {
                let yaw = val.get("yaw").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                let pitch = val.get("pitch").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                return Ok(Self::new(world, x, y, z, yaw, pitch));
            }
        }

        // 2. Key-value format (e.g. `x: 10, y: 64, z: -20, world: world` or `world=world,x=10,...`)
        if trimmed.contains(':') || trimmed.contains('=') {
            let mut world = None;
            let mut x = None;
            let mut y = None;
            let mut z = None;
            let mut yaw = 0.0_f32;
            let mut pitch = 0.0_f32;
            for part in trimmed.split([',', ';']) {
                let kv = part.split_once(':').or_else(|| part.split_once('='));
                if let Some((k, v)) = kv {
                    let key = k.trim().to_ascii_lowercase();
                    let val = v.trim();
                    match key.as_str() {
                        "world" => world = Some(val.to_owned()),
                        "x" => x = val.parse::<f64>().ok(),
                        "y" => y = val.parse::<f64>().ok(),
                        "z" => z = val.parse::<f64>().ok(),
                        "yaw" => {
                            if let Ok(v) = val.parse::<f32>() {
                                yaw = v;
                            }
                        }
                        "pitch" => {
                            if let Ok(v) = val.parse::<f32>() {
                                pitch = v;
                            }
                        }
                        _ => {}
                    }
                }
            }
            if let (Some(world), Some(x), Some(y), Some(z)) = (world, x, y, z) {
                return Ok(Self::new(world, x, y, z, yaw, pitch));
            }
        }

        // 3. Comma-separated `world,x,y,z[,yaw,pitch]` (or `x,y,z,world`)
        let parts: Vec<&str> = trimmed.split(',').map(str::trim).collect();
        if parts.len() >= 4 {
            if let (Ok(x), Ok(y), Ok(z)) = (
                parts[1].parse::<f64>(),
                parts[2].parse::<f64>(),
                parts[3].parse::<f64>(),
            ) {
                let yaw = parts
                    .get(4)
                    .and_then(|s| s.parse::<f32>().ok())
                    .unwrap_or(0.0);
                let pitch = parts
                    .get(5)
                    .and_then(|s| s.parse::<f32>().ok())
                    .unwrap_or(0.0);
                return Ok(Self::new(parts[0], x, y, z, yaw, pitch));
            }
            if let (Ok(x), Ok(y), Ok(z)) = (
                parts[0].parse::<f64>(),
                parts[1].parse::<f64>(),
                parts[2].parse::<f64>(),
            ) {
                return Ok(Self::new(parts[3], x, y, z, 0.0, 0.0));
            }
        }

        Err(AddonsError::InvalidLocation(trimmed.to_owned()))
    }
}

impl fmt::Display for StoredLocation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.display_short())
    }
}

/// One row from `addon_logger.db`'s `BRTP_Data` table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RtpLogEntry {
    /// Auto-incrementing primary key (`log_id`).
    pub log_id: i64,
    /// Player UUID string (`uuid`).
    pub uuid: String,
    /// Player username (`name`).
    pub name: String,
    /// Serialized origin location (`location_from`).
    pub location_from: String,
    /// Serialized destination location (`location_to`).
    pub location_to: String,
}

/// Thread-safe SQLite store for `data/addon_logger.db` (`BRTP_Data`).
pub struct LoggerStorage {
    path: PathBuf,
    conn: Mutex<Connection>,
}

impl fmt::Debug for LoggerStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoggerStorage")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl LoggerStorage {
    /// Opens or creates `addon_logger.db` preserving the exact `BRTP_Data` schema.
    pub fn open(path: &Path) -> AddonsResult<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;",
        )?;
        conn.execute(LOGGER_TABLE_DDL, [])?;
        Ok(Self {
            path: path.to_path_buf(),
            conn: Mutex::new(conn),
        })
    }

    /// Opens an in-memory logger database (useful for tests or degraded fallback).
    pub fn open_in_memory() -> AddonsResult<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute(LOGGER_TABLE_DDL, [])?;
        Ok(Self {
            path: PathBuf::from(":memory:"),
            conn: Mutex::new(conn),
        })
    }

    /// Returns the database path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Inserts an RTP event row into `BRTP_Data` and returns the generated `log_id`.
    pub fn insert_rtp(
        &self,
        uuid: StdUuid,
        name: &str,
        from: &StoredLocation,
        to: &StoredLocation,
    ) -> AddonsResult<i64> {
        let conn = self.conn.lock();
        let uuid_str = uuid.hyphenated().to_string();
        let from_str = from.encode();
        let to_str = to.encode();
        conn.execute(
            "INSERT INTO BRTP_Data (uuid, name, location_from, location_to) VALUES (?1, ?2, ?3, ?4)",
            params![uuid_str, name, from_str, to_str],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Queries the most recent RTP log entries, optionally filtered by player name or UUID
    /// (case-insensitive exact match).
    pub fn recent_logs(
        &self,
        player_filter: Option<&str>,
        limit: usize,
    ) -> AddonsResult<Vec<RtpLogEntry>> {
        let limit_i64 = i64::try_from(limit.clamp(1, 200)).unwrap_or(10);
        let conn = self.conn.lock();
        let mut rows_out = Vec::new();
        if let Some(filter) = player_filter.map(str::trim).filter(|s| !s.is_empty()) {
            let mut stmt = conn.prepare(
                "SELECT log_id, COALESCE(uuid, ''), COALESCE(name, ''), \
                        COALESCE(location_from, ''), COALESCE(location_to, '') \
                 FROM BRTP_Data \
                 WHERE LOWER(name) = LOWER(?1) OR LOWER(uuid) = LOWER(?1) \
                 ORDER BY log_id DESC LIMIT ?2",
            )?;
            let iter = stmt.query_map(params![filter, limit_i64], |row| {
                Ok(RtpLogEntry {
                    log_id: row.get(0)?,
                    uuid: row.get(1)?,
                    name: row.get(2)?,
                    location_from: row.get(3)?,
                    location_to: row.get(4)?,
                })
            })?;
            for item in iter {
                rows_out.push(item?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT log_id, COALESCE(uuid, ''), COALESCE(name, ''), \
                        COALESCE(location_from, ''), COALESCE(location_to, '') \
                 FROM BRTP_Data \
                 ORDER BY log_id DESC LIMIT ?1",
            )?;
            let iter = stmt.query_map(params![limit_i64], |row| {
                Ok(RtpLogEntry {
                    log_id: row.get(0)?,
                    uuid: row.get(1)?,
                    name: row.get(2)?,
                    location_from: row.get(3)?,
                    location_to: row.get(4)?,
                })
            })?;
            for item in iter {
                rows_out.push(item?);
            }
        }
        Ok(rows_out)
    }

    /// Returns total number of rows in `BRTP_Data`.
    pub fn count(&self) -> AddonsResult<u64> {
        let conn = self.conn.lock();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM BRTP_Data", [], |row| row.get(0))?;
        Ok(u64::try_from(n).unwrap_or(0))
    }
}

/// Appends a formatted line to `BetterRTPAddons/log.txt` using the configured date format.
pub fn append_text_log(log_file: &Path, date_format: &str, message: &str) -> AddonsResult<()> {
    if let Some(parent) = log_file.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let chrono_fmt = java_date_format_to_chrono(date_format);
    let ts = Local::now().format(&chrono_fmt);
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_file)?;
    writeln!(file, "{ts} [WildRtpAddons]: {message}")?;
    Ok(())
}

/// One row from `addon_portals.db`'s `BRTP_Data` table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortalRow {
    /// Unique portal name (`name`).
    pub name: String,
    /// Serialized corner 1 (`location_1`).
    pub location_1: String,
    /// Serialized corner 2 (`location_2`).
    pub location_2: String,
    /// Optional target RTP world (`world`; empty = player's current world).
    pub world: String,
}

/// Thread-safe SQLite store for `data/addon_portals.db` (`BRTP_Data`).
pub struct PortalsStorage {
    path: PathBuf,
    conn: Mutex<Connection>,
}

impl fmt::Debug for PortalsStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PortalsStorage")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl PortalsStorage {
    /// Opens or creates `addon_portals.db` preserving the exact `BRTP_Data` schema.
    pub fn open(path: &Path) -> AddonsResult<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;",
        )?;
        conn.execute(PORTALS_TABLE_DDL, [])?;
        Ok(Self {
            path: path.to_path_buf(),
            conn: Mutex::new(conn),
        })
    }

    /// Opens an in-memory portals database (useful for tests or degraded fallback).
    pub fn open_in_memory() -> AddonsResult<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute(PORTALS_TABLE_DDL, [])?;
        Ok(Self {
            path: PathBuf::from(":memory:"),
            conn: Mutex::new(conn),
        })
    }

    /// Returns the database path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Loads every portal row from `BRTP_Data`.
    pub fn load_all(&self) -> AddonsResult<Vec<PortalRow>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT name, COALESCE(location_1, ''), COALESCE(location_2, ''), COALESCE(world, '') \
             FROM BRTP_Data ORDER BY name ASC",
        )?;
        let iter = stmt.query_map([], |row| {
            Ok(PortalRow {
                name: row.get(0)?,
                location_1: row.get(1)?,
                location_2: row.get(2)?,
                world: row.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for item in iter {
            out.push(item?);
        }
        Ok(out)
    }

    /// Inserts a portal row; returns `Err(PortalAlreadyExists)` if `name` is already present.
    pub fn insert(&self, row: &PortalRow) -> AddonsResult<()> {
        let conn = self.conn.lock();
        let exists: i64 = conn.query_row(
            "SELECT COUNT(*) FROM BRTP_Data WHERE LOWER(name) = LOWER(?1)",
            params![row.name],
            |r| r.get(0),
        )?;
        if exists > 0 {
            return Err(AddonsError::PortalAlreadyExists(row.name.clone()));
        }
        conn.execute(
            "INSERT INTO BRTP_Data (name, location_1, location_2, world) VALUES (?1, ?2, ?3, ?4)",
            params![row.name, row.location_1, row.location_2, row.world],
        )?;
        Ok(())
    }

    /// Removes a portal by name (case-insensitive); returns `true` if a row was deleted.
    pub fn remove(&self, name: &str) -> AddonsResult<bool> {
        let conn = self.conn.lock();
        let affected = conn.execute(
            "DELETE FROM BRTP_Data WHERE LOWER(name) = LOWER(?1)",
            params![name],
        )?;
        Ok(affected > 0)
    }

    /// Returns total number of portals in `BRTP_Data`.
    pub fn count(&self) -> AddonsResult<u64> {
        let conn = self.conn.lock();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM BRTP_Data", [], |row| row.get(0))?;
        Ok(u64::try_from(n).unwrap_or(0))
    }
}
