//! SQLite WAL persistence matching the exact `PvPManager` schema:
//! - `pmr_users`
//! - `pmr_version`
//! - `pmr_worlds`

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use parking_lot::Mutex;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use soulshale_plugin::abi::Uuid;

/// Exact DDL for `pmr_users` (matches `PvPManager-4.1.71.jar`).
pub const DDL_PMR_USERS: &str = "CREATE TABLE IF NOT EXISTS pmr_users (
    uuid CHAR(36) NOT NULL PRIMARY KEY,
    name VARCHAR(16),
    displayname VARCHAR(255),
    kills INT UNSIGNED DEFAULT 0,
    deaths INT UNSIGNED DEFAULT 0,
    pvpstatus BOOLEAN DEFAULT 1,
    toggletime BIGINT DEFAULT 0,
    newbie BOOLEAN DEFAULT 0,
    newbie_timeleft BIGINT DEFAULT 0,
    last_seen BIGINT DEFAULT 0,
    pvpgrant_timeleft BIGINT DEFAULT 0
)";

/// Exact DDL for `pmr_version` (matches `PvPManager-4.1.71.jar`).
pub const DDL_PMR_VERSION: &str = "CREATE TABLE IF NOT EXISTS pmr_version (
    version INT NOT NULL PRIMARY KEY,
    checksum VARCHAR(255),
    last_update BIGINT DEFAULT 0,
    status INT DEFAULT 0
)";

/// Exact DDL for `pmr_worlds` (matches `PvPManager-4.1.71.jar`).
pub const DDL_PMR_WORLDS: &str = "CREATE TABLE IF NOT EXISTS pmr_worlds (
    uuid CHAR(36) NOT NULL,
    name VARCHAR(255) NOT NULL PRIMARY KEY,
    pvp BOOLEAN DEFAULT 1,
    forcepvp VARCHAR(16) DEFAULT 'NONE'
)";

/// Per-world `forcepvp` mode stored in `pmr_worlds.forcepvp`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ForcePvp {
    /// Follow per-player `/pvp` toggle.
    #[default]
    None,
    /// Force PvP enabled for everyone in this world.
    On,
    /// Force PvP disabled for everyone in this world.
    Off,
}

impl ForcePvp {
    /// Parses a string (`"ON"`, `"OFF"`, `"NONE"`, case-insensitive).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "ON" | "TRUE" | "FORCE" | "ALLOW" => Some(Self::On),
            "OFF" | "FALSE" | "DENY" => Some(Self::Off),
            "NONE" | "DEFAULT" => Some(Self::None),
            _ => None,
        }
    }

    /// Canonical SQLite representation (`"ON"`, `"OFF"`, `"NONE"`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "NONE",
            Self::On => "ON",
            Self::Off => "OFF",
        }
    }
}

/// Row representation of `pmr_users`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserRow {
    /// Dashed UUID string (`CHAR(36)`).
    pub uuid: String,
    /// Minecraft username (`VARCHAR(16)`).
    pub name: String,
    /// Display name (`VARCHAR(255)`).
    pub displayname: String,
    /// Total PvP kills.
    pub kills: u32,
    /// Total PvP deaths.
    pub deaths: u32,
    /// Player's `/pvp` toggle status (`true` = PvP enabled).
    pub pvpstatus: bool,
    /// Last toggle epoch timestamp in milliseconds.
    pub toggletime: i64,
    /// Whether player currently has newbie protection.
    pub newbie: bool,
    /// Remaining newbie protection time in milliseconds.
    pub newbie_timeleft: i64,
    /// Last seen epoch timestamp in milliseconds.
    pub last_seen: i64,
    /// Remaining `/pvpgrant` protection time in milliseconds.
    pub pvpgrant_timeleft: i64,
}

impl UserRow {
    /// Creates a new default row for a player.
    #[must_use]
    pub fn new_player(
        uuid: Uuid,
        name: &str,
        default_pvp: bool,
        newbie: bool,
        newbie_timeleft_ms: i64,
        now_ms: i64,
    ) -> Self {
        Self {
            uuid: uuid_to_dashed(uuid),
            name: name.to_owned(),
            displayname: name.to_owned(),
            kills: 0,
            deaths: 0,
            pvpstatus: default_pvp,
            toggletime: 0,
            newbie,
            newbie_timeleft: newbie_timeleft_ms.max(0),
            last_seen: now_ms,
            pvpgrant_timeleft: 0,
        }
    }
}

/// Row representation of `pmr_worlds`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldRow {
    /// World UUID string (`CHAR(36)`).
    pub uuid: String,
    /// World name (`VARCHAR(255)` primary key).
    pub name: String,
    /// Whether PvP is enabled in this world.
    pub pvp: bool,
    /// Override mode (`NONE`, `ON`, `OFF`).
    pub forcepvp: ForcePvp,
}

/// Thread-safe SQLite WAL database handle for `pmr_users`, `pmr_version`, `pmr_worlds`.
pub struct PvpStore {
    conn: Mutex<Connection>,
}

impl fmt::Debug for PvpStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PvpStore").finish_non_exhaustive()
    }
}

/// Resolves the database path: sibling `../PvPManager/database.db` if present, else `data_dir/database.db`.
#[must_use]
pub fn resolve_db_path(data_dir: &Path) -> PathBuf {
    if let Some(parent) = data_dir.parent() {
        let sibling = parent.join("PvPManager").join("database.db");
        if sibling.is_file() {
            return sibling;
        }
    }
    data_dir.join("database.db")
}

impl PvpStore {
    /// Opens or creates a SQLite WAL database at `db_path`.
    pub fn open(db_path: &Path) -> Result<Self, rusqlite::Error> {
        if let Some(parent) = db_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let conn = Connection::open(db_path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        ensure_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Opens an existing SQLite database strictly read-only (ideal for tests against live lab DB).
    pub fn open_read_only(db_path: &Path) -> Result<Self, rusqlite::Error> {
        let conn = Connection::open_with_flags(
            db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Opens an in-memory SQLite database with exact `pmr_*` schema.
    pub fn open_in_memory() -> Result<Self, rusqlite::Error> {
        let conn = Connection::open_in_memory()?;
        ensure_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Returns the active SQLite journal mode (`"wal"` for file-backed stores).
    pub fn journal_mode(&self) -> Result<String, rusqlite::Error> {
        let conn = self.conn.lock();
        conn.query_row("PRAGMA journal_mode;", [], |row| row.get::<_, String>(0))
    }

    /// Counts rows in `pmr_users`.
    pub fn count_users(&self) -> Result<u64, rusqlite::Error> {
        let conn = self.conn.lock();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM pmr_users", [], |r| r.get(0))?;
        Ok(u64::try_from(n).unwrap_or(0))
    }

    /// Loads a user row by UUID string.
    pub fn get_user(&self, uuid_str: &str) -> Result<Option<UserRow>, rusqlite::Error> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT uuid, COALESCE(name,''), COALESCE(displayname,''),
                    COALESCE(kills,0), COALESCE(deaths,0),
                    COALESCE(pvpstatus,1), COALESCE(toggletime,0),
                    COALESCE(newbie,0), COALESCE(newbie_timeleft,0),
                    COALESCE(last_seen,0), COALESCE(pvpgrant_timeleft,0)
             FROM pmr_users WHERE uuid = ?1",
            params![uuid_str],
            map_user_row,
        )
        .optional()
    }

    /// Loads a user row by case-insensitive username (most recent `last_seen`).
    pub fn get_user_by_name(&self, name: &str) -> Result<Option<UserRow>, rusqlite::Error> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT uuid, COALESCE(name,''), COALESCE(displayname,''),
                    COALESCE(kills,0), COALESCE(deaths,0),
                    COALESCE(pvpstatus,1), COALESCE(toggletime,0),
                    COALESCE(newbie,0), COALESCE(newbie_timeleft,0),
                    COALESCE(last_seen,0), COALESCE(pvpgrant_timeleft,0)
             FROM pmr_users
             WHERE LOWER(name) = LOWER(?1)
             ORDER BY last_seen DESC
             LIMIT 1",
            params![name],
            map_user_row,
        )
        .optional()
    }

    /// Loads all rows from `pmr_users`.
    pub fn list_users(&self) -> Result<Vec<UserRow>, rusqlite::Error> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT uuid, COALESCE(name,''), COALESCE(displayname,''),
                    COALESCE(kills,0), COALESCE(deaths,0),
                    COALESCE(pvpstatus,1), COALESCE(toggletime,0),
                    COALESCE(newbie,0), COALESCE(newbie_timeleft,0),
                    COALESCE(last_seen,0), COALESCE(pvpgrant_timeleft,0)
             FROM pmr_users",
        )?;
        let rows = stmt
            .query_map([], map_user_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Inserts or updates a row in `pmr_users`.
    pub fn upsert_user(&self, row: &UserRow) -> Result<(), rusqlite::Error> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO pmr_users (
                uuid, name, displayname, kills, deaths, pvpstatus,
                toggletime, newbie, newbie_timeleft, last_seen, pvpgrant_timeleft
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(uuid) DO UPDATE SET
                name = excluded.name,
                displayname = excluded.displayname,
                kills = excluded.kills,
                deaths = excluded.deaths,
                pvpstatus = excluded.pvpstatus,
                toggletime = excluded.toggletime,
                newbie = excluded.newbie,
                newbie_timeleft = excluded.newbie_timeleft,
                last_seen = excluded.last_seen,
                pvpgrant_timeleft = excluded.pvpgrant_timeleft",
            params![
                row.uuid,
                row.name,
                row.displayname,
                row.kills,
                row.deaths,
                i64::from(row.pvpstatus),
                row.toggletime,
                i64::from(row.newbie),
                row.newbie_timeleft,
                row.last_seen,
                row.pvpgrant_timeleft,
            ],
        )?;
        Ok(())
    }

    /// Deletes inactive users with `last_seen < cutoff_ms` and zero kills/deaths.
    pub fn cleanup_inactive(&self, cutoff_ms: i64) -> Result<usize, rusqlite::Error> {
        let conn = self.conn.lock();
        conn.execute(
            "DELETE FROM pmr_users WHERE last_seen > 0 AND last_seen < ?1 AND kills = 0 AND deaths = 0",
            params![cutoff_ms],
        )
    }

    /// Loads all rows from `pmr_worlds`.
    pub fn list_worlds(&self) -> Result<Vec<WorldRow>, rusqlite::Error> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT uuid, name, COALESCE(pvp,1), COALESCE(forcepvp,'NONE') FROM pmr_worlds",
        )?;
        let rows = stmt
            .query_map([], |r| {
                let fp_raw: String = r.get(3)?;
                Ok(WorldRow {
                    uuid: r.get(0)?,
                    name: r.get(1)?,
                    pvp: r.get::<_, i64>(2)? != 0,
                    forcepvp: ForcePvp::parse(&fp_raw).unwrap_or(ForcePvp::None),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Inserts or updates a row in `pmr_worlds`.
    pub fn upsert_world(&self, row: &WorldRow) -> Result<(), rusqlite::Error> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO pmr_worlds (uuid, name, pvp, forcepvp)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(name) DO UPDATE SET
                uuid = excluded.uuid,
                pvp = excluded.pvp,
                forcepvp = excluded.forcepvp",
            params![row.uuid, row.name, i64::from(row.pvp), row.forcepvp.as_str()],
        )?;
        Ok(())
    }

    /// Reads the latest version row from `pmr_version`, if present.
    pub fn schema_version(&self) -> Result<Option<i64>, rusqlite::Error> {
        let conn = self.conn.lock();
        conn.query_row("SELECT MAX(version) FROM pmr_version", [], |r| r.get(0))
            .optional()
            .map(Option::flatten)
    }
}

fn ensure_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(DDL_PMR_USERS)?;
    conn.execute_batch(DDL_PMR_VERSION)?;
    conn.execute_batch(DDL_PMR_WORLDS)?;
    Ok(())
}

fn map_user_row(r: &rusqlite::Row<'_>) -> Result<UserRow, rusqlite::Error> {
    let kills_i64: i64 = r.get(3)?;
    let deaths_i64: i64 = r.get(4)?;
    Ok(UserRow {
        uuid: r.get(0)?,
        name: r.get(1)?,
        displayname: r.get(2)?,
        kills: u32::try_from(kills_i64.max(0)).unwrap_or(u32::MAX),
        deaths: u32::try_from(deaths_i64.max(0)).unwrap_or(u32::MAX),
        pvpstatus: r.get::<_, i64>(5)? != 0,
        toggletime: r.get(6)?,
        newbie: r.get::<_, i64>(7)? != 0,
        newbie_timeleft: r.get(8)?,
        last_seen: r.get(9)?,
        pvpgrant_timeleft: r.get(10)?,
    })
}

/// Formats a Soulshale `Uuid` as a canonical lowercase dashed UUID string (`CHAR(36)`).
#[must_use]
pub fn uuid_to_dashed(u: Uuid) -> String {
    let hi = u.hi;
    let lo = u.lo;
    format!(
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        (hi >> 32) as u32,
        ((hi >> 16) & 0xffff) as u16,
        (hi & 0xffff) as u16,
        (lo >> 48) as u16,
        lo & 0x0000_ffff_ffff_ffff
    )
}

/// Parses a dashed (or compact 32-hex) UUID string into a Soulshale `Uuid`.
#[must_use]
pub fn parse_uuid(s: &str) -> Option<Uuid> {
    let hex: String = s.chars().filter(|c| *c != '-').collect();
    if hex.len() != 32 {
        return None;
    }
    let hi = u64::from_str_radix(&hex[0..16], 16).ok()?;
    let lo = u64::from_str_radix(&hex[16..32], 16).ok()?;
    Some(Uuid { hi, lo })
}
