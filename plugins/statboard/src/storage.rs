//! Exact 5-table SQLite WAL storage engine matching `PlayerStats.jar` 1:1.

use std::path::{Path, PathBuf};
use std::time::Duration;

use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use crate::error::StatError;
use crate::model::{
    BlockAction, ItemAction, PlayerStatistics, PlayerStatisticsSnapshot, TopEntry,
};

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS player_totals (
    uuid TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    walk_distance REAL NOT NULL DEFAULT 0,
    sprint_distance REAL NOT NULL DEFAULT 0,
    sneak_distance REAL NOT NULL DEFAULT 0,
    jump_count INTEGER NOT NULL DEFAULT 0,
    blocks_broken INTEGER NOT NULL DEFAULT 0,
    blocks_placed INTEGER NOT NULL DEFAULT 0,
    play_time INTEGER NOT NULL DEFAULT 0,
    death_count INTEGER NOT NULL DEFAULT 0,
    join_count INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL DEFAULT (strftime('%s','now'))
);
CREATE TABLE IF NOT EXISTS player_block_stats (
    uuid TEXT NOT NULL,
    material TEXT NOT NULL,
    action TEXT NOT NULL,
    count INTEGER NOT NULL,
    PRIMARY KEY(uuid, material, action)
);
CREATE TABLE IF NOT EXISTS player_interactions (
    uuid TEXT NOT NULL,
    key TEXT NOT NULL,
    count INTEGER NOT NULL,
    PRIMARY KEY(uuid, key)
);
CREATE TABLE IF NOT EXISTS player_entity_kills (
    uuid TEXT NOT NULL,
    entity TEXT NOT NULL,
    count INTEGER NOT NULL,
    PRIMARY KEY(uuid, entity)
);
CREATE TABLE IF NOT EXISTS player_item_stats (
    uuid TEXT NOT NULL,
    material TEXT NOT NULL,
    action TEXT NOT NULL,
    count INTEGER NOT NULL,
    PRIMARY KEY(uuid, material, action)
);
CREATE INDEX IF NOT EXISTS idx_player_block_stats_uuid ON player_block_stats(uuid);
CREATE INDEX IF NOT EXISTS idx_player_interactions_uuid ON player_interactions(uuid);
CREATE INDEX IF NOT EXISTS idx_player_entity_kills_uuid ON player_entity_kills(uuid);
CREATE INDEX IF NOT EXISTS idx_player_item_stats_uuid ON player_item_stats(uuid);
"#;

/// Thread-safe SQLite WAL repository for the 5 `PlayerStats` tables.
pub struct StatsStorage {
    path: PathBuf,
    conn: Mutex<Connection>,
}

impl std::fmt::Debug for StatsStorage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StatsStorage")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl StatsStorage {
    /// Opens (creating if missing) the SQLite database at `path` in WAL mode.
    pub fn open(path: &Path) -> Result<Self, StatError> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", true)?;
        conn.execute_batch(SCHEMA_SQL)?;
        Ok(Self {
            path: path.to_path_buf(),
            conn: Mutex::new(conn),
        })
    }

    /// Returns the opened database file path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns the number of rows currently stored in `player_totals`.
    pub fn total_player_count(&self) -> Result<i64, StatError> {
        let conn = self.conn.lock();
        let count: i64 =
            conn.query_row("SELECT COUNT(*) FROM player_totals", [], |r| r.get(0))?;
        Ok(count)
    }

    /// Loads a player's full statistics across all 5 tables by UUID.
    pub fn load_player(&self, uuid: Uuid) -> Result<Option<PlayerStatistics>, StatError> {
        let uuid_str = uuid.to_string();
        let conn = self.conn.lock();

        let row = conn
            .query_row(
                "SELECT name, walk_distance, sprint_distance, sneak_distance, jump_count, \
                        blocks_broken, blocks_placed, play_time, death_count, join_count, updated_at \
                 FROM player_totals WHERE uuid = ?1",
                params![uuid_str],
                |r| {
                    Ok(PlayerStatistics {
                        uuid,
                        name: r.get(0)?,
                        walk_distance: r.get(1)?,
                        sprint_distance: r.get(2)?,
                        sneak_distance: r.get(3)?,
                        jump_count: r.get(4)?,
                        blocks_broken: r.get(5)?,
                        blocks_placed: r.get(6)?,
                        play_time_ms: r.get(7)?,
                        death_count: r.get(8)?,
                        join_count: r.get(9)?,
                        updated_at: r.get(10)?,
                        broken_blocks: Default::default(),
                        placed_blocks: Default::default(),
                        interactions: Default::default(),
                        entity_kills: Default::default(),
                        crafted_items: Default::default(),
                        dropped_items: Default::default(),
                        picked_up_items: Default::default(),
                        dirty: false,
                    })
                },
            )
            .optional()?;

        let Some(mut stats) = row else {
            return Ok(None);
        };

        // Load block stats
        {
            let mut stmt = conn.prepare(
                "SELECT material, action, count FROM player_block_stats WHERE uuid = ?1",
            )?;
            let iter = stmt.query_map(params![uuid_str], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))
            })?;
            for item in iter {
                let (material, action, count) = item?;
                match BlockAction::from_sql(&action) {
                    Some(BlockAction::Broken) => {
                        stats.broken_blocks.insert(material, count);
                    }
                    Some(BlockAction::Placed) => {
                        stats.placed_blocks.insert(material, count);
                    }
                    None => {}
                }
            }
        }

        // Load interactions
        {
            let mut stmt =
                conn.prepare("SELECT key, count FROM player_interactions WHERE uuid = ?1")?;
            let iter = stmt.query_map(params![uuid_str], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })?;
            for item in iter {
                let (key, count) = item?;
                stats.interactions.insert(key, count);
            }
        }

        // Load entity kills
        {
            let mut stmt =
                conn.prepare("SELECT entity, count FROM player_entity_kills WHERE uuid = ?1")?;
            let iter = stmt.query_map(params![uuid_str], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })?;
            for item in iter {
                let (entity, count) = item?;
                stats.entity_kills.insert(entity, count);
            }
        }

        // Load item stats
        {
            let mut stmt = conn.prepare(
                "SELECT material, action, count FROM player_item_stats WHERE uuid = ?1",
            )?;
            let iter = stmt.query_map(params![uuid_str], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))
            })?;
            for item in iter {
                let (material, action, count) = item?;
                match ItemAction::from_sql(&action) {
                    Some(ItemAction::Crafted) => {
                        stats.crafted_items.insert(material, count);
                    }
                    Some(ItemAction::Dropped) => {
                        stats.dropped_items.insert(material, count);
                    }
                    Some(ItemAction::PickedUp) => {
                        stats.picked_up_items.insert(material, count);
                    }
                    None => {}
                }
            }
        }

        Ok(Some(stats))
    }

    /// Finds a player UUID in `player_totals` by case-insensitive username match.
    pub fn find_uuid_by_name(&self, name: &str) -> Result<Option<Uuid>, StatError> {
        let conn = self.conn.lock();
        let raw: Option<String> = conn
            .query_row(
                "SELECT uuid FROM player_totals WHERE LOWER(name) = LOWER(?1) \
                 ORDER BY updated_at DESC LIMIT 1",
                params![name],
                |r| r.get(0),
            )
            .optional()?;
        match raw {
            Some(s) => Ok(Some(Uuid::parse_str(&s)?)),
            None => Ok(None),
        }
    }

    /// Atomically flushes a batch of player snapshots inside a single SQLite transaction.
    pub fn flush_batch(&self, snapshots: &[PlayerStatisticsSnapshot]) -> Result<usize, StatError> {
        if snapshots.is_empty() {
            return Ok(0);
        }
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut upsert_total = tx.prepare_cached(
                "INSERT INTO player_totals(\
                    uuid, name, walk_distance, sprint_distance, sneak_distance, jump_count, \
                    blocks_broken, blocks_placed, play_time, death_count, join_count, updated_at\
                 ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11, strftime('%s','now')) \
                 ON CONFLICT(uuid) DO UPDATE SET \
                    name = excluded.name, \
                    walk_distance = excluded.walk_distance, \
                    sprint_distance = excluded.sprint_distance, \
                    sneak_distance = excluded.sneak_distance, \
                    jump_count = excluded.jump_count, \
                    blocks_broken = excluded.blocks_broken, \
                    blocks_placed = excluded.blocks_placed, \
                    play_time = excluded.play_time, \
                    death_count = excluded.death_count, \
                    join_count = excluded.join_count, \
                    updated_at = excluded.updated_at",
            )?;
            let mut upsert_block = tx.prepare_cached(
                "INSERT INTO player_block_stats(uuid, material, action, count) \
                 VALUES(?1,?2,?3,?4) \
                 ON CONFLICT(uuid, material, action) DO UPDATE SET count = excluded.count",
            )?;
            let mut upsert_inter = tx.prepare_cached(
                "INSERT INTO player_interactions(uuid, key, count) \
                 VALUES(?1,?2,?3) \
                 ON CONFLICT(uuid, key) DO UPDATE SET count = excluded.count",
            )?;
            let mut upsert_kill = tx.prepare_cached(
                "INSERT INTO player_entity_kills(uuid, entity, count) \
                 VALUES(?1,?2,?3) \
                 ON CONFLICT(uuid, entity) DO UPDATE SET count = excluded.count",
            )?;
            let mut upsert_item = tx.prepare_cached(
                "INSERT INTO player_item_stats(uuid, material, action, count) \
                 VALUES(?1,?2,?3,?4) \
                 ON CONFLICT(uuid, material, action) DO UPDATE SET count = excluded.count",
            )?;

            for snap in snapshots {
                let uuid_str = snap.uuid.to_string();
                upsert_total.execute(params![
                    uuid_str,
                    snap.name,
                    snap.walk_distance,
                    snap.sprint_distance,
                    snap.sneak_distance,
                    snap.jump_count,
                    snap.blocks_broken,
                    snap.blocks_placed,
                    snap.play_time_ms,
                    snap.death_count,
                    snap.join_count,
                ])?;
                for (mat, &cnt) in &snap.broken_blocks {
                    upsert_block.execute(params![uuid_str, mat, BlockAction::Broken.as_sql(), cnt])?;
                }
                for (mat, &cnt) in &snap.placed_blocks {
                    upsert_block.execute(params![uuid_str, mat, BlockAction::Placed.as_sql(), cnt])?;
                }
                for (key, &cnt) in &snap.interactions {
                    upsert_inter.execute(params![uuid_str, key, cnt])?;
                }
                for (entity, &cnt) in &snap.entity_kills {
                    upsert_kill.execute(params![uuid_str, entity, cnt])?;
                }
                for (mat, &cnt) in &snap.crafted_items {
                    upsert_item.execute(params![uuid_str, mat, ItemAction::Crafted.as_sql(), cnt])?;
                }
                for (mat, &cnt) in &snap.dropped_items {
                    upsert_item.execute(params![uuid_str, mat, ItemAction::Dropped.as_sql(), cnt])?;
                }
                for (mat, &cnt) in &snap.picked_up_items {
                    upsert_item.execute(params![uuid_str, mat, ItemAction::PickedUp.as_sql(), cnt])?;
                }
            }
        }
        tx.commit()?;
        Ok(snapshots.len())
    }

    /// Queries the top `limit` players for a given metric key.
    pub fn top_players(&self, metric: &str, limit: usize) -> Result<Vec<TopEntry>, StatError> {
        let expr = match metric.to_ascii_lowercase().as_str() {
            "blocks_broken" | "blocks_destroyed" | "broken" => "blocks_broken",
            "blocks_placed" | "placed" => "blocks_placed",
            "walk" | "walk_distance" => "walk_distance",
            "sprint" | "sprint_distance" => "sprint_distance",
            "sneak" | "sneak_distance" => "sneak_distance",
            "distance" | "movement" => "(walk_distance + sprint_distance + sneak_distance)",
            "jumps" | "jump_count" => "jump_count",
            "deaths" | "death_count" => "death_count",
            "joins" | "join_count" => "join_count",
            _ => "play_time",
        };
        let sql = format!(
            "SELECT uuid, name, CAST({expr} AS REAL) AS val FROM player_totals \
             ORDER BY val DESC LIMIT ?1"
        );
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(&sql)?;
        let mut out = Vec::new();
        let iter = stmt.query_map(params![limit.max(1) as i64], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, f64>(2)?))
        })?;
        for row in iter {
            let (uuid_str, name, value) = row?;
            if let Ok(uuid) = Uuid::parse_str(&uuid_str) {
                out.push(TopEntry { uuid, name, value });
            }
        }
        Ok(out)
    }

    /// Lists known player names from `player_totals` (for tab completion).
    pub fn list_player_names(&self, prefix: &str, limit: usize) -> Result<Vec<String>, StatError> {
        let conn = self.conn.lock();
        let pattern = format!("{}%", prefix.to_ascii_lowercase());
        let mut stmt = conn.prepare(
            "SELECT name FROM player_totals WHERE LOWER(name) LIKE ?1 \
             ORDER BY updated_at DESC LIMIT ?2",
        )?;
        let mut names = Vec::new();
        let iter = stmt.query_map(params![pattern, limit as i64], |r| r.get::<_, String>(0))?;
        for row in iter {
            names.push(row?);
        }
        Ok(names)
    }
}
