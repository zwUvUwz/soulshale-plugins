//! Exact BetterRTP SQLite WAL database storage (`data/database.db`).
//!
//! Preserves 100% table and column compatibility with BetterRTP 3.6.13:
//! - `Players (uuid varchar(32) PRIMARY KEY, count long, last_rtp_date long)`
//! - `ChunkData (id integer PRIMARY KEY AUTOINCREMENT, world varchar(32), x long, z long, biome string, max_y integer)`
//! - `Queue (id integer PRIMARY KEY AUTOINCREMENT, x long, z long, world varchar(32), generated long)`
//! - Per-world cooldown tables: `<world> (uuid varchar(32) PRIMARY KEY, date long)`

use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::Local;
use parking_lot::Mutex;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use uuid::Uuid;

use crate::error::WildRtpError;

/// Current UTC epoch timestamp in milliseconds.
pub fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// Player RTP statistics row from the `Players` table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayerStats {
    /// Player UUID.
    pub uuid: Uuid,
    /// Total completed RTP count.
    pub count: i64,
    /// Last RTP timestamp in epoch milliseconds.
    pub last_rtp_date_ms: i64,
}

/// Pre-warmed safe location row from the `Queue` table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueuedLocation {
    /// Auto-increment row ID.
    pub id: i64,
    /// World name.
    pub world: String,
    /// Block X coordinate.
    pub x: i32,
    /// Block Z coordinate.
    pub z: i32,
    /// Generation timestamp in epoch milliseconds.
    pub generated_ms: i64,
}

/// Cached chunk metadata row from the `ChunkData` table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkRecord {
    /// Auto-increment row ID.
    pub id: i64,
    /// World name.
    pub world: String,
    /// Chunk or block X coordinate.
    pub x: i64,
    /// Chunk or block Z coordinate.
    pub z: i64,
    /// Biome identifier string.
    pub biome: String,
    /// Cached safe max Y value.
    pub max_y: i32,
}

/// Evaluated cooldown state for a player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CooldownStatus {
    /// Player may RTP immediately.
    Ready,
    /// Player must wait `remaining_secs` seconds.
    CoolingDown(i64),
    /// Player reached `LockAfter` and is permanently locked.
    Locked,
}

/// Thread-safe SQLite WAL storage handle for BetterRTP's `data/database.db`.
#[derive(Debug)]
pub struct RtpStorage {
    path: PathBuf,
    conn: Mutex<Connection>,
}

impl RtpStorage {
    /// Opens or creates `data/database.db` in WAL mode and ensures core BetterRTP tables exist.
    pub fn open(path: &Path) -> Result<Self, WildRtpError> {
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
        ensure_core_schema(&conn)?;
        Ok(Self {
            path: path.to_path_buf(),
            conn: Mutex::new(conn),
        })
    }

    /// Opens an existing BetterRTP SQLite database strictly read-only (ideal for inspection & tests).
    pub fn open_readonly(path: &Path) -> Result<Self, WildRtpError> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        Ok(Self {
            path: path.to_path_buf(),
            conn: Mutex::new(conn),
        })
    }

    /// Returns the filesystem path of the opened SQLite database.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Lists all non-internal SQLite table names in the database.
    pub fn list_tables(&self) -> Result<Vec<String>, WildRtpError> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Ensures the per-world cooldown table `<world> (uuid varchar(32) PRIMARY KEY, date long)` exists.
    pub fn ensure_world_table(&self, world: &str) -> Result<(), WildRtpError> {
        let table = sanitize_world_table_name(world)?;
        let conn = self.conn.lock();
        let sql = format!(
            "CREATE TABLE IF NOT EXISTS `{table}` (`uuid` varchar(32) PRIMARY KEY, `date` long)"
        );
        conn.execute(&sql, [])?;
        Ok(())
    }

    /// Fetches player RTP stats (`count`, `last_rtp_date`) supporting both hyphenated and simple UUID formats.
    pub fn get_player_stats(&self, uuid: Uuid) -> Result<Option<PlayerStats>, WildRtpError> {
        let conn = self.conn.lock();
        let hyphen = uuid.hyphenated().to_string();
        let simple = uuid.simple().to_string();
        let row = conn
            .query_row(
                "SELECT `count`, `last_rtp_date` FROM `Players` WHERE `uuid` = ?1 OR `uuid` = ?2 LIMIT 1",
                params![hyphen, simple],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()?;
        Ok(row.map(|(count, last_rtp_date_ms)| PlayerStats {
            uuid,
            count,
            last_rtp_date_ms,
        }))
    }

    /// Returns total completed RTP count for `uuid` (0 if not yet recorded).
    pub fn get_player_rtp_count(&self, uuid: Uuid) -> Result<i64, WildRtpError> {
        Ok(self.get_player_stats(uuid)?.map_or(0, |s| s.count))
    }

    /// Fetches the last RTP timestamp (epoch ms) from the per-world table `<world>`, if present.
    pub fn get_world_last_rtp_ms(&self, uuid: Uuid, world: &str) -> Result<Option<i64>, WildRtpError> {
        let table = sanitize_world_table_name(world)?;
        let conn = self.conn.lock();
        if !table_exists(&conn, &table)? {
            return Ok(None);
        }
        let hyphen = uuid.hyphenated().to_string();
        let simple = uuid.simple().to_string();
        let sql = format!(
            "SELECT `date` FROM `{table}` WHERE `uuid` = ?1 OR `uuid` = ?2 LIMIT 1"
        );
        let date = conn
            .query_row(&sql, params![hyphen, simple], |r| r.get::<_, i64>(0))
            .optional()?;
        Ok(date)
    }

    /// Evaluates a player's cooldown status against `cooldown_secs`, `per_world`, and `lock_after`.
    #[allow(clippy::too_many_arguments)]
    pub fn check_cooldown(
        &self,
        uuid: Uuid,
        world: &str,
        cooldown_enabled: bool,
        cooldown_secs: i64,
        per_world: bool,
        lock_after: i64,
        now_ms: i64,
    ) -> Result<CooldownStatus, WildRtpError> {
        let stats = self.get_player_stats(uuid)?;
        if lock_after > 0 && stats.as_ref().is_some_and(|s| s.count >= lock_after) {
            return Ok(CooldownStatus::Locked);
        }
        if !cooldown_enabled || cooldown_secs <= 0 {
            return Ok(CooldownStatus::Ready);
        }
        let last_ms = if per_world {
            self.get_world_last_rtp_ms(uuid, world)?
        } else {
            stats.map(|s| s.last_rtp_date_ms)
        };
        let Some(last_ms) = last_ms else {
            return Ok(CooldownStatus::Ready);
        };
        let cooldown_ms = cooldown_secs.saturating_mul(1000);
        let expires_ms = last_ms.saturating_add(cooldown_ms);
        if now_ms >= expires_ms {
            Ok(CooldownStatus::Ready)
        } else {
            let remaining_ms = expires_ms.saturating_sub(now_ms);
            let remaining_secs = (remaining_ms + 999) / 1000;
            Ok(CooldownStatus::CoolingDown(remaining_secs.max(1)))
        }
    }

    /// Atomically increments `Players.count`, updates `Players.last_rtp_date`, and upserts `<world>(uuid, date)`.
    /// Returns the new total RTP count for the player.
    pub fn record_player_rtp(
        &self,
        uuid: Uuid,
        world: &str,
        now_ms: i64,
    ) -> Result<i64, WildRtpError> {
        let table = sanitize_world_table_name(world)?;
        let hyphen = uuid.hyphenated().to_string();
        let simple = uuid.simple().to_string();
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;

        let existing: Option<(String, i64)> = tx
            .query_row(
                "SELECT `uuid`, `count` FROM `Players` WHERE `uuid` = ?1 OR `uuid` = ?2 LIMIT 1",
                params![hyphen, simple],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()?;

        let new_count = match existing {
            Some((key, old_count)) => {
                let next = old_count.saturating_add(1);
                tx.execute(
                    "UPDATE `Players` SET `count` = ?1, `last_rtp_date` = ?2 WHERE `uuid` = ?3",
                    params![next, now_ms, key],
                )?;
                next
            }
            None => {
                tx.execute(
                    "INSERT INTO `Players` (`uuid`, `count`, `last_rtp_date`) VALUES (?1, 1, ?2)",
                    params![hyphen, now_ms],
                )?;
                1
            }
        };

        let create_world_sql = format!(
            "CREATE TABLE IF NOT EXISTS `{table}` (`uuid` varchar(32) PRIMARY KEY, `date` long)"
        );
        tx.execute(&create_world_sql, [])?;
        let upsert_world_sql = format!(
            "INSERT INTO `{table}` (`uuid`, `date`) VALUES (?1, ?2)
             ON CONFLICT(`uuid`) DO UPDATE SET `date` = excluded.`date`"
        );
        tx.execute(&upsert_world_sql, params![hyphen, now_ms])?;

        tx.commit()?;
        Ok(new_count)
    }

    /// Enqueues a pre-validated safe `(x, z)` location for `world` in `Queue`.
    pub fn enqueue_location(
        &self,
        world: &str,
        x: i32,
        z: i32,
        generated_ms: i64,
    ) -> Result<i64, WildRtpError> {
        self.enqueue_location_with_biome(world, x, z, "", generated_ms)
    }

    /// Enqueues a pre-validated safe `(x, z)` location with optional normalized biome tag.
    pub fn enqueue_location_with_biome(
        &self,
        world: &str,
        x: i32,
        z: i32,
        biome: &str,
        generated_ms: i64,
    ) -> Result<i64, WildRtpError> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO `Queue` (`x`, `z`, `world`, `generated`, `biome`) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![i64::from(x), i64::from(z), world, generated_ms, biome],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Atomically pops the oldest queued location for `world` from `Queue`.
    pub fn pop_queued_location(&self, world: &str) -> Result<Option<QueuedLocation>, WildRtpError> {
        self.pop_queued_location_for_biomes(world, &[])
    }

    /// Atomically pops the oldest queued location for `world` matching `allowed_biomes` (empty = any).
    pub fn pop_queued_location_for_biomes(
        &self,
        world: &str,
        allowed_biomes: &[String],
    ) -> Result<Option<QueuedLocation>, WildRtpError> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let row = if allowed_biomes.is_empty() {
            tx.query_row(
                "SELECT `id`, `x`, `z`, `world`, `generated` FROM `Queue` WHERE `world` = ?1 ORDER BY `id` ASC LIMIT 1",
                params![world],
                |r| {
                    Ok(QueuedLocation {
                        id: r.get(0)?,
                        x: r.get::<_, i64>(1)? as i32,
                        z: r.get::<_, i64>(2)? as i32,
                        world: r.get(3)?,
                        generated_ms: r.get(4)?,
                    })
                },
            )
            .optional()?
        } else {
            let mut stmt = tx.prepare(
                "SELECT `id`, `x`, `z`, `world`, `generated`, COALESCE(`biome`, '') FROM `Queue` WHERE `world` = ?1 ORDER BY `id` ASC LIMIT 128",
            )?;
            let mut found = None;
            let iter = stmt.query_map(params![world], |r| {
                Ok((
                    QueuedLocation {
                        id: r.get(0)?,
                        x: r.get::<_, i64>(1)? as i32,
                        z: r.get::<_, i64>(2)? as i32,
                        world: r.get(3)?,
                        generated_ms: r.get(4)?,
                    },
                    r.get::<_, String>(5)?,
                ))
            })?;
            for item in iter {
                let (q, b) = item?;
                if !b.is_empty() && crate::sampler::biome_matches(&b, allowed_biomes) {
                    found = Some(q);
                    break;
                }
            }
            found
        };
        if let Some(ref item) = row {
            tx.execute("DELETE FROM `Queue` WHERE `id` = ?1", params![item.id])?;
        }
        tx.commit()?;
        Ok(row)
    }

    /// Reads up to `limit` queued locations without removing them (works on read-only DBs).
    pub fn peek_queue(&self, world: Option<&str>, limit: usize) -> Result<Vec<QueuedLocation>, WildRtpError> {
        let conn = self.conn.lock();
        let limit_i64 = i64::try_from(limit).unwrap_or(100);
        let mut out = Vec::new();
        if let Some(w) = world {
            let mut stmt = conn.prepare(
                "SELECT `id`, `x`, `z`, `world`, `generated` FROM `Queue` WHERE `world` = ?1 ORDER BY `id` ASC LIMIT ?2",
            )?;
            let iter = stmt.query_map(params![w, limit_i64], |r| {
                Ok(QueuedLocation {
                    id: r.get(0)?,
                    x: r.get::<_, i64>(1)? as i32,
                    z: r.get::<_, i64>(2)? as i32,
                    world: r.get(3)?,
                    generated_ms: r.get(4)?,
                })
            })?;
            for item in iter {
                out.push(item?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT `id`, `x`, `z`, `world`, `generated` FROM `Queue` ORDER BY `id` ASC LIMIT ?1",
            )?;
            let iter = stmt.query_map(params![limit_i64], |r| {
                Ok(QueuedLocation {
                    id: r.get(0)?,
                    x: r.get::<_, i64>(1)? as i32,
                    z: r.get::<_, i64>(2)? as i32,
                    world: r.get(3)?,
                    generated_ms: r.get(4)?,
                })
            })?;
            for item in iter {
                out.push(item?);
            }
        }
        Ok(out)
    }

    /// Returns the number of queued locations for `world` (or across all worlds when `None`).
    pub fn queue_count(&self, world: Option<&str>) -> Result<i64, WildRtpError> {
        let conn = self.conn.lock();
        let count = if let Some(w) = world {
            conn.query_row(
                "SELECT COUNT(*) FROM `Queue` WHERE `world` = ?1",
                params![w],
                |r| r.get::<_, i64>(0),
            )?
        } else {
            conn.query_row("SELECT COUNT(*) FROM `Queue`", [], |r| r.get::<_, i64>(0))?
        };
        Ok(count)
    }

    /// Inserts a chunk metadata cache entry into `ChunkData`.
    pub fn save_chunk_data(
        &self,
        world: &str,
        x: i64,
        z: i64,
        biome: &str,
        max_y: i32,
    ) -> Result<i64, WildRtpError> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO `ChunkData` (`world`, `x`, `z`, `biome`, `max_y`) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![world, x, z, biome, max_y],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Looks up cached chunk metadata for `(world, x, z)`.
    pub fn find_chunk_data(
        &self,
        world: &str,
        x: i64,
        z: i64,
    ) -> Result<Option<ChunkRecord>, WildRtpError> {
        let conn = self.conn.lock();
        let row = conn
            .query_row(
                "SELECT `id`, `world`, `x`, `z`, `biome`, `max_y` FROM `ChunkData` WHERE `world` = ?1 AND `x` = ?2 AND `z` = ?3 ORDER BY `id` DESC LIMIT 1",
                params![world, x, z],
                |r| {
                    Ok(ChunkRecord {
                        id: r.get(0)?,
                        world: r.get(1)?,
                        x: r.get(2)?,
                        z: r.get(3)?,
                        biome: r.get(4)?,
                        max_y: r.get(5)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }
}

fn ensure_core_schema(conn: &Connection) -> Result<(), WildRtpError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS `Players` (
             `uuid` varchar(32) PRIMARY KEY,
             `count` long,
             `last_rtp_date` long
         );
         CREATE TABLE IF NOT EXISTS `ChunkData` (
             `id` integer PRIMARY KEY AUTOINCREMENT,
             `world` varchar(32),
             `x` long,
             `z` long,
             `biome` string,
             `max_y` integer
         );
         CREATE TABLE IF NOT EXISTS `Queue` (
             `id` integer PRIMARY KEY AUTOINCREMENT,
             `x` long,
             `z` long,
             `world` varchar(32),
             `generated` long,
             `biome` varchar(64) DEFAULT ''
         );",
    )?;
    // Backwards-compatible migration for existing BetterRTP `database.db` files.
    let _ = conn.execute("ALTER TABLE `Queue` ADD COLUMN `biome` varchar(64) DEFAULT ''", []);
    Ok(())
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool, WildRtpError> {
    let found: Option<String> = conn
        .query_row(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name = ?1 LIMIT 1",
            params![name],
            |r| r.get(0),
        )
        .optional()?;
    Ok(found.is_some())
}

/// Validates a Minecraft world name before interpolating it into a SQLite table identifier.
pub fn sanitize_world_table_name(world: &str) -> Result<String, WildRtpError> {
    let trimmed = world.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err(WildRtpError::InvalidWorldName(world.to_owned()));
    }
    if trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        Ok(trimmed.to_owned())
    } else {
        Err(WildRtpError::InvalidWorldName(world.to_owned()))
    }
}

/// Appends a formatted line to BetterRTP's `log.txt` when file logging is enabled.
pub fn append_rtp_log(betterrtp_dir: &Path, java_format: &str, message: &str) {
    let strftime_fmt = java_format
        .replace("yyyy", "%Y")
        .replace("MM", "%m")
        .replace("dd", "%d")
        .replace("HH", "%H")
        .replace("mm", "%M")
        .replace("ss", "%S");
    let ts = Local::now().format(&strftime_fmt).to_string();
    let log_path = betterrtp_dir.join("log.txt");
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_path) {
        let _ = writeln!(f, "[{ts}] {message}");
    }
}
