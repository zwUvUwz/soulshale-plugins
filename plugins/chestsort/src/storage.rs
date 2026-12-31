//! SQLite WAL persistence for per-player ChestSort preferences.

use std::fs;
use std::path::Path;

use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};

use crate::config::{ChestSortConfig, GuiToggleKind};

/// Persisted settings for a single player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayerSettings {
    /// Automatic sorting enabled for containers.
    pub sorting_enabled: bool,
    /// Automatic sorting enabled for player inventory.
    pub inv_sorting_enabled: bool,
    /// Middle-click hotkey enabled.
    pub middle_click: bool,
    /// Shift-click hotkey enabled.
    pub shift_click: bool,
    /// Double-click hotkey enabled.
    pub double_click: bool,
    /// Shift-right-click hotkey enabled.
    pub shift_right_click: bool,
    /// Left-click outside (fill chest) enabled.
    pub left_click: bool,
    /// Right-click outside (empty chest) enabled.
    pub right_click: bool,
    /// Left-click container block from outside enabled.
    pub outside: bool,
}

impl PlayerSettings {
    /// Builds default settings from [`ChestSortConfig`].
    #[must_use]
    pub fn from_defaults(cfg: &ChestSortConfig) -> Self {
        Self {
            sorting_enabled: cfg.sorting_enabled_by_default,
            inv_sorting_enabled: cfg.inv_sorting_enabled_by_default,
            middle_click: cfg.hotkeys.middle_click,
            shift_click: cfg.hotkeys.shift_click,
            double_click: cfg.hotkeys.double_click,
            shift_right_click: cfg.hotkeys.shift_right_click,
            left_click: cfg.hotkeys.left_click,
            right_click: cfg.hotkeys.right_click,
            outside: cfg.hotkeys.outside,
        }
    }

    /// Reads the boolean state of a [`GuiToggleKind`].
    #[must_use]
    pub const fn get_toggle(&self, kind: GuiToggleKind) -> bool {
        match kind {
            GuiToggleKind::AutoSorting => self.sorting_enabled,
            GuiToggleKind::AutoInvSorting => self.inv_sorting_enabled,
            GuiToggleKind::ShiftClick => self.shift_click,
            GuiToggleKind::MiddleClick => self.middle_click,
            GuiToggleKind::DoubleClick => self.double_click,
            GuiToggleKind::ShiftRightClick => self.shift_right_click,
            GuiToggleKind::Outside => self.outside,
            GuiToggleKind::LeftClick => self.left_click,
            GuiToggleKind::RightClick => self.right_click,
        }
    }

    /// Flips a [`GuiToggleKind`] and returns the new value.
    pub fn flip_toggle(&mut self, kind: GuiToggleKind) -> bool {
        let next = !self.get_toggle(kind);
        self.set_toggle(kind, next);
        next
    }

    /// Sets a [`GuiToggleKind`] explicitly.
    pub fn set_toggle(&mut self, kind: GuiToggleKind, val: bool) {
        match kind {
            GuiToggleKind::AutoSorting => self.sorting_enabled = val,
            GuiToggleKind::AutoInvSorting => self.inv_sorting_enabled = val,
            GuiToggleKind::ShiftClick => self.shift_click = val,
            GuiToggleKind::MiddleClick => self.middle_click = val,
            GuiToggleKind::DoubleClick => self.double_click = val,
            GuiToggleKind::ShiftRightClick => self.shift_right_click = val,
            GuiToggleKind::Outside => self.outside = val,
            GuiToggleKind::LeftClick => self.left_click = val,
            GuiToggleKind::RightClick => self.right_click = val,
        }
    }
}

/// Thread-safe SQLite WAL database storing player preferences.
#[derive(Debug)]
pub struct ChestSortDb {
    conn: Mutex<Connection>,
}

impl ChestSortDb {
    /// Opens (or creates) `chestsort.db` inside `data_dir` with WAL mode enabled.
    pub fn open(data_dir: &Path) -> rusqlite::Result<Self> {
        if let Err(err) = fs::create_dir_all(data_dir) {
            soulshale_plugin::warn!("chestsort: failed to create dir {}: {err}", data_dir.display());
        }
        let db_path = data_dir.join("chestsort.db");
        let conn = Connection::open(db_path)?;
        Self::init(conn)
    }

    /// Opens an in-memory database (for tests).
    pub fn open_in_memory() -> rusqlite::Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> rusqlite::Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS player_settings (
                 uuid TEXT PRIMARY KEY,
                 sorting_enabled INTEGER NOT NULL,
                 inv_sorting_enabled INTEGER NOT NULL,
                 middle_click INTEGER NOT NULL,
                 shift_click INTEGER NOT NULL,
                 double_click INTEGER NOT NULL,
                 shift_right_click INTEGER NOT NULL,
                 left_click INTEGER NOT NULL,
                 right_click INTEGER NOT NULL,
                 outside INTEGER NOT NULL
             );",
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Loads persisted settings for `uuid_hex`, if any.
    pub fn get(&self, uuid_hex: &str) -> rusqlite::Result<Option<PlayerSettings>> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT sorting_enabled, inv_sorting_enabled, middle_click, shift_click,
                    double_click, shift_right_click, left_click, right_click, outside
             FROM player_settings WHERE uuid = ?1",
            params![uuid_hex],
            |row| {
                Ok(PlayerSettings {
                    sorting_enabled: row.get::<_, i64>(0)? != 0,
                    inv_sorting_enabled: row.get::<_, i64>(1)? != 0,
                    middle_click: row.get::<_, i64>(2)? != 0,
                    shift_click: row.get::<_, i64>(3)? != 0,
                    double_click: row.get::<_, i64>(4)? != 0,
                    shift_right_click: row.get::<_, i64>(5)? != 0,
                    left_click: row.get::<_, i64>(6)? != 0,
                    right_click: row.get::<_, i64>(7)? != 0,
                    outside: row.get::<_, i64>(8)? != 0,
                })
            },
        )
        .optional()
    }

    /// Inserts or updates settings for `uuid_hex`.
    pub fn upsert(&self, uuid_hex: &str, s: &PlayerSettings) -> rusqlite::Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO player_settings (
                 uuid, sorting_enabled, inv_sorting_enabled, middle_click, shift_click,
                 double_click, shift_right_click, left_click, right_click, outside
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(uuid) DO UPDATE SET
                 sorting_enabled = excluded.sorting_enabled,
                 inv_sorting_enabled = excluded.inv_sorting_enabled,
                 middle_click = excluded.middle_click,
                 shift_click = excluded.shift_click,
                 double_click = excluded.double_click,
                 shift_right_click = excluded.shift_right_click,
                 left_click = excluded.left_click,
                 right_click = excluded.right_click,
                 outside = excluded.outside",
            params![
                uuid_hex,
                i64::from(s.sorting_enabled),
                i64::from(s.inv_sorting_enabled),
                i64::from(s.middle_click),
                i64::from(s.shift_click),
                i64::from(s.double_click),
                i64::from(s.shift_right_click),
                i64::from(s.left_click),
                i64::from(s.right_click),
                i64::from(s.outside),
            ],
        )?;
        Ok(())
    }

    /// Deletes all saved player settings (`/sort resetplayersettings`).
    pub fn clear_all(&self) -> rusqlite::Result<usize> {
        let conn = self.conn.lock();
        conn.execute("DELETE FROM player_settings", [])
    }

    /// Returns total number of persisted player rows.
    pub fn count(&self) -> rusqlite::Result<usize> {
        let conn = self.conn.lock();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM player_settings", [], |r| r.get(0))?;
        Ok(n.max(0) as usize)
    }
}
