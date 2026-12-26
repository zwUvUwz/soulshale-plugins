//! SQLite WAL storage engine with 100% CoreProtect 23.3 schema parity and in-memory lookup caches.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use parking_lot::{Mutex, RwLock};
use rusqlite::types::{Value as SqlValue, ValueRef};
use rusqlite::{Connection, OpenFlags, params_from_iter};
use serde::{Deserialize, Serialize};

use crate::error::{AuditResult, BlockAuditError};
use crate::query::{
    ActionFilter, RadiusSpec, TimeRange, decode_blockdata_blob, encode_blockdata_blob,
    normalize_material_name, reconstruct_block_state_text, short_material_name,
    split_block_state_text,
};
use crate::schema::{
    ACTION_BLOCK_BREAK, ACTION_BLOCK_INTERACT, ACTION_BLOCK_PLACE, ACTION_CONTAINER_ADD,
    ACTION_CONTAINER_REMOVE, ACTION_ENTITY_KILL, ACTION_ITEM_DROP, ACTION_ITEM_PICKUP,
    ACTION_SESSION_LOGIN, ACTION_SESSION_LOGOUT, ROLLED_BACK_NO, ROLLED_BACK_YES, ensure_schema,
};

/// Returns the current Unix epoch time in seconds.
pub fn now_epoch_secs() -> i64 {
    Utc::now().timestamp()
}

/// Lightweight audit event queued by listeners and written in batches by the consumer thread.
#[derive(Clone, Debug)]
pub enum AuditRecord {
    /// Block break/place/interact/kill row (`co_block`).
    Block {
        /// Event timestamp (Unix epoch seconds).
        time: i64,
        /// Username (or `#water`, `#tnt`, `#fire`, etc.).
        user: String,
        /// Optional player UUID string (`None` for system/natural causes).
        uuid: Option<String>,
        /// World name (e.g. `world`).
        world: String,
        /// Block X coordinate.
        x: i32,
        /// Block Y coordinate.
        y: i32,
        /// Block Z coordinate.
        z: i32,
        /// Full block state text (e.g. `minecraft:oak_log[axis=y]`) or material name.
        state_text: String,
        /// Legacy data integer (0 in modern Minecraft, or entity ID for kill action=3).
        data: i32,
        /// Optional serialized metadata bytes.
        meta: Option<Vec<u8>>,
        /// CoreProtect action (`0=break, 1=place, 2=interact, 3=kill`).
        action: i32,
    },
    /// Container transaction row (`co_container`).
    Container {
        /// Event timestamp (Unix epoch seconds).
        time: i64,
        /// Username (or `#hopper`).
        user: String,
        /// Optional player UUID string.
        uuid: Option<String>,
        /// World name.
        world: String,
        /// Container X coordinate.
        x: i32,
        /// Container Y coordinate.
        y: i32,
        /// Container Z coordinate.
        z: i32,
        /// Item material name (`minecraft:diamond`).
        material: String,
        /// Item stack count.
        amount: i32,
        /// Optional item metadata blob.
        metadata: Option<Vec<u8>>,
        /// `0=remove, 1=add`.
        action: i32,
    },
    /// Item drop/pickup row (`co_item`).
    Item {
        /// Event timestamp (Unix epoch seconds).
        time: i64,
        /// Username.
        user: String,
        /// Optional player UUID string.
        uuid: Option<String>,
        /// World name.
        world: String,
        /// Block X coordinate.
        x: i32,
        /// Block Y coordinate.
        y: i32,
        /// Block Z coordinate.
        z: i32,
        /// Item material name.
        material: String,
        /// Item stack count.
        amount: i32,
        /// Optional item data blob.
        data: Option<Vec<u8>>,
        /// `2=drop, 3=pickup`.
        action: i32,
    },
    /// Chat message row (`co_chat`).
    Chat {
        /// Event timestamp (Unix epoch seconds).
        time: i64,
        /// Username.
        user: String,
        /// Optional player UUID string.
        uuid: Option<String>,
        /// World name.
        world: String,
        /// Player X coordinate.
        x: i32,
        /// Player Y coordinate.
        y: i32,
        /// Player Z coordinate.
        z: i32,
        /// Chat message text.
        message: String,
    },
    /// Player command row (`co_command`).
    Command {
        /// Event timestamp (Unix epoch seconds).
        time: i64,
        /// Username.
        user: String,
        /// Optional player UUID string.
        uuid: Option<String>,
        /// World name.
        world: String,
        /// Player X coordinate.
        x: i32,
        /// Player Y coordinate.
        y: i32,
        /// Player Z coordinate.
        z: i32,
        /// Command string including leading `/`.
        message: String,
    },
    /// Player login/logout row (`co_session`).
    Session {
        /// Event timestamp (Unix epoch seconds).
        time: i64,
        /// Username.
        user: String,
        /// Optional player UUID string.
        uuid: Option<String>,
        /// World name.
        world: String,
        /// Player X coordinate.
        x: i32,
        /// Player Y coordinate.
        y: i32,
        /// Player Z coordinate.
        z: i32,
        /// `1=login, 0=logout`.
        action: i32,
    },
    /// Sign edit row (`co_sign`).
    Sign {
        /// Event timestamp (Unix epoch seconds).
        time: i64,
        /// Username.
        user: String,
        /// Optional player UUID string.
        uuid: Option<String>,
        /// World name.
        world: String,
        /// Sign X coordinate.
        x: i32,
        /// Sign Y coordinate.
        y: i32,
        /// Sign Z coordinate.
        z: i32,
        /// Action (`1=edit`).
        action: i32,
        /// Front or back face (`0=front, 1=back`).
        face: i32,
        /// Up to 8 lines (lines 1..4 front, lines 5..8 back).
        lines: [String; 8],
    },
}

/// Structured audit row returned from inspect/lookup queries and C-ABI JSON serialization.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditRow {
    /// Source table category (`block`, `container`, `item`, `chat`, `command`, `session`, `sign`, `username`).
    pub category: String,
    /// Unix epoch timestamp (seconds).
    pub time: i64,
    /// Resolved username.
    pub user: String,
    /// Resolved world name.
    pub world: String,
    /// X coordinate.
    pub x: i32,
    /// Y coordinate.
    pub y: i32,
    /// Z coordinate.
    pub z: i32,
    /// Material/entity name or message text depending on category.
    pub target: String,
    /// Optional reconstructed block state properties (`facing=east,waterlogged=false`).
    pub blockdata: Option<String>,
    /// Numeric action code.
    pub action: i32,
    /// Human-readable action verb (`placed`, `broke`, `clicked`, `added`, `removed`, etc.).
    pub action_verb: String,
    /// Item stack amount (for container/item rows).
    pub amount: i32,
    /// Whether this row has been rolled back (`rolled_back != 0`).
    pub rolled_back: bool,
}

/// Spatial filter for lookups and rollbacks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpatialFilter {
    /// World name to restrict to (`None` for global).
    pub world: Option<String>,
    /// Optional center `(x, y, z)` and cubic radius.
    pub center_radius: Option<(i32, i32, i32, i32)>,
}

/// Full structured query executed against [`AuditStorage`].
#[derive(Clone, Debug, Default)]
pub struct LookupQuery {
    /// Included usernames (case-insensitive).
    pub users: Vec<String>,
    /// Excluded usernames (case-insensitive).
    pub excluded_users: Vec<String>,
    /// Included materials (`minecraft:...`).
    pub included_materials: Vec<String>,
    /// Excluded materials (`minecraft:...`).
    pub excluded_materials: Vec<String>,
    /// Optional time bounds.
    pub time: Option<TimeRange>,
    /// Optional spatial constraint.
    pub spatial: Option<SpatialFilter>,
    /// Optional action filter (`None` defaults to block actions).
    pub action: Option<ActionFilter>,
    /// Maximum rows to return (clamped internally for safety).
    pub limit: usize,
    /// If true, only compute total row count without materializing row bodies.
    pub count_only: bool,
}

/// Result of a lookup query.
#[derive(Clone, Debug)]
pub struct LookupResult {
    /// Total number of matching rows (up to cap or exact count).
    pub total_count: usize,
    /// Returned rows ordered newest first (`time DESC`).
    pub rows: Vec<AuditRow>,
}

/// Single `co_block` entry prepared for rollback or restore execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RollbackBlockEntry {
    /// SQLite `rowid` in `co_block` used to toggle `rolled_back`.
    pub rowid: i64,
    /// Event timestamp.
    pub time: i64,
    /// World name.
    pub world: String,
    /// Block X.
    pub x: i32,
    /// Block Y.
    pub y: i32,
    /// Block Z.
    pub z: i32,
    /// Normalized material (`minecraft:stone`).
    pub material: String,
    /// Decoded block state properties (`["facing=east", "waterlogged=false"]`).
    pub properties: Vec<String>,
    /// Action (`0=break, 1=place`).
    pub action: i32,
    /// Current `rolled_back` state.
    pub rolled_back: i32,
}

impl RollbackBlockEntry {
    /// Full reconstructed Minecraft block state text for this historical entry.
    pub fn full_state_text(&self) -> String {
        reconstruct_block_state_text(&self.material, &self.properties)
    }
}

/// Summary statistics returned by [`AuditStorage::purge_older_than`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PurgeStats {
    /// Total rows deleted across all audit tables.
    pub total_deleted: usize,
    /// Rows deleted from `co_block`.
    pub block_deleted: usize,
    /// Rows deleted from `co_container`.
    pub container_deleted: usize,
    /// Rows deleted from `co_chat`.
    pub chat_deleted: usize,
    /// Rows deleted from `co_command`.
    pub command_deleted: usize,
    /// Rows deleted from `co_session`.
    pub session_deleted: usize,
    /// Rows deleted from `co_sign`.
    pub sign_deleted: usize,
    /// Rows deleted from `co_item`.
    pub item_deleted: usize,
    /// Rows deleted from `co_entity`.
    pub entity_deleted: usize,
}

/// Database statistics reported by `/co status`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DbStats {
    /// Row count in `co_block`.
    pub block_rows: i64,
    /// Row count in `co_container`.
    pub container_rows: i64,
    /// Row count in `co_chat`.
    pub chat_rows: i64,
    /// Row count in `co_command`.
    pub command_rows: i64,
    /// Row count in `co_session`.
    pub session_rows: i64,
    /// Row count in `co_sign`.
    pub sign_rows: i64,
    /// Row count in `co_item`.
    pub item_rows: i64,
    /// Row count in `co_user`.
    pub user_rows: i64,
    /// Row count in `co_world`.
    pub world_rows: i64,
    /// Row count in `co_material_map`.
    pub material_rows: i64,
    /// Row count in `co_blockdata_map`.
    pub blockdata_rows: i64,
    /// Schema version from `co_version`.
    pub schema_version: String,
    /// Database file size in bytes (if readable).
    pub file_bytes: u64,
}

/// Bidirectional in-memory caches for CoreProtect mapping tables.
#[derive(Debug, Default)]
struct IdCaches {
    user_by_lower: HashMap<String, i64>,
    user_by_uuid: HashMap<String, (i64, String)>,
    user_name_by_id: HashMap<i64, String>,

    world_by_name: HashMap<String, i64>,
    world_by_id: HashMap<i64, String>,
    next_world_id: i64,

    material_by_name: HashMap<String, i64>,
    material_by_id: HashMap<i64, String>,
    next_material_id: i64,

    blockdata_by_prop: HashMap<String, i64>,
    blockdata_by_id: HashMap<i64, String>,
    next_blockdata_id: i64,

    entity_by_name: HashMap<String, i64>,
    entity_by_id: HashMap<i64, String>,
    next_entity_id: i64,
}

/// Thread-safe SQLite WAL storage engine for CoreProtect-compatible audit logs.
#[derive(Debug)]
pub struct AuditStorage {
    path: PathBuf,
    read_only: bool,
    write_conn: Mutex<Connection>,
    caches: RwLock<IdCaches>,
}

impl AuditStorage {
    /// Opens (or initializes) a CoreProtect-compatible SQLite database in WAL mode.
    pub fn open(path: &Path) -> AuditResult<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA temp_store = MEMORY;",
        )?;
        ensure_schema(&conn, now_epoch_secs())?;
        let caches = load_caches_from_conn(&conn)?;
        Ok(Self {
            path: path.to_path_buf(),
            read_only: false,
            write_conn: Mutex::new(conn),
            caches: RwLock::new(caches),
        })
    }

    /// Opens an existing CoreProtect SQLite database strictly read-only without mutating anything.
    pub fn open_readonly(path: &Path) -> AuditResult<Self> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(path, flags)?;
        let _ = conn.execute_batch("PRAGMA busy_timeout = 5000;");
        let caches = load_caches_from_conn(&conn)?;
        Ok(Self {
            path: path.to_path_buf(),
            read_only: true,
            write_conn: Mutex::new(conn),
            caches: RwLock::new(caches),
        })
    }

    /// Path to the active SQLite file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether this handle was opened strictly read-only.
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// Reloads all in-memory ID mapping caches from SQLite.
    pub fn reload_caches(&self) -> AuditResult<()> {
        let conn = self.write_conn.lock();
        let fresh = load_caches_from_conn(&conn)?;
        *self.caches.write() = fresh;
        Ok(())
    }

    /// Returns cached world ID if known.
    pub fn lookup_world_id(&self, world: &str) -> Option<i64> {
        self.caches.read().world_by_name.get(world).copied()
    }

    /// Returns cached user ID (case-insensitive) if known.
    pub fn lookup_user_id(&self, user: &str) -> Option<i64> {
        self.caches
            .read()
            .user_by_lower
            .get(&user.to_ascii_lowercase())
            .copied()
    }

    /// Returns cached material ID (normalized `minecraft:...`) if known.
    pub fn lookup_material_id(&self, material: &str) -> Option<i64> {
        let norm = normalize_material_name(material);
        self.caches.read().material_by_name.get(&norm).copied()
    }

    /// Resolves a user ID back to its username.
    pub fn user_name(&self, id: i64) -> String {
        self.caches
            .read()
            .user_name_by_id
            .get(&id)
            .cloned()
            .unwrap_or_else(|| format!("#{id}"))
    }

    /// Resolves a world ID back to its world name.
    pub fn world_name(&self, id: i64) -> String {
        self.caches
            .read()
            .world_by_id
            .get(&id)
            .cloned()
            .unwrap_or_else(|| format!("world#{id}"))
    }

    /// Resolves a material ID back to its `minecraft:...` name.
    pub fn material_name(&self, id: i64) -> String {
        self.caches
            .read()
            .material_by_id
            .get(&id)
            .cloned()
            .unwrap_or_else(|| format!("minecraft:unknown_{id}"))
    }

    /// Resolves a `co_blockdata_map` ID list to property strings (`["facing=east", ...]`).
    pub fn resolve_blockdata_props(&self, ids: &[i64]) -> Vec<String> {
        let caches = self.caches.read();
        ids.iter()
            .filter_map(|id| caches.blockdata_by_id.get(id).cloned())
            .collect()
    }

    /// Writes a batch of [`AuditRecord`]s inside a single SQLite transaction.
    pub fn write_batch(&self, records: &[AuditRecord]) -> AuditResult<usize> {
        if records.is_empty() {
            return Ok(0);
        }
        if self.read_only {
            return Err(BlockAuditError::Consumer(
                "cannot write to read-only database".to_owned(),
            ));
        }

        let mut conn = self.write_conn.lock();
        let mut caches = self.caches.write();
        let tx = conn.transaction()?;

        let mut written = 0usize;
        for record in records {
            match record {
                AuditRecord::Block {
                    time,
                    user,
                    uuid,
                    world,
                    x,
                    y,
                    z,
                    state_text,
                    data,
                    meta,
                    action,
                } => {
                    let uid = get_or_insert_user(&tx, &mut caches, *time, user, uuid.as_deref())?;
                    let wid = get_or_insert_world(&tx, &mut caches, world)?;
                    let (mat, props) = split_block_state_text(state_text);
                    let mat_id = if *action == ACTION_ENTITY_KILL {
                        get_or_insert_entity(&tx, &mut caches, &mat)?
                    } else {
                        get_or_insert_material(&tx, &mut caches, &mat)?
                    };
                    let mut bd_ids = Vec::with_capacity(props.len());
                    for prop in &props {
                        bd_ids.push(get_or_insert_blockdata(&tx, &mut caches, prop)?);
                    }
                    let bd_blob = encode_blockdata_blob(&bd_ids);

                    tx.execute(
                        "INSERT INTO co_block (time, user, wid, x, y, z, type, data, meta, blockdata, action, rolled_back)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 0)",
                        rusqlite::params![
                            time,
                            uid,
                            wid,
                            x,
                            y,
                            z,
                            mat_id,
                            data,
                            meta.as_deref(),
                            bd_blob.as_deref(),
                            action
                        ],
                    )?;
                    written += 1;
                }
                AuditRecord::Container {
                    time,
                    user,
                    uuid,
                    world,
                    x,
                    y,
                    z,
                    material,
                    amount,
                    metadata,
                    action,
                } => {
                    let uid = get_or_insert_user(&tx, &mut caches, *time, user, uuid.as_deref())?;
                    let wid = get_or_insert_world(&tx, &mut caches, world)?;
                    let mat_id = get_or_insert_material(
                        &tx,
                        &mut caches,
                        &normalize_material_name(material),
                    )?;
                    tx.execute(
                        "INSERT INTO co_container (time, user, wid, x, y, z, type, data, amount, metadata, action, rolled_back)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8, ?9, ?10, 0)",
                        rusqlite::params![
                            time,
                            uid,
                            wid,
                            x,
                            y,
                            z,
                            mat_id,
                            amount,
                            metadata.as_deref(),
                            action
                        ],
                    )?;
                    written += 1;
                }
                AuditRecord::Item {
                    time,
                    user,
                    uuid,
                    world,
                    x,
                    y,
                    z,
                    material,
                    amount,
                    data,
                    action,
                } => {
                    let uid = get_or_insert_user(&tx, &mut caches, *time, user, uuid.as_deref())?;
                    let wid = get_or_insert_world(&tx, &mut caches, world)?;
                    let mat_id = get_or_insert_material(
                        &tx,
                        &mut caches,
                        &normalize_material_name(material),
                    )?;
                    tx.execute(
                        "INSERT INTO co_item (time, user, wid, x, y, z, type, data, amount, action, rolled_back)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0)",
                        rusqlite::params![
                            time,
                            uid,
                            wid,
                            x,
                            y,
                            z,
                            mat_id,
                            data.as_deref(),
                            amount,
                            action
                        ],
                    )?;
                    written += 1;
                }
                AuditRecord::Chat {
                    time,
                    user,
                    uuid,
                    world,
                    x,
                    y,
                    z,
                    message,
                } => {
                    let uid = get_or_insert_user(&tx, &mut caches, *time, user, uuid.as_deref())?;
                    let wid = get_or_insert_world(&tx, &mut caches, world)?;
                    tx.execute(
                        "INSERT INTO co_chat (time, user, wid, x, y, z, message)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        rusqlite::params![time, uid, wid, x, y, z, message],
                    )?;
                    written += 1;
                }
                AuditRecord::Command {
                    time,
                    user,
                    uuid,
                    world,
                    x,
                    y,
                    z,
                    message,
                } => {
                    let uid = get_or_insert_user(&tx, &mut caches, *time, user, uuid.as_deref())?;
                    let wid = get_or_insert_world(&tx, &mut caches, world)?;
                    tx.execute(
                        "INSERT INTO co_command (time, user, wid, x, y, z, message)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        rusqlite::params![time, uid, wid, x, y, z, message],
                    )?;
                    written += 1;
                }
                AuditRecord::Session {
                    time,
                    user,
                    uuid,
                    world,
                    x,
                    y,
                    z,
                    action,
                } => {
                    let uid = get_or_insert_user(&tx, &mut caches, *time, user, uuid.as_deref())?;
                    let wid = get_or_insert_world(&tx, &mut caches, world)?;
                    tx.execute(
                        "INSERT INTO co_session (time, user, wid, x, y, z, action)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        rusqlite::params![time, uid, wid, x, y, z, action],
                    )?;
                    written += 1;
                }
                AuditRecord::Sign {
                    time,
                    user,
                    uuid,
                    world,
                    x,
                    y,
                    z,
                    action,
                    face,
                    lines,
                } => {
                    let uid = get_or_insert_user(&tx, &mut caches, *time, user, uuid.as_deref())?;
                    let wid = get_or_insert_world(&tx, &mut caches, world)?;
                    tx.execute(
                        "INSERT INTO co_sign (time, user, wid, x, y, z, action, color, color_secondary, data, waxed, face, line_1, line_2, line_3, line_4, line_5, line_6, line_7, line_8)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, 0, 0, 0, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                        rusqlite::params![
                            time,
                            uid,
                            wid,
                            x,
                            y,
                            z,
                            action,
                            face,
                            &lines[0],
                            &lines[1],
                            &lines[2],
                            &lines[3],
                            &lines[4],
                            &lines[5],
                            &lines[6],
                            &lines[7],
                        ],
                    )?;
                    written += 1;
                }
            }
        }

        tx.commit()?;
        Ok(written)
    }

    /// Inspects all block, container, and sign history at an exact `(world, x, y, z)` coordinate.
    pub fn inspect_block(
        &self,
        world: &str,
        x: i32,
        y: i32,
        z: i32,
        limit: usize,
    ) -> AuditResult<Vec<AuditRow>> {
        let Some(wid) = self.lookup_world_id(world) else {
            return Ok(Vec::new());
        };
        let cap = i64::try_from(limit.clamp(1, 500)).unwrap_or(500);
        let conn = self.write_conn.lock();
        let caches = self.caches.read();

        let mut rows = Vec::new();

        // 1. co_block entries at (wid, x, y, z)
        {
            let mut stmt = conn.prepare(
                "SELECT time, user, wid, x, y, z, type, blockdata, action, rolled_back
                 FROM co_block
                 WHERE wid = ?1 AND x = ?2 AND y = ?3 AND z = ?4
                 ORDER BY time DESC, rowid DESC
                 LIMIT ?5",
            )?;
            let mut query_rows = stmt.query(rusqlite::params![wid, x, y, z, cap])?;
            while let Some(row) = query_rows.next()? {
                rows.push(decode_block_audit_row(row, &caches)?);
            }
        }

        // 2. co_container entries at (wid, x, y, z)
        {
            let mut stmt = conn.prepare(
                "SELECT time, user, wid, x, y, z, type, amount, action, rolled_back
                 FROM co_container
                 WHERE wid = ?1 AND x = ?2 AND y = ?3 AND z = ?4
                 ORDER BY time DESC, rowid DESC
                 LIMIT ?5",
            )?;
            let mut query_rows = stmt.query(rusqlite::params![wid, x, y, z, cap])?;
            while let Some(row) = query_rows.next()? {
                rows.push(decode_container_audit_row(row, &caches)?);
            }
        }

        // 3. co_sign entries at (wid, x, y, z)
        {
            let mut stmt = conn.prepare(
                "SELECT time, user, wid, x, y, z, action, line_1, line_2, line_3, line_4, line_5, line_6, line_7, line_8
                 FROM co_sign
                 WHERE wid = ?1 AND x = ?2 AND y = ?3 AND z = ?4
                 ORDER BY time DESC, rowid DESC
                 LIMIT ?5",
            )?;
            let mut query_rows = stmt.query(rusqlite::params![wid, x, y, z, cap])?;
            while let Some(row) = query_rows.next()? {
                rows.push(decode_sign_audit_row(row, &caches)?);
            }
        }

        rows.sort_by_key(|a| std::cmp::Reverse(a.time));
        rows.truncate(limit.clamp(1, 500));
        Ok(rows)
    }

    /// Executes a generalized CoreProtect lookup query across the target action table.
    pub fn lookup(&self, query: &LookupQuery) -> AuditResult<LookupResult> {
        let conn = self.write_conn.lock();
        let caches = self.caches.read();

        let action = query.action.unwrap_or(ActionFilter::Block);
        let limit = query.limit.clamp(1, 2_000);

        // Resolve user IDs if users were specified. If users were requested and none exist, 0 results.
        let user_ids = resolve_user_ids(&caches, &query.users);
        if !query.users.is_empty() && user_ids.is_empty() {
            return Ok(LookupResult {
                total_count: 0,
                rows: Vec::new(),
            });
        }
        let excluded_user_ids = resolve_user_ids(&caches, &query.excluded_users);

        // Resolve spatial world ID if specified.
        let world_id = match query.spatial.as_ref().and_then(|s| s.world.as_deref()) {
            Some(w) => match caches.world_by_name.get(w).copied() {
                Some(id) => Some(id),
                None => {
                    return Ok(LookupResult {
                        total_count: 0,
                        rows: Vec::new(),
                    });
                }
            },
            None => None,
        };

        // Resolve material IDs (or entity IDs for kills).
        let is_kill = matches!(action, ActionFilter::Kill);
        let inc_mat_ids = if is_kill {
            resolve_entity_ids(&caches, &query.included_materials)
        } else {
            resolve_material_ids(&caches, &query.included_materials)
        };
        if !query.included_materials.is_empty() && inc_mat_ids.is_empty() {
            return Ok(LookupResult {
                total_count: 0,
                rows: Vec::new(),
            });
        }
        let exc_mat_ids = if is_kill {
            resolve_entity_ids(&caches, &query.excluded_materials)
        } else {
            resolve_material_ids(&caches, &query.excluded_materials)
        };

        let mut clauses: Vec<String> = Vec::new();
        let mut params: Vec<SqlValue> = Vec::new();

        if let Some(tr) = query.time {
            clauses.push("time >= ?".to_owned());
            params.push(SqlValue::Integer(tr.min_time));
            if let Some(max_t) = tr.max_time {
                clauses.push("time <= ?".to_owned());
                params.push(SqlValue::Integer(max_t));
            }
        }

        let is_username_table = matches!(action, ActionFilter::Username);

        if !is_username_table {
            push_in_clause("user", &user_ids, false, &mut clauses, &mut params);
            push_in_clause("user", &excluded_user_ids, true, &mut clauses, &mut params);

            if let Some(wid) = world_id {
                clauses.push("wid = ?".to_owned());
                params.push(SqlValue::Integer(wid));
            }
            if let Some((cx, cy, cz, r)) = query.spatial.as_ref().and_then(|s| s.center_radius) {
                clauses.push("x >= ? AND x <= ? AND y >= ? AND y <= ? AND z >= ? AND z <= ?".to_owned());
                params.push(SqlValue::Integer(i64::from(cx) - i64::from(r)));
                params.push(SqlValue::Integer(i64::from(cx) + i64::from(r)));
                params.push(SqlValue::Integer(i64::from(cy) - i64::from(r)));
                params.push(SqlValue::Integer(i64::from(cy) + i64::from(r)));
                params.push(SqlValue::Integer(i64::from(cz) - i64::from(r)));
                params.push(SqlValue::Integer(i64::from(cz) + i64::from(r)));
            }
        } else if !query.users.is_empty() {
            let placeholders = vec!["?"; query.users.len()].join(",");
            clauses.push(format!("LOWER(user) IN ({placeholders})"));
            for u in &query.users {
                params.push(SqlValue::Text(u.to_ascii_lowercase()));
            }
        }

        let table = match action {
            ActionFilter::Block
            | ActionFilter::BlockPlace
            | ActionFilter::BlockBreak
            | ActionFilter::Click
            | ActionFilter::Kill => {
                match action {
                    ActionFilter::Block => {
                        if query.action.is_some() {
                            clauses.push("action IN (0, 1)".to_owned());
                        }
                    }
                    ActionFilter::BlockPlace => clauses.push(format!("action = {ACTION_BLOCK_PLACE}")),
                    ActionFilter::BlockBreak => clauses.push(format!("action = {ACTION_BLOCK_BREAK}")),
                    ActionFilter::Click => clauses.push(format!("action = {ACTION_BLOCK_INTERACT}")),
                    ActionFilter::Kill => clauses.push(format!("action = {ACTION_ENTITY_KILL}")),
                    _ => {}
                }
                push_in_clause("type", &inc_mat_ids, false, &mut clauses, &mut params);
                push_in_clause("type", &exc_mat_ids, true, &mut clauses, &mut params);
                "co_block"
            }
            ActionFilter::Container | ActionFilter::ContainerAdd | ActionFilter::ContainerRemove => {
                match action {
                    ActionFilter::ContainerAdd => {
                        clauses.push(format!("action = {ACTION_CONTAINER_ADD}"));
                    }
                    ActionFilter::ContainerRemove => {
                        clauses.push(format!("action = {ACTION_CONTAINER_REMOVE}"));
                    }
                    _ => {}
                }
                push_in_clause("type", &inc_mat_ids, false, &mut clauses, &mut params);
                push_in_clause("type", &exc_mat_ids, true, &mut clauses, &mut params);
                "co_container"
            }
            ActionFilter::Item | ActionFilter::ItemPickup | ActionFilter::ItemDrop => {
                match action {
                    ActionFilter::ItemPickup => {
                        clauses.push(format!("action = {ACTION_ITEM_PICKUP}"));
                    }
                    ActionFilter::ItemDrop => {
                        clauses.push(format!("action = {ACTION_ITEM_DROP}"));
                    }
                    _ => {}
                }
                push_in_clause("type", &inc_mat_ids, false, &mut clauses, &mut params);
                push_in_clause("type", &exc_mat_ids, true, &mut clauses, &mut params);
                "co_item"
            }
            ActionFilter::Chat => "co_chat",
            ActionFilter::Command => "co_command",
            ActionFilter::Session | ActionFilter::SessionLogin | ActionFilter::SessionLogout => {
                match action {
                    ActionFilter::SessionLogin => {
                        clauses.push(format!("action = {ACTION_SESSION_LOGIN}"));
                    }
                    ActionFilter::SessionLogout => {
                        clauses.push(format!("action = {ACTION_SESSION_LOGOUT}"));
                    }
                    _ => {}
                }
                "co_session"
            }
            ActionFilter::Sign => "co_sign",
            ActionFilter::Username => "co_username_log",
        };

        let where_sql = if clauses.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", clauses.join(" AND "))
        };

        let count_sql = format!("SELECT COUNT(*) FROM {table}{where_sql}");
        let total_i64: i64 =
            conn.query_row(&count_sql, params_from_iter(params.iter()), |row| row.get(0))?;
        let total_count = usize::try_from(total_i64).unwrap_or(0);

        if query.count_only || total_count == 0 {
            return Ok(LookupResult {
                total_count,
                rows: Vec::new(),
            });
        }

        let mut fetch_params = params;
        fetch_params.push(SqlValue::Integer(i64::try_from(limit).unwrap_or(500)));

        let mut out_rows = Vec::new();
        match table {
            "co_block" => {
                let sql = format!(
                    "SELECT time, user, wid, x, y, z, type, blockdata, action, rolled_back
                     FROM co_block{where_sql}
                     ORDER BY time DESC, rowid DESC
                     LIMIT ?"
                );
                let mut stmt = conn.prepare(&sql)?;
                let mut q = stmt.query(params_from_iter(fetch_params.iter()))?;
                while let Some(row) = q.next()? {
                    out_rows.push(decode_block_audit_row(row, &caches)?);
                }
            }
            "co_container" => {
                let sql = format!(
                    "SELECT time, user, wid, x, y, z, type, amount, action, rolled_back
                     FROM co_container{where_sql}
                     ORDER BY time DESC, rowid DESC
                     LIMIT ?"
                );
                let mut stmt = conn.prepare(&sql)?;
                let mut q = stmt.query(params_from_iter(fetch_params.iter()))?;
                while let Some(row) = q.next()? {
                    out_rows.push(decode_container_audit_row(row, &caches)?);
                }
            }
            "co_item" => {
                let sql = format!(
                    "SELECT time, user, wid, x, y, z, type, amount, action, rolled_back
                     FROM co_item{where_sql}
                     ORDER BY time DESC, rowid DESC
                     LIMIT ?"
                );
                let mut stmt = conn.prepare(&sql)?;
                let mut q = stmt.query(params_from_iter(fetch_params.iter()))?;
                while let Some(row) = q.next()? {
                    let time: i64 = row.get(0)?;
                    let uid: i64 = row.get(1)?;
                    let wid: i64 = row.get(2)?;
                    let x: i32 = row.get(3)?;
                    let y: i32 = row.get(4)?;
                    let z: i32 = row.get(5)?;
                    let mat_id: i64 = row.get(6)?;
                    let amount: i32 = row.get(7)?;
                    let act: i32 = row.get(8)?;
                    let rb: i32 = row.get(9)?;
                    let verb = match act {
                        ACTION_ITEM_DROP => "dropped",
                        ACTION_ITEM_PICKUP => "picked up",
                        0 => "removed",
                        1 => "added",
                        _ => "moved",
                    };
                    out_rows.push(AuditRow {
                        category: "item".to_owned(),
                        time,
                        user: cache_user_name(&caches, uid),
                        world: cache_world_name(&caches, wid),
                        x,
                        y,
                        z,
                        target: cache_material_name(&caches, mat_id),
                        blockdata: None,
                        action: act,
                        action_verb: verb.to_owned(),
                        amount,
                        rolled_back: rb != 0,
                    });
                }
            }
            "co_chat" | "co_command" => {
                let is_cmd = table == "co_command";
                let sql = format!(
                    "SELECT time, user, wid, x, y, z, message
                     FROM {table}{where_sql}
                     ORDER BY time DESC, rowid DESC
                     LIMIT ?"
                );
                let mut stmt = conn.prepare(&sql)?;
                let mut q = stmt.query(params_from_iter(fetch_params.iter()))?;
                while let Some(row) = q.next()? {
                    let time: i64 = row.get(0)?;
                    let uid: i64 = row.get(1)?;
                    let wid: i64 = row.get(2)?;
                    let x: i32 = row.get(3)?;
                    let y: i32 = row.get(4)?;
                    let z: i32 = row.get(5)?;
                    let message: String = row.get(6)?;
                    out_rows.push(AuditRow {
                        category: if is_cmd { "command" } else { "chat" }.to_owned(),
                        time,
                        user: cache_user_name(&caches, uid),
                        world: cache_world_name(&caches, wid),
                        x,
                        y,
                        z,
                        target: message,
                        blockdata: None,
                        action: 0,
                        action_verb: if is_cmd { "ran" } else { "said" }.to_owned(),
                        amount: 1,
                        rolled_back: false,
                    });
                }
            }
            "co_session" => {
                let sql = format!(
                    "SELECT time, user, wid, x, y, z, action
                     FROM co_session{where_sql}
                     ORDER BY time DESC, rowid DESC
                     LIMIT ?"
                );
                let mut stmt = conn.prepare(&sql)?;
                let mut q = stmt.query(params_from_iter(fetch_params.iter()))?;
                while let Some(row) = q.next()? {
                    let time: i64 = row.get(0)?;
                    let uid: i64 = row.get(1)?;
                    let wid: i64 = row.get(2)?;
                    let x: i32 = row.get(3)?;
                    let y: i32 = row.get(4)?;
                    let z: i32 = row.get(5)?;
                    let act: i32 = row.get(6)?;
                    let verb = if act == ACTION_SESSION_LOGIN {
                        "logged in"
                    } else {
                        "logged out"
                    };
                    out_rows.push(AuditRow {
                        category: "session".to_owned(),
                        time,
                        user: cache_user_name(&caches, uid),
                        world: cache_world_name(&caches, wid),
                        x,
                        y,
                        z,
                        target: String::new(),
                        blockdata: None,
                        action: act,
                        action_verb: verb.to_owned(),
                        amount: 1,
                        rolled_back: false,
                    });
                }
            }
            "co_sign" => {
                let sql = format!(
                    "SELECT time, user, wid, x, y, z, action, line_1, line_2, line_3, line_4, line_5, line_6, line_7, line_8
                     FROM co_sign{where_sql}
                     ORDER BY time DESC, rowid DESC
                     LIMIT ?"
                );
                let mut stmt = conn.prepare(&sql)?;
                let mut q = stmt.query(params_from_iter(fetch_params.iter()))?;
                while let Some(row) = q.next()? {
                    out_rows.push(decode_sign_audit_row(row, &caches)?);
                }
            }
            "co_username_log" => {
                let sql = format!(
                    "SELECT time, uuid, user
                     FROM co_username_log{where_sql}
                     ORDER BY time DESC, id DESC
                     LIMIT ?"
                );
                let mut stmt = conn.prepare(&sql)?;
                let mut q = stmt.query(params_from_iter(fetch_params.iter()))?;
                while let Some(row) = q.next()? {
                    let time: i64 = row.get(0)?;
                    let uuid_str: String = row.get(1)?;
                    let user: String = row.get(2)?;
                    out_rows.push(AuditRow {
                        category: "username".to_owned(),
                        time,
                        user,
                        world: String::new(),
                        x: 0,
                        y: 0,
                        z: 0,
                        target: uuid_str,
                        blockdata: None,
                        action: 0,
                        action_verb: "logged in as".to_owned(),
                        amount: 1,
                        rolled_back: false,
                    });
                }
            }
            _ => {}
        }

        Ok(LookupResult {
            total_count,
            rows: out_rows,
        })
    }

    /// Queries `co_block` rows eligible for rollback (`is_restore = false`) or restore (`is_restore = true`).
    ///
    /// Rollback orders newest-first (`time DESC, rowid DESC`) and selects `rolled_back = 0`.
    /// Restore orders oldest-first (`time ASC, rowid ASC`) and selects `rolled_back = 1`.
    pub fn query_rollback_blocks(
        &self,
        query: &LookupQuery,
        is_restore: bool,
    ) -> AuditResult<Vec<RollbackBlockEntry>> {
        let conn = self.write_conn.lock();
        let caches = self.caches.read();

        let user_ids = resolve_user_ids(&caches, &query.users);
        if !query.users.is_empty() && user_ids.is_empty() {
            return Ok(Vec::new());
        }
        let excluded_user_ids = resolve_user_ids(&caches, &query.excluded_users);

        let world_id = match query.spatial.as_ref().and_then(|s| s.world.as_deref()) {
            Some(w) => match caches.world_by_name.get(w).copied() {
                Some(id) => Some(id),
                None => return Ok(Vec::new()),
            },
            None => None,
        };

        let inc_mat_ids = resolve_material_ids(&caches, &query.included_materials);
        if !query.included_materials.is_empty() && inc_mat_ids.is_empty() {
            return Ok(Vec::new());
        }
        let exc_mat_ids = resolve_material_ids(&caches, &query.excluded_materials);

        let mut clauses: Vec<String> = Vec::new();
        let mut params: Vec<SqlValue> = Vec::new();

        let target_rb = if is_restore {
            ROLLED_BACK_YES
        } else {
            ROLLED_BACK_NO
        };
        clauses.push("rolled_back = ?".to_owned());
        params.push(SqlValue::Integer(i64::from(target_rb)));

        match query.action {
            Some(ActionFilter::BlockPlace) => {
                clauses.push(format!("action = {ACTION_BLOCK_PLACE}"));
            }
            Some(ActionFilter::BlockBreak) => {
                clauses.push(format!("action = {ACTION_BLOCK_BREAK}"));
            }
            _ => {
                clauses.push("action IN (0, 1)".to_owned());
            }
        }

        if let Some(tr) = query.time {
            clauses.push("time >= ?".to_owned());
            params.push(SqlValue::Integer(tr.min_time));
            if let Some(max_t) = tr.max_time {
                clauses.push("time <= ?".to_owned());
                params.push(SqlValue::Integer(max_t));
            }
        }

        push_in_clause("user", &user_ids, false, &mut clauses, &mut params);
        push_in_clause("user", &excluded_user_ids, true, &mut clauses, &mut params);
        push_in_clause("type", &inc_mat_ids, false, &mut clauses, &mut params);
        push_in_clause("type", &exc_mat_ids, true, &mut clauses, &mut params);

        if let Some(wid) = world_id {
            clauses.push("wid = ?".to_owned());
            params.push(SqlValue::Integer(wid));
        }
        if let Some((cx, cy, cz, r)) = query.spatial.as_ref().and_then(|s| s.center_radius) {
            clauses.push("x >= ? AND x <= ? AND y >= ? AND y <= ? AND z >= ? AND z <= ?".to_owned());
            params.push(SqlValue::Integer(i64::from(cx) - i64::from(r)));
            params.push(SqlValue::Integer(i64::from(cx) + i64::from(r)));
            params.push(SqlValue::Integer(i64::from(cy) - i64::from(r)));
            params.push(SqlValue::Integer(i64::from(cy) + i64::from(r)));
            params.push(SqlValue::Integer(i64::from(cz) - i64::from(r)));
            params.push(SqlValue::Integer(i64::from(cz) + i64::from(r)));
        }

        let order = if is_restore {
            "time ASC, rowid ASC"
        } else {
            "time DESC, rowid DESC"
        };
        let cap = i64::try_from(query.limit.clamp(1, 250_000)).unwrap_or(250_000);
        params.push(SqlValue::Integer(cap));

        let sql = format!(
            "SELECT rowid, time, wid, x, y, z, type, blockdata, action, rolled_back
             FROM co_block
             WHERE {}
             ORDER BY {order}
             LIMIT ?",
            clauses.join(" AND ")
        );

        let mut stmt = conn.prepare(&sql)?;
        let mut q = stmt.query(params_from_iter(params.iter()))?;
        let mut entries = Vec::new();
        while let Some(row) = q.next()? {
            let rowid: i64 = row.get(0)?;
            let time: i64 = row.get(1)?;
            let wid: i64 = row.get(2)?;
            let x: i32 = row.get(3)?;
            let y: i32 = row.get(4)?;
            let z: i32 = row.get(5)?;
            let mat_id: i64 = row.get(6)?;
            let bd_bytes = extract_blob_bytes(row.get_ref(7)?);
            let bd_ids = bd_bytes
                .as_deref()
                .map(decode_blockdata_blob)
                .unwrap_or_default();
            let properties: Vec<String> = bd_ids
                .iter()
                .filter_map(|id| caches.blockdata_by_id.get(id).cloned())
                .collect();
            let action: i32 = row.get(8)?;
            let rolled_back: i32 = row.get(9)?;

            entries.push(RollbackBlockEntry {
                rowid,
                time,
                world: cache_world_name(&caches, wid),
                x,
                y,
                z,
                material: cache_material_name(&caches, mat_id),
                properties,
                action,
                rolled_back,
            });
        }

        Ok(entries)
    }

    /// Marks the given `co_block` `rowid`s with `rolled_back` (`1` = rolled back, `0` = active).
    pub fn mark_rolled_back(&self, rowids: &[i64], rolled_back: i32) -> AuditResult<usize> {
        if rowids.is_empty() {
            return Ok(0);
        }
        if self.read_only {
            return Err(BlockAuditError::Rollback(
                "cannot update rolled_back in read-only database".to_owned(),
            ));
        }

        let mut conn = self.write_conn.lock();
        let tx = conn.transaction()?;
        let mut updated = 0usize;
        {
            let mut stmt =
                tx.prepare("UPDATE co_block SET rolled_back = ?1 WHERE rowid = ?2")?;
            for &rowid in rowids {
                updated += stmt.execute(rusqlite::params![rolled_back, rowid])?;
            }
        }
        tx.commit()?;
        Ok(updated)
    }

    /// Purges all audit rows older than `cutoff_epoch_sec` across CoreProtect tables.
    pub fn purge_older_than(
        &self,
        cutoff_epoch_sec: i64,
        world_filter: Option<&str>,
    ) -> AuditResult<PurgeStats> {
        if self.read_only {
            return Err(BlockAuditError::Consumer(
                "cannot purge read-only database".to_owned(),
            ));
        }

        let wid = match world_filter {
            Some(w) => match self.lookup_world_id(w) {
                Some(id) => Some(id),
                None => return Ok(PurgeStats::default()),
            },
            None => None,
        };

        let mut conn = self.write_conn.lock();
        let tx = conn.transaction()?;
        let mut stats = PurgeStats::default();

        let delete_table = |tx: &rusqlite::Transaction<'_>, table: &str, has_wid: bool| -> AuditResult<usize> {
            let count = if let (Some(w), true) = (wid, has_wid) {
                tx.execute(
                    &format!("DELETE FROM {table} WHERE time < ?1 AND wid = ?2"),
                    rusqlite::params![cutoff_epoch_sec, w],
                )?
            } else {
                tx.execute(
                    &format!("DELETE FROM {table} WHERE time < ?1"),
                    rusqlite::params![cutoff_epoch_sec],
                )?
            };
            Ok(count)
        };

        stats.block_deleted = delete_table(&tx, "co_block", true)?;
        stats.container_deleted = delete_table(&tx, "co_container", true)?;
        stats.chat_deleted = delete_table(&tx, "co_chat", true)?;
        stats.command_deleted = delete_table(&tx, "co_command", true)?;
        stats.session_deleted = delete_table(&tx, "co_session", true)?;
        stats.sign_deleted = delete_table(&tx, "co_sign", true)?;
        stats.item_deleted = delete_table(&tx, "co_item", true)?;
        if wid.is_none() {
            stats.entity_deleted = delete_table(&tx, "co_entity", false)?;
        }

        stats.total_deleted = stats.block_deleted
            + stats.container_deleted
            + stats.chat_deleted
            + stats.command_deleted
            + stats.session_deleted
            + stats.sign_deleted
            + stats.item_deleted
            + stats.entity_deleted;

        tx.commit()?;
        Ok(stats)
    }

    /// Collects live database table counts and metadata for `/co status`.
    pub fn stats(&self) -> AuditResult<DbStats> {
        let conn = self.write_conn.lock();
        let count_of = |table: &str| -> i64 {
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap_or(0)
        };
        let schema_version: String = conn
            .query_row(
                "SELECT version FROM co_version ORDER BY time DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .unwrap_or_else(|_| "unknown".to_owned());
        let file_bytes = fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);

        Ok(DbStats {
            block_rows: count_of("co_block"),
            container_rows: count_of("co_container"),
            chat_rows: count_of("co_chat"),
            command_rows: count_of("co_command"),
            session_rows: count_of("co_session"),
            sign_rows: count_of("co_sign"),
            item_rows: count_of("co_item"),
            user_rows: count_of("co_user"),
            world_rows: count_of("co_world"),
            material_rows: count_of("co_material_map"),
            blockdata_rows: count_of("co_blockdata_map"),
            schema_version,
            file_bytes,
        })
    }

    /// Splits a mixed `e:` exclude list into `(excluded_users, excluded_materials)` using live caches.
    pub fn classify_excludes(&self, raw_excludes: &[String]) -> (Vec<String>, Vec<String>) {
        let caches = self.caches.read();
        let mut users = Vec::new();
        let mut materials = Vec::new();
        for item in raw_excludes {
            let lower = item.to_ascii_lowercase();
            let norm_mat = normalize_material_name(item);
            let is_known_mat = caches.material_by_name.contains_key(&norm_mat)
                || caches.entity_by_name.contains_key(&norm_mat);
            let is_known_user = caches.user_by_lower.contains_key(&lower);
            if is_known_user && !is_known_mat {
                users.push(item.clone());
            } else if is_known_mat && !is_known_user {
                materials.push(norm_mat);
            } else if item.starts_with('#') {
                users.push(item.clone());
            } else {
                // Unknown to both caches: add as material and user so neither leaks through.
                materials.push(norm_mat);
                users.push(item.clone());
            }
        }
        (users, materials)
    }

    /// Resolves a [`RadiusSpec`] into a [`SpatialFilter`] given optional sender location & config limits.
    pub fn resolve_spatial(
        radius: Option<&RadiusSpec>,
        sender_world: Option<&str>,
        sender_pos: Option<(i32, i32, i32)>,
        default_radius: i32,
        max_radius: i32,
        require_radius: bool,
    ) -> AuditResult<Option<SpatialFilter>> {
        match radius {
            Some(RadiusSpec::Global) => Ok(None),
            Some(RadiusSpec::CurrentWorld) => {
                let world = sender_world.ok_or_else(|| {
                    BlockAuditError::InvalidQuery(
                        "Cannot use r:#world from console; specify a world name or r:#global."
                            .to_owned(),
                    )
                })?;
                Ok(Some(SpatialFilter {
                    world: Some(world.to_owned()),
                    center_radius: None,
                }))
            }
            Some(RadiusSpec::World(w)) => Ok(Some(SpatialFilter {
                world: Some(w.clone()),
                center_radius: None,
            })),
            Some(RadiusSpec::Blocks(r)) => {
                if max_radius > 0 && *r > max_radius {
                    return Err(BlockAuditError::InvalidQuery(format!(
                        "The maximum radius is {max_radius}. Use r:#global for global scope."
                    )));
                }
                let (Some(world), Some((cx, cy, cz))) = (sender_world, sender_pos) else {
                    return Err(BlockAuditError::InvalidQuery(
                        "Numeric radius requires an in-game position; use r:#global or r:<world>."
                            .to_owned(),
                    ));
                };
                Ok(Some(SpatialFilter {
                    world: Some(world.to_owned()),
                    center_radius: Some((cx, cy, cz, *r)),
                }))
            }
            None => {
                if require_radius {
                    if default_radius > 0
                        && let (Some(world), Some((cx, cy, cz))) = (sender_world, sender_pos)
                    {
                        return Ok(Some(SpatialFilter {
                            world: Some(world.to_owned()),
                            center_radius: Some((cx, cy, cz, default_radius)),
                        }));
                    }
                    return Err(BlockAuditError::InvalidQuery(
                        "You did not specify a radius (e.g. r:10 or r:#global).".to_owned(),
                    ));
                }
                Ok(None)
            }
        }
    }
}

fn load_caches_from_conn(conn: &Connection) -> AuditResult<IdCaches> {
    let mut c = IdCaches::default();

    // co_user
    if let Ok(mut stmt) = conn.prepare("SELECT id, user, uuid FROM co_user")
        && let Ok(mut rows) = stmt.query([])
    {
        while let Ok(Some(row)) = rows.next() {
            let id: i64 = row.get(0)?;
            let user: String = row.get(1)?;
            let uuid: Option<String> = row.get(2)?;
            c.user_by_lower.insert(user.to_ascii_lowercase(), id);
            c.user_name_by_id.insert(id, user.clone());
            if let Some(u) = uuid {
                c.user_by_uuid.insert(u, (id, user));
            }
        }
    }

    // co_world
    if let Ok(mut stmt) = conn.prepare("SELECT id, world FROM co_world")
        && let Ok(mut rows) = stmt.query([])
    {
        while let Ok(Some(row)) = rows.next() {
            let id: i64 = row.get(0)?;
            let world: String = row.get(1)?;
            c.world_by_name.insert(world.clone(), id);
            c.world_by_id.insert(id, world);
            if id >= c.next_world_id {
                c.next_world_id = id + 1;
            }
        }
    }
    c.next_world_id = c.next_world_id.max(1);

    // co_material_map
    if let Ok(mut stmt) = conn.prepare("SELECT id, material FROM co_material_map")
        && let Ok(mut rows) = stmt.query([])
    {
        while let Ok(Some(row)) = rows.next() {
            let id: i64 = row.get(0)?;
            let mat: String = row.get(1)?;
            c.material_by_name.insert(mat.clone(), id);
            c.material_by_id.insert(id, mat);
            if id >= c.next_material_id {
                c.next_material_id = id + 1;
            }
        }
    }
    c.next_material_id = c.next_material_id.max(1);

    // co_blockdata_map
    if let Ok(mut stmt) = conn.prepare("SELECT id, data FROM co_blockdata_map")
        && let Ok(mut rows) = stmt.query([])
    {
        while let Ok(Some(row)) = rows.next() {
            let id: i64 = row.get(0)?;
            let prop: String = row.get(1)?;
            c.blockdata_by_prop.insert(prop.clone(), id);
            c.blockdata_by_id.insert(id, prop);
            if id >= c.next_blockdata_id {
                c.next_blockdata_id = id + 1;
            }
        }
    }
    c.next_blockdata_id = c.next_blockdata_id.max(1);

    // co_entity_map
    if let Ok(mut stmt) = conn.prepare("SELECT id, entity FROM co_entity_map")
        && let Ok(mut rows) = stmt.query([])
    {
        while let Ok(Some(row)) = rows.next() {
            let id: i64 = row.get(0)?;
            let ent: String = row.get(1)?;
            c.entity_by_name.insert(ent.clone(), id);
            c.entity_by_id.insert(id, ent);
            if id >= c.next_entity_id {
                c.next_entity_id = id + 1;
            }
        }
    }
    c.next_entity_id = c.next_entity_id.max(1);

    Ok(c)
}

fn get_or_insert_user(
    tx: &rusqlite::Transaction<'_>,
    caches: &mut IdCaches,
    time: i64,
    user: &str,
    uuid: Option<&str>,
) -> AuditResult<i64> {
    if let Some(u) = uuid
        && let Some((id, prev_name)) = caches.user_by_uuid.get(u).cloned()
    {
        if !prev_name.eq_ignore_ascii_case(user) {
            // Player changed username: update co_user and record in co_username_log.
            tx.execute(
                "UPDATE co_user SET user = ?1 WHERE id = ?2",
                rusqlite::params![user, id],
            )?;
            tx.execute(
                "INSERT INTO co_username_log (time, uuid, user) VALUES (?1, ?2, ?3)",
                rusqlite::params![time, u, user],
            )?;
            caches.user_by_lower.remove(&prev_name.to_ascii_lowercase());
            caches.user_by_lower.insert(user.to_ascii_lowercase(), id);
            caches.user_name_by_id.insert(id, user.to_owned());
            caches.user_by_uuid.insert(u.to_owned(), (id, user.to_owned()));
        }
        return Ok(id);
    }

    let lower = user.to_ascii_lowercase();
    if let Some(&id) = caches.user_by_lower.get(&lower) {
        if let Some(u) = uuid
            && !caches.user_by_uuid.contains_key(u)
        {
            tx.execute(
                "UPDATE co_user SET uuid = ?1 WHERE id = ?2 AND uuid IS NULL",
                rusqlite::params![u, id],
            )?;
            caches.user_by_uuid.insert(u.to_owned(), (id, user.to_owned()));
        }
        return Ok(id);
    }

    tx.execute(
        "INSERT INTO co_user (time, user, uuid) VALUES (?1, ?2, ?3)",
        rusqlite::params![time, user, uuid],
    )?;
    let id = tx.last_insert_rowid();
    if let Some(u) = uuid {
        tx.execute(
            "INSERT INTO co_username_log (time, uuid, user) VALUES (?1, ?2, ?3)",
            rusqlite::params![time, u, user],
        )?;
        caches.user_by_uuid.insert(u.to_owned(), (id, user.to_owned()));
    }
    caches.user_by_lower.insert(lower, id);
    caches.user_name_by_id.insert(id, user.to_owned());
    Ok(id)
}

fn get_or_insert_world(
    tx: &rusqlite::Transaction<'_>,
    caches: &mut IdCaches,
    world: &str,
) -> AuditResult<i64> {
    if let Some(&id) = caches.world_by_name.get(world) {
        return Ok(id);
    }
    let id = caches.next_world_id;
    caches.next_world_id += 1;
    tx.execute(
        "INSERT INTO co_world (id, world) VALUES (?1, ?2)",
        rusqlite::params![id, world],
    )?;
    caches.world_by_name.insert(world.to_owned(), id);
    caches.world_by_id.insert(id, world.to_owned());
    Ok(id)
}

fn get_or_insert_material(
    tx: &rusqlite::Transaction<'_>,
    caches: &mut IdCaches,
    material: &str,
) -> AuditResult<i64> {
    let norm = normalize_material_name(material);
    if let Some(&id) = caches.material_by_name.get(&norm) {
        return Ok(id);
    }
    let id = caches.next_material_id;
    caches.next_material_id += 1;
    tx.execute(
        "INSERT INTO co_material_map (id, material) VALUES (?1, ?2)",
        rusqlite::params![id, &norm],
    )?;
    caches.material_by_name.insert(norm.clone(), id);
    caches.material_by_id.insert(id, norm);
    Ok(id)
}

fn get_or_insert_blockdata(
    tx: &rusqlite::Transaction<'_>,
    caches: &mut IdCaches,
    prop: &str,
) -> AuditResult<i64> {
    if let Some(&id) = caches.blockdata_by_prop.get(prop) {
        return Ok(id);
    }
    let id = caches.next_blockdata_id;
    caches.next_blockdata_id += 1;
    tx.execute(
        "INSERT INTO co_blockdata_map (id, data) VALUES (?1, ?2)",
        rusqlite::params![id, prop],
    )?;
    caches.blockdata_by_prop.insert(prop.to_owned(), id);
    caches.blockdata_by_id.insert(id, prop.to_owned());
    Ok(id)
}

fn get_or_insert_entity(
    tx: &rusqlite::Transaction<'_>,
    caches: &mut IdCaches,
    entity: &str,
) -> AuditResult<i64> {
    let norm = normalize_material_name(entity);
    if let Some(&id) = caches.entity_by_name.get(&norm) {
        return Ok(id);
    }
    let id = caches.next_entity_id;
    caches.next_entity_id += 1;
    tx.execute(
        "INSERT INTO co_entity_map (id, entity) VALUES (?1, ?2)",
        rusqlite::params![id, &norm],
    )?;
    caches.entity_by_name.insert(norm.clone(), id);
    caches.entity_by_id.insert(id, norm);
    Ok(id)
}

fn resolve_user_ids(caches: &IdCaches, users: &[String]) -> Vec<i64> {
    users
        .iter()
        .filter_map(|u| caches.user_by_lower.get(&u.to_ascii_lowercase()).copied())
        .collect()
}

fn resolve_material_ids(caches: &IdCaches, mats: &[String]) -> Vec<i64> {
    mats.iter()
        .filter_map(|m| caches.material_by_name.get(&normalize_material_name(m)).copied())
        .collect()
}

fn resolve_entity_ids(caches: &IdCaches, ents: &[String]) -> Vec<i64> {
    ents.iter()
        .filter_map(|e| caches.entity_by_name.get(&normalize_material_name(e)).copied())
        .collect()
}

fn push_in_clause(
    column: &str,
    ids: &[i64],
    negate: bool,
    clauses: &mut Vec<String>,
    params: &mut Vec<SqlValue>,
) {
    if ids.is_empty() {
        return;
    }
    let op = if negate { "NOT IN" } else { "IN" };
    let placeholders = vec!["?"; ids.len()].join(",");
    clauses.push(format!("{column} {op} ({placeholders})"));
    for &id in ids {
        params.push(SqlValue::Integer(id));
    }
}

fn extract_blob_bytes(val: ValueRef<'_>) -> Option<Vec<u8>> {
    match val {
        ValueRef::Blob(b) if !b.is_empty() => Some(b.to_vec()),
        ValueRef::Text(t) if !t.is_empty() => Some(t.to_vec()),
        _ => None,
    }
}

fn cache_user_name(caches: &IdCaches, id: i64) -> String {
    caches
        .user_name_by_id
        .get(&id)
        .cloned()
        .unwrap_or_else(|| format!("#{id}"))
}

fn cache_world_name(caches: &IdCaches, id: i64) -> String {
    caches
        .world_by_id
        .get(&id)
        .cloned()
        .unwrap_or_else(|| format!("world#{id}"))
}

fn cache_material_name(caches: &IdCaches, id: i64) -> String {
    caches
        .material_by_id
        .get(&id)
        .cloned()
        .unwrap_or_else(|| format!("minecraft:unknown_{id}"))
}

fn cache_entity_name(caches: &IdCaches, id: i64) -> String {
    caches
        .entity_by_id
        .get(&id)
        .cloned()
        .unwrap_or_else(|| format!("minecraft:entity_{id}"))
}

fn decode_block_audit_row(row: &rusqlite::Row<'_>, caches: &IdCaches) -> AuditResult<AuditRow> {
    let time: i64 = row.get(0)?;
    let uid: i64 = row.get(1)?;
    let wid: i64 = row.get(2)?;
    let x: i32 = row.get(3)?;
    let y: i32 = row.get(4)?;
    let z: i32 = row.get(5)?;
    let type_id: i64 = row.get(6)?;
    let bd_bytes = extract_blob_bytes(row.get_ref(7)?);
    let action: i32 = row.get(8)?;
    let rolled_back: i32 = row.get(9)?;

    let props: Vec<String> = bd_bytes
        .as_deref()
        .map(decode_blockdata_blob)
        .unwrap_or_default()
        .iter()
        .filter_map(|id| caches.blockdata_by_id.get(id).cloned())
        .collect();
    let blockdata = (!props.is_empty()).then(|| props.join(","));

    let (target, verb) = match action {
        ACTION_BLOCK_BREAK => (cache_material_name(caches, type_id), "broke"),
        ACTION_BLOCK_PLACE => (cache_material_name(caches, type_id), "placed"),
        ACTION_BLOCK_INTERACT => (cache_material_name(caches, type_id), "clicked"),
        ACTION_ENTITY_KILL => (cache_entity_name(caches, type_id), "killed"),
        _ => (cache_material_name(caches, type_id), "modified"),
    };

    Ok(AuditRow {
        category: "block".to_owned(),
        time,
        user: cache_user_name(caches, uid),
        world: cache_world_name(caches, wid),
        x,
        y,
        z,
        target,
        blockdata,
        action,
        action_verb: verb.to_owned(),
        amount: 1,
        rolled_back: rolled_back != 0,
    })
}

fn decode_container_audit_row(row: &rusqlite::Row<'_>, caches: &IdCaches) -> AuditResult<AuditRow> {
    let time: i64 = row.get(0)?;
    let uid: i64 = row.get(1)?;
    let wid: i64 = row.get(2)?;
    let x: i32 = row.get(3)?;
    let y: i32 = row.get(4)?;
    let z: i32 = row.get(5)?;
    let type_id: i64 = row.get(6)?;
    let amount: i32 = row.get(7)?;
    let action: i32 = row.get(8)?;
    let rolled_back: i32 = row.get(9)?;
    let verb = if action == ACTION_CONTAINER_ADD {
        "added"
    } else {
        "removed"
    };

    Ok(AuditRow {
        category: "container".to_owned(),
        time,
        user: cache_user_name(caches, uid),
        world: cache_world_name(caches, wid),
        x,
        y,
        z,
        target: cache_material_name(caches, type_id),
        blockdata: None,
        action,
        action_verb: verb.to_owned(),
        amount,
        rolled_back: rolled_back != 0,
    })
}

fn decode_sign_audit_row(row: &rusqlite::Row<'_>, caches: &IdCaches) -> AuditResult<AuditRow> {
    let time: i64 = row.get(0)?;
    let uid: i64 = row.get(1)?;
    let wid: i64 = row.get(2)?;
    let x: i32 = row.get(3)?;
    let y: i32 = row.get(4)?;
    let z: i32 = row.get(5)?;
    let action: i32 = row.get(6)?;
    let mut non_empty = Vec::new();
    for idx in 7..15 {
        let line: Option<String> = row.get(idx)?;
        if let Some(s) = line
            && !s.trim().is_empty()
        {
            non_empty.push(s);
        }
    }

    Ok(AuditRow {
        category: "sign".to_owned(),
        time,
        user: cache_user_name(caches, uid),
        world: cache_world_name(caches, wid),
        x,
        y,
        z,
        target: non_empty.join(" | "),
        blockdata: None,
        action,
        action_verb: "wrote sign".to_owned(),
        amount: 1,
        rolled_back: false,
    })
}

/// Formats an [`AuditRow`] into a concise CoreProtect-style chat line (with legacy `&` color codes).
pub fn format_audit_row_line(row: &AuditRow, now_epoch: i64, include_coords: bool) -> String {
    let ago = crate::query::format_time_ago(now_epoch.saturating_sub(row.time));
    let strike = if row.rolled_back { "&m" } else { "" };
    let symbol = match (row.category.as_str(), row.action) {
        ("block", ACTION_BLOCK_PLACE)
        | ("container", ACTION_CONTAINER_ADD)
        | ("session", ACTION_SESSION_LOGIN)
        | ("item", ACTION_ITEM_PICKUP) => "&a+",
        ("block", ACTION_BLOCK_BREAK)
        | ("container", ACTION_CONTAINER_REMOVE)
        | ("session", ACTION_SESSION_LOGOUT)
        | ("item", ACTION_ITEM_DROP) => "&c-",
        _ => "&7*",
    };

    let detail = match row.category.as_str() {
        "block" => {
            let short = short_material_name(&row.target);
            format!(
                "&3{strike}{} &f{strike}{} &3{strike}#{short}",
                row.user, row.action_verb
            )
        }
        "container" | "item" => {
            let short = short_material_name(&row.target);
            format!(
                "&3{strike}{} &f{strike}{} x{} &3{strike}#{short}",
                row.user, row.action_verb, row.amount
            )
        }
        "chat" | "command" => format!("&3{} &f{}: &7{}", row.user, row.action_verb, row.target),
        "session" => format!("&3{} &f{}", row.user, row.action_verb),
        "sign" => format!("&3{} &f{}: &7\"{}\"", row.user, row.action_verb, row.target),
        "username" => format!("&3{} &f({})", row.user, row.target),
        _ => format!("&3{} &f{} {}", row.user, row.action_verb, row.target),
    };

    if include_coords && !row.world.is_empty() {
        format!(
            "&7{ago} {symbol} {detail} &7(x{}/y{}/z{}/{})",
            row.x, row.y, row.z, row.world
        )
    } else {
        format!("&7{ago} {symbol} {detail}")
    }
}
