//! 6-table LuckPerms-compatible SQLite WAL storage engine (`permcore.db`).
//!
//! Exact schema parity with LuckPerms SQLite:
//! - `luckperms_user_permissions`
//! - `luckperms_group_permissions`
//! - `luckperms_players`
//! - `luckperms_groups`
//! - `luckperms_actions`
//! - `luckperms_tracks`

use std::collections::BTreeMap;
use std::path::Path;

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

use crate::model::{
    ActionEntry, ContextSet, GroupRecord, Node, SnapshotData, TrackRecord, UserRecord,
    now_epoch_secs,
};

/// Exact LuckPerms 6-table DDL for SQLite.
pub const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS luckperms_user_permissions (
    id         INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    uuid       VARCHAR(36)  NOT NULL,
    permission VARCHAR(200) NOT NULL,
    value      BOOL         NOT NULL,
    server     VARCHAR(36)  NOT NULL,
    world      VARCHAR(64)  NOT NULL,
    expiry     BIGINT       NOT NULL,
    contexts   VARCHAR(200) NOT NULL
);
CREATE INDEX IF NOT EXISTS luckperms_user_permissions_uuid ON luckperms_user_permissions (uuid);

CREATE TABLE IF NOT EXISTS luckperms_group_permissions (
    id         INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    name       VARCHAR(36)  NOT NULL,
    permission VARCHAR(200) NOT NULL,
    value      BOOL         NOT NULL,
    server     VARCHAR(36)  NOT NULL,
    world      VARCHAR(64)  NOT NULL,
    expiry     BIGINT       NOT NULL,
    contexts   VARCHAR(200) NOT NULL
);
CREATE INDEX IF NOT EXISTS luckperms_group_permissions_name ON luckperms_group_permissions (name);

CREATE TABLE IF NOT EXISTS luckperms_players (
    uuid          VARCHAR(36) NOT NULL PRIMARY KEY,
    username      VARCHAR(16) NOT NULL,
    primary_group VARCHAR(36) NOT NULL
);
CREATE INDEX IF NOT EXISTS luckperms_players_username ON luckperms_players (username);

CREATE TABLE IF NOT EXISTS luckperms_groups (
    name VARCHAR(36) NOT NULL PRIMARY KEY
);

CREATE TABLE IF NOT EXISTS luckperms_actions (
    id         INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    time       BIGINT       NOT NULL,
    actor_uuid VARCHAR(36)  NOT NULL,
    actor_name VARCHAR(100) NOT NULL,
    type       CHAR(1)      NOT NULL,
    acted_uuid VARCHAR(36)  NOT NULL,
    acted_name VARCHAR(36)  NOT NULL,
    action     VARCHAR(300) NOT NULL
);

CREATE TABLE IF NOT EXISTS luckperms_tracks (
    name   VARCHAR(36) NOT NULL PRIMARY KEY,
    groups TEXT        NOT NULL
);
"#;

/// Storage handle wrapping a SQLite WAL connection.
pub struct Storage {
    conn: Connection,
}

impl std::fmt::Debug for Storage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Storage").finish_non_exhaustive()
    }
}

impl Storage {
    /// Opens or creates `permcore.db` in WAL mode and ensures all 6 LuckPerms tables exist.
    pub fn open(path: &Path, auto_create_default: bool) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create db dir {}: {e}", parent.display()))?;
        }
        let conn = Connection::open(path)
            .map_err(|e| format!("failed to open SQLite {}: {e}", path.display()))?;
        Self::init(conn, auto_create_default)
    }

    /// Opens an in-memory SQLite database (for unit tests).
    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self, String> {
        let conn =
            Connection::open_in_memory().map_err(|e| format!("in-memory SQLite failed: {e}"))?;
        Self::init(conn, true)
    }

    fn init(conn: Connection, auto_create_default: bool) -> Result<Self, String> {
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             PRAGMA busy_timeout=5000;",
        )
        .map_err(|e| format!("SQLite PRAGMA failed: {e}"))?;
        conn.execute_batch(SCHEMA_SQL)
            .map_err(|e| format!("SQLite schema init failed: {e}"))?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS permcore_meta (
                 key TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );",
        )
        .map_err(|e| format!("failed to ensure permcore_meta: {e}"))?;
        if auto_create_default {
            conn.execute(
                "INSERT OR IGNORE INTO luckperms_groups (name) VALUES ('default')",
                [],
            )
            .map_err(|e| format!("failed to ensure default group: {e}"))?;
        }
        Ok(Self { conn })
    }

    /// Reads persisted monotonic revision counter (defaults to `1` if unset).
    pub fn load_revision(&self) -> Result<u64, String> {
        let val: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM permcore_meta WHERE key = 'revision'",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("read revision failed: {e}"))?;
        Ok(val
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|&v| v >= 1)
            .unwrap_or(1))
    }

    /// Persists the monotonic revision counter so restarts never allow Ed25519 replay.
    pub fn save_revision(&self, rev: u64) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO permcore_meta (key, value) VALUES ('revision', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![rev.to_string()],
            )
            .map_err(|e| format!("save revision failed: {e}"))?;
        Ok(())
    }

    /// Loads the entire 6-table snapshot into memory for compilation.
    pub fn load_snapshot(&self) -> Result<SnapshotData, String> {
        load_snapshot_from_conn(&self.conn)
    }

    /// Loads a snapshot directly from an external LuckPerms SQLite database in read-only mode.
    pub fn read_external_sqlite(path: &Path) -> Result<SnapshotData, String> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| format!("failed to open external SQLite {}: {e}", path.display()))?;
        load_snapshot_from_conn(&conn)
    }

    /// Replaces the entire database contents atomically with `snapshot` inside one transaction.
    pub fn replace_snapshot(&mut self, snapshot: &SnapshotData) -> Result<(), String> {
        let tx = self
            .conn
            .transaction()
            .map_err(|e| format!("begin tx failed: {e}"))?;
        tx.execute_batch(
            "DELETE FROM luckperms_user_permissions;
             DELETE FROM luckperms_group_permissions;
             DELETE FROM luckperms_players;
             DELETE FROM luckperms_groups;
             DELETE FROM luckperms_tracks;",
        )
        .map_err(|e| format!("clear tables failed: {e}"))?;

        for (name, group) in &snapshot.groups {
            tx.execute(
                "INSERT OR IGNORE INTO luckperms_groups (name) VALUES (?1)",
                params![name.to_ascii_lowercase()],
            )
            .map_err(|e| format!("insert group failed: {e}"))?;
            for node in &group.nodes {
                let (server, world, ctx_json) = node.contexts.to_sql_parts();
                tx.execute(
                    "INSERT INTO luckperms_group_permissions (name, permission, value, server, world, expiry, contexts)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        name.to_ascii_lowercase(),
                        node.key,
                        i32::from(node.value),
                        server,
                        world,
                        node.expiry.unwrap_or(0),
                        ctx_json,
                    ],
                )
                .map_err(|e| format!("insert group node failed: {e}"))?;
            }
        }

        for (name, track) in &snapshot.tracks {
            let groups_json =
                serde_json::to_string(&track.groups).unwrap_or_else(|_| "[]".to_owned());
            tx.execute(
                "INSERT OR REPLACE INTO luckperms_tracks (name, groups) VALUES (?1, ?2)",
                params![name.to_ascii_lowercase(), groups_json],
            )
            .map_err(|e| format!("insert track failed: {e}"))?;
        }

        for (uuid, user) in &snapshot.users {
            let uuid_l = uuid.to_ascii_lowercase();
            tx.execute(
                "INSERT OR REPLACE INTO luckperms_players (uuid, username, primary_group) VALUES (?1, ?2, ?3)",
                params![
                    uuid_l,
                    user.username.to_ascii_lowercase(),
                    user.primary_group.to_ascii_lowercase(),
                ],
            )
            .map_err(|e| format!("insert player failed: {e}"))?;
            for node in &user.nodes {
                let (server, world, ctx_json) = node.contexts.to_sql_parts();
                tx.execute(
                    "INSERT INTO luckperms_user_permissions (uuid, permission, value, server, world, expiry, contexts)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        uuid_l,
                        node.key,
                        i32::from(node.value),
                        server,
                        world,
                        node.expiry.unwrap_or(0),
                        ctx_json,
                    ],
                )
                .map_err(|e| format!("insert user node failed: {e}"))?;
            }
        }

        tx.commit().map_err(|e| format!("commit tx failed: {e}"))?;
        Ok(())
    }

    /// Saves a single user record (profile + all nodes) atomically.
    pub fn save_user(&mut self, user: &UserRecord) -> Result<(), String> {
        let uuid_l = user.uuid.to_ascii_lowercase();
        let tx = self
            .conn
            .transaction()
            .map_err(|e| format!("begin tx failed: {e}"))?;
        tx.execute(
            "INSERT OR REPLACE INTO luckperms_players (uuid, username, primary_group) VALUES (?1, ?2, ?3)",
            params![
                uuid_l,
                user.username.to_ascii_lowercase(),
                user.primary_group.to_ascii_lowercase(),
            ],
        )
        .map_err(|e| format!("upsert player failed: {e}"))?;
        tx.execute(
            "DELETE FROM luckperms_user_permissions WHERE uuid = ?1",
            params![uuid_l],
        )
        .map_err(|e| format!("delete user perms failed: {e}"))?;
        for node in &user.nodes {
            let (server, world, ctx_json) = node.contexts.to_sql_parts();
            tx.execute(
                "INSERT INTO luckperms_user_permissions (uuid, permission, value, server, world, expiry, contexts)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    uuid_l,
                    node.key,
                    i32::from(node.value),
                    server,
                    world,
                    node.expiry.unwrap_or(0),
                    ctx_json,
                ],
            )
            .map_err(|e| format!("insert user perm failed: {e}"))?;
        }
        tx.commit().map_err(|e| format!("commit tx failed: {e}"))?;
        Ok(())
    }

    /// Saves a single group record (table entry + all nodes) atomically.
    pub fn save_group(&mut self, group: &GroupRecord) -> Result<(), String> {
        let name_l = group.name.to_ascii_lowercase();
        let tx = self
            .conn
            .transaction()
            .map_err(|e| format!("begin tx failed: {e}"))?;
        tx.execute(
            "INSERT OR IGNORE INTO luckperms_groups (name) VALUES (?1)",
            params![name_l],
        )
        .map_err(|e| format!("upsert group failed: {e}"))?;
        tx.execute(
            "DELETE FROM luckperms_group_permissions WHERE name = ?1",
            params![name_l],
        )
        .map_err(|e| format!("delete group perms failed: {e}"))?;
        for node in &group.nodes {
            let (server, world, ctx_json) = node.contexts.to_sql_parts();
            tx.execute(
                "INSERT INTO luckperms_group_permissions (name, permission, value, server, world, expiry, contexts)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    name_l,
                    node.key,
                    i32::from(node.value),
                    server,
                    world,
                    node.expiry.unwrap_or(0),
                    ctx_json,
                ],
            )
            .map_err(|e| format!("insert group perm failed: {e}"))?;
        }
        tx.commit().map_err(|e| format!("commit tx failed: {e}"))?;
        Ok(())
    }

    /// Deletes a group and all its nodes atomically.
    pub fn delete_group(&mut self, name: &str) -> Result<(), String> {
        let name_l = name.to_ascii_lowercase();
        let tx = self
            .conn
            .transaction()
            .map_err(|e| format!("begin tx failed: {e}"))?;
        tx.execute(
            "DELETE FROM luckperms_group_permissions WHERE name = ?1",
            params![name_l],
        )
        .map_err(|e| format!("delete group perms failed: {e}"))?;
        tx.execute(
            "DELETE FROM luckperms_groups WHERE name = ?1",
            params![name_l],
        )
        .map_err(|e| format!("delete group failed: {e}"))?;
        tx.commit().map_err(|e| format!("commit tx failed: {e}"))?;
        Ok(())
    }

    /// Saves a track record.
    pub fn save_track(&mut self, track: &TrackRecord) -> Result<(), String> {
        let name_l = track.name.to_ascii_lowercase();
        let json = serde_json::to_string(&track.groups).unwrap_or_else(|_| "[]".to_owned());
        self.conn
            .execute(
                "INSERT OR REPLACE INTO luckperms_tracks (name, groups) VALUES (?1, ?2)",
                params![name_l, json],
            )
            .map_err(|e| format!("save track failed: {e}"))?;
        Ok(())
    }

    /// Deletes a track record.
    pub fn delete_track(&mut self, name: &str) -> Result<(), String> {
        self.conn
            .execute(
                "DELETE FROM luckperms_tracks WHERE name = ?1",
                params![name.to_ascii_lowercase()],
            )
            .map_err(|e| format!("delete track failed: {e}"))?;
        Ok(())
    }

    /// Updates or inserts a player's cached username on join.
    pub fn touch_player(&mut self, uuid: &str, username: &str) -> Result<(), String> {
        let uuid_l = uuid.to_ascii_lowercase();
        let user_l = username.to_ascii_lowercase();
        let existing: Option<String> = self
            .conn
            .query_row(
                "SELECT primary_group FROM luckperms_players WHERE uuid = ?1",
                params![uuid_l],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("lookup player failed: {e}"))?;
        let pg = existing.unwrap_or_else(|| "default".to_owned());
        self.conn
            .execute(
                "INSERT OR REPLACE INTO luckperms_players (uuid, username, primary_group) VALUES (?1, ?2, ?3)",
                params![uuid_l, user_l, pg],
            )
            .map_err(|e| format!("touch player failed: {e}"))?;
        Ok(())
    }

    /// Appends an entry to `luckperms_actions` and returns the inserted [`ActionEntry`].
    pub fn append_action(
        &mut self,
        actor_uuid: &str,
        actor_name: &str,
        action_type: char,
        acted_uuid: &str,
        acted_name: &str,
        action: &str,
    ) -> Result<ActionEntry, String> {
        let time = now_epoch_secs();
        let type_str = action_type.to_string();
        let truncated_action: String = action.chars().take(300).collect();
        self.conn
            .execute(
                "INSERT INTO luckperms_actions (time, actor_uuid, actor_name, type, acted_uuid, acted_name, action)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    time,
                    actor_uuid,
                    actor_name,
                    type_str,
                    acted_uuid,
                    acted_name,
                    truncated_action,
                ],
            )
            .map_err(|e| format!("append action failed: {e}"))?;
        let id = self.conn.last_insert_rowid();
        Ok(ActionEntry {
            id,
            time,
            actor_uuid: actor_uuid.to_owned(),
            actor_name: actor_name.to_owned(),
            action_type,
            acted_uuid: acted_uuid.to_owned(),
            acted_name: acted_name.to_owned(),
            action: truncated_action,
        })
    }

    /// Returns the most recent actions (newest first).
    pub fn recent_actions(&self, limit: usize, offset: usize) -> Result<Vec<ActionEntry>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, time, actor_uuid, actor_name, type, acted_uuid, acted_name, action
                 FROM luckperms_actions ORDER BY id DESC LIMIT ?1 OFFSET ?2",
            )
            .map_err(|e| format!("prepare recent_actions failed: {e}"))?;
        let rows = stmt
            .query_map(params![limit as i64, offset as i64], row_to_action)
            .map_err(|e| format!("query recent_actions failed: {e}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("read action row failed: {e}"))
    }

    /// Returns audit history filtered by target type (`'U'`, `'G'`, `'T'`) and target name/uuid.
    pub fn actions_for(
        &self,
        action_type: char,
        target: &str,
        limit: usize,
    ) -> Result<Vec<ActionEntry>, String> {
        let t_str = action_type.to_string();
        let target_l = target.to_ascii_lowercase();
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, time, actor_uuid, actor_name, type, acted_uuid, acted_name, action
                 FROM luckperms_actions
                 WHERE type = ?1 AND (LOWER(acted_uuid) = ?2 OR LOWER(acted_name) = ?2)
                 ORDER BY id DESC LIMIT ?3",
            )
            .map_err(|e| format!("prepare actions_for failed: {e}"))?;
        let rows = stmt
            .query_map(params![t_str, target_l, limit as i64], row_to_action)
            .map_err(|e| format!("query actions_for failed: {e}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("read action row failed: {e}"))
    }

    /// Executes an arbitrary closure inside a SQLite transaction for atomic multi-holder updates
    /// (used by `/lp applyedits` and bulkupdate).
    pub fn in_transaction<T>(
        &mut self,
        f: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<T, String>,
    ) -> Result<T, String> {
        let tx = self
            .conn
            .transaction()
            .map_err(|e| format!("begin tx failed: {e}"))?;
        let val = f(&tx)?;
        tx.commit().map_err(|e| format!("commit tx failed: {e}"))?;
        Ok(val)
    }

    /// Returns table row counts for `/lp info`.
    pub fn table_counts(&self) -> Result<(usize, usize, usize, usize, usize, usize), String> {
        let count = |table: &str| -> Result<usize, String> {
            self.conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get::<_, i64>(0))
                .map(|v| v.max(0) as usize)
                .map_err(|e| format!("count {table} failed: {e}"))
        };
        Ok((
            count("luckperms_players")?,
            count("luckperms_user_permissions")?,
            count("luckperms_groups")?,
            count("luckperms_group_permissions")?,
            count("luckperms_tracks")?,
            count("luckperms_actions")?,
        ))
    }
}

fn row_to_action(row: &rusqlite::Row<'_>) -> rusqlite::Result<ActionEntry> {
    let type_s: String = row.get(4)?;
    Ok(ActionEntry {
        id: row.get(0)?,
        time: row.get(1)?,
        actor_uuid: row.get(2)?,
        actor_name: row.get(3)?,
        action_type: type_s.chars().next().unwrap_or('U'),
        acted_uuid: row.get(5)?,
        acted_name: row.get(6)?,
        action: row.get(7)?,
    })
}

fn load_snapshot_from_conn(conn: &Connection) -> Result<SnapshotData, String> {
    let mut groups = BTreeMap::<String, GroupRecord>::new();
    {
        let mut stmt = conn
            .prepare("SELECT name FROM luckperms_groups")
            .map_err(|e| format!("load groups failed: {e}"))?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| format!("query groups failed: {e}"))?;
        for r in rows {
            let name = r
                .map_err(|e| format!("read group row failed: {e}"))?
                .to_ascii_lowercase();
            groups.entry(name.clone()).or_insert_with(|| GroupRecord {
                name,
                nodes: Vec::new(),
            });
        }
    }

    {
        let mut stmt = conn
            .prepare(
                "SELECT name, permission, value, server, world, expiry, contexts
                 FROM luckperms_group_permissions ORDER BY id ASC",
            )
            .map_err(|e| format!("load group perms failed: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i32>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, String>(6)?,
                ))
            })
            .map_err(|e| format!("query group perms failed: {e}"))?;
        for r in rows {
            let (name, perm, val, server, world, expiry, ctx_json) =
                r.map_err(|e| format!("read group perm row failed: {e}"))?;
            let name_l = name.to_ascii_lowercase();
            let contexts = ContextSet::from_sql(&server, &world, &ctx_json);
            groups
                .entry(name_l.clone())
                .or_insert_with(|| GroupRecord {
                    name: name_l,
                    nodes: Vec::new(),
                })
                .nodes
                .push(Node::with_meta(
                    perm,
                    val != 0,
                    (expiry > 0).then_some(expiry),
                    contexts,
                ));
        }
    }

    let mut users = BTreeMap::<String, UserRecord>::new();
    {
        let mut stmt = conn
            .prepare("SELECT uuid, username, primary_group FROM luckperms_players")
            .map_err(|e| format!("load players failed: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| format!("query players failed: {e}"))?;
        for r in rows {
            let (uuid, username, pg) = r.map_err(|e| format!("read player row failed: {e}"))?;
            let uuid_l = uuid.to_ascii_lowercase();
            users.insert(
                uuid_l.clone(),
                UserRecord {
                    uuid: uuid_l,
                    username: username.to_ascii_lowercase(),
                    primary_group: pg.to_ascii_lowercase(),
                    nodes: Vec::new(),
                },
            );
        }
    }

    {
        let mut stmt = conn
            .prepare(
                "SELECT uuid, permission, value, server, world, expiry, contexts
                 FROM luckperms_user_permissions ORDER BY id ASC",
            )
            .map_err(|e| format!("load user perms failed: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i32>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, String>(6)?,
                ))
            })
            .map_err(|e| format!("query user perms failed: {e}"))?;
        for r in rows {
            let (uuid, perm, val, server, world, expiry, ctx_json) =
                r.map_err(|e| format!("read user perm row failed: {e}"))?;
            let uuid_l = uuid.to_ascii_lowercase();
            let contexts = ContextSet::from_sql(&server, &world, &ctx_json);
            users
                .entry(uuid_l.clone())
                .or_insert_with(|| UserRecord {
                    uuid: uuid_l,
                    username: String::new(),
                    primary_group: "default".to_owned(),
                    nodes: Vec::new(),
                })
                .nodes
                .push(Node::with_meta(
                    perm,
                    val != 0,
                    (expiry > 0).then_some(expiry),
                    contexts,
                ));
        }
    }

    let mut tracks = BTreeMap::<String, TrackRecord>::new();
    {
        let mut stmt = conn
            .prepare("SELECT name, groups FROM luckperms_tracks")
            .map_err(|e| format!("load tracks failed: {e}"))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| format!("query tracks failed: {e}"))?;
        for r in rows {
            let (name, groups_json) = r.map_err(|e| format!("read track row failed: {e}"))?;
            let name_l = name.to_ascii_lowercase();
            let list: Vec<String> = serde_json::from_str::<Vec<String>>(&groups_json)
                .unwrap_or_default()
                .into_iter()
                .map(|s| s.to_ascii_lowercase())
                .collect();
            tracks.insert(
                name_l.clone(),
                TrackRecord {
                    name: name_l,
                    groups: list,
                },
            );
        }
    }

    Ok(SnapshotData {
        users,
        groups,
        tracks,
    })
}
