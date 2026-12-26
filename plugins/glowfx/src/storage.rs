//! SQLite WAL persistence (`glowfx.db`) for per-player active glow state across relogs.

use std::fmt;
use std::fs;
use std::path::Path;

use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};
use soulshale_plugin::abi::Uuid;

use crate::color::{GlowColor, GlowMode, SpeedModifier};

/// Thread-safe SQLite WAL store for persistent player glow preferences.
pub struct GlowStore {
    conn: Mutex<Connection>,
}

impl fmt::Debug for GlowStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GlowStore").finish_non_exhaustive()
    }
}

/// Stored row returned by [`GlowStore`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoredGlow {
    /// Active glow mode.
    pub mode: GlowMode,
    /// Optional speed modifier for animated modes.
    pub speed: SpeedModifier,
}

impl GlowStore {
    /// Opens or creates a SQLite WAL database at `db_path`.
    pub fn open(db_path: &Path) -> Result<Self, rusqlite::Error> {
        if let Some(parent) = db_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let conn = Connection::open(db_path)?;
        configure_and_migrate(&conn, true)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Opens an in-memory SQLite database (useful as a fallback or for unit tests).
    pub fn open_in_memory() -> Result<Self, rusqlite::Error> {
        let conn = Connection::open_in_memory()?;
        configure_and_migrate(&conn, false)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Reads the active journal mode (returns `"wal"` for file-backed stores).
    pub fn journal_mode(&self) -> Result<String, rusqlite::Error> {
        let conn = self.conn.lock();
        conn.query_row("PRAGMA journal_mode;", [], |row| row.get::<_, String>(0))
    }

    /// Retrieves a player's persisted glow state, if any.
    pub fn get(&self, player: Uuid) -> Result<Option<StoredGlow>, rusqlite::Error> {
        let key = uuid_to_dashed(player);
        let conn = self.conn.lock();
        let row: Option<(String, String, i64, i64, String)> = conn
            .query_row(
                "SELECT mode, color, flashing, rainbow, speed FROM player_glow WHERE uuid = ?1",
                params![key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        Ok(row.and_then(|(mode_s, color_s, flashing, rainbow, speed_s)| {
            let mode = decode_row(&mode_s, &color_s, flashing != 0, rainbow != 0)?;
            if !mode.is_active() {
                return None;
            }
            let speed = SpeedModifier::parse(&speed_s).unwrap_or_default();
            Some(StoredGlow { mode, speed })
        }))
    }

    /// Persists a player's glow state. Passing [`GlowMode::None`] deletes the row cleanly.
    pub fn set(
        &self,
        player: Uuid,
        mode: GlowMode,
        speed: SpeedModifier,
    ) -> Result<(), rusqlite::Error> {
        let key = uuid_to_dashed(player);
        let conn = self.conn.lock();
        if !mode.is_active() {
            conn.execute("DELETE FROM player_glow WHERE uuid = ?1", params![key])?;
            return Ok(());
        }
        let (mode_str, color_str, flashing, rainbow) = encode_row(mode);
        let speed_str = match speed {
            SpeedModifier::Normal => "normal",
            SpeedModifier::Slow => "slow",
            SpeedModifier::Fast => "fast",
        };
        conn.execute(
            "INSERT INTO player_glow (uuid, mode, color, flashing, rainbow, speed, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, strftime('%s', 'now'))
             ON CONFLICT(uuid) DO UPDATE SET
               mode = excluded.mode,
               color = excluded.color,
               flashing = excluded.flashing,
               rainbow = excluded.rainbow,
               speed = excluded.speed,
               updated_at = excluded.updated_at",
            params![
                key,
                mode_str,
                color_str,
                i64::from(flashing),
                i64::from(rainbow),
                speed_str
            ],
        )?;
        Ok(())
    }

    /// Removes a player's persisted glow state.
    pub fn delete(&self, player: Uuid) -> Result<bool, rusqlite::Error> {
        let key = uuid_to_dashed(player);
        let conn = self.conn.lock();
        let n = conn.execute("DELETE FROM player_glow WHERE uuid = ?1", params![key])?;
        Ok(n > 0)
    }

    /// Loads every persisted glow entry.
    pub fn load_all(&self) -> Result<Vec<(Uuid, StoredGlow)>, rusqlite::Error> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT uuid, mode, color, flashing, rainbow, speed FROM player_glow",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, String>(5)?,
            ))
        })?;
        let mut out = Vec::new();
        for item in rows {
            let (uuid_s, mode_s, color_s, flashing, rainbow, speed_s) = item?;
            if let Some(u) = parse_uuid(&uuid_s)
                && let Some(mode) = decode_row(&mode_s, &color_s, flashing != 0, rainbow != 0)
                && mode.is_active()
            {
                let speed = SpeedModifier::parse(&speed_s).unwrap_or_default();
                out.push((u, StoredGlow { mode, speed }));
            }
        }
        Ok(out)
    }

    /// Counts rows currently persisted in `player_glow`.
    pub fn count(&self) -> Result<usize, rusqlite::Error> {
        let conn = self.conn.lock();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM player_glow", [], |r| r.get(0))?;
        Ok(usize::try_from(n).unwrap_or(0))
    }
}

fn configure_and_migrate(conn: &Connection, enable_wal: bool) -> Result<(), rusqlite::Error> {
    if enable_wal {
        conn.pragma_update(None, "journal_mode", "WAL")?;
    }
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "busy_timeout", 5000)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS player_glow (
            uuid TEXT PRIMARY KEY NOT NULL,
            mode TEXT NOT NULL,
            color TEXT NOT NULL DEFAULT '',
            flashing INTEGER NOT NULL DEFAULT 0,
            rainbow INTEGER NOT NULL DEFAULT 0,
            speed TEXT NOT NULL DEFAULT 'normal',
            updated_at INTEGER NOT NULL DEFAULT (strftime('%s', 'now'))
        );",
    )?;
    Ok(())
}

fn encode_row(mode: GlowMode) -> (&'static str, &'static str, bool, bool) {
    match mode {
        GlowMode::None => ("none", "", false, false),
        GlowMode::Static(c) => ("static", c.canonical_name(), false, false),
        GlowMode::Rainbow => ("rainbow", "", false, true),
        GlowMode::Flashing(c) => ("flashing", c.canonical_name(), true, false),
        GlowMode::FlashingRainbow => ("flashing_rainbow", "", true, true),
    }
}

fn decode_row(mode_s: &str, color_s: &str, flashing: bool, rainbow: bool) -> Option<GlowMode> {
    if rainbow && flashing {
        return Some(GlowMode::FlashingRainbow);
    }
    if rainbow || mode_s.eq_ignore_ascii_case("rainbow") {
        return Some(GlowMode::Rainbow);
    }
    if flashing || mode_s.eq_ignore_ascii_case("flashing") {
        let c = GlowColor::parse(color_s).unwrap_or(GlowColor::White);
        return Some(GlowMode::Flashing(c));
    }
    if mode_s.eq_ignore_ascii_case("flashing_rainbow") {
        return Some(GlowMode::FlashingRainbow);
    }
    if mode_s.eq_ignore_ascii_case("static") {
        return GlowColor::parse(color_s).map(GlowMode::Static);
    }
    GlowMode::parse_spec(mode_s).map(|(m, _)| m)
}

/// Formats a Soulshale ABI [`Uuid`] as a standard hyphenated UUID string.
#[must_use]
pub fn uuid_to_dashed(u: Uuid) -> String {
    uuid::Uuid::from_u128(u.to_u128()).hyphenated().to_string()
}

/// Parses a hyphenated or simple UUID string into a Soulshale ABI [`Uuid`].
#[must_use]
pub fn parse_uuid(s: &str) -> Option<Uuid> {
    let parsed = uuid::Uuid::parse_str(s.trim()).ok()?;
    let val = parsed.as_u128();
    Some(Uuid {
        hi: (val >> 64) as u64,
        lo: val as u64,
    })
}
