//! Exact 1:1 CoreProtect 23.3 SQLite schema definitions, action constants, and table DDL.
//!
//! All DDL uses `CREATE TABLE IF NOT EXISTS` and `CREATE INDEX IF NOT EXISTS` so existing
//! CoreProtect databases (such as `../CoreProtect/database.db`) are opened and extended
//! without ever dropping, altering, or corrupting existing rows.

use rusqlite::Connection;

use crate::error::AuditResult;

/// CoreProtect schema version written into `co_version` when initializing a brand-new database.
pub const COREPROTECT_SCHEMA_VERSION: &str = "2.23.3";

/// `co_block.action`: block was broken.
pub const ACTION_BLOCK_BREAK: i32 = 0;
/// `co_block.action`: block was placed.
pub const ACTION_BLOCK_PLACE: i32 = 1;
/// `co_block.action`: player interacted with (clicked) the block.
pub const ACTION_BLOCK_INTERACT: i32 = 2;
/// `co_block.action`: entity was killed at this location (data references `co_entity.id`).
pub const ACTION_ENTITY_KILL: i32 = 3;

/// `co_container.action`: item removed from container.
pub const ACTION_CONTAINER_REMOVE: i32 = 0;
/// `co_container.action`: item added to container.
pub const ACTION_CONTAINER_ADD: i32 = 1;

/// `co_item.action`: item dropped by player.
pub const ACTION_ITEM_DROP: i32 = 2;
/// `co_item.action`: item picked up by player.
pub const ACTION_ITEM_PICKUP: i32 = 3;

/// `co_session.action`: player logged out.
pub const ACTION_SESSION_LOGOUT: i32 = 0;
/// `co_session.action`: player logged in.
pub const ACTION_SESSION_LOGIN: i32 = 1;

/// `co_sign.action`: sign text placed or edited.
pub const ACTION_SIGN_EDIT: i32 = 1;

/// `rolled_back` flag: entry is currently active in the world.
pub const ROLLED_BACK_NO: i32 = 0;
/// `rolled_back` flag: entry has been rolled back.
pub const ROLLED_BACK_YES: i32 = 1;

/// All 18 CoreProtect SQLite table DDL statements (exact column parity with CoreProtect 23.3).
pub const TABLE_DDL: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS co_art_map (id INTEGER, art TEXT)",
    "CREATE TABLE IF NOT EXISTS co_block (time INTEGER, user INTEGER, wid INTEGER, x INTEGER, y INTEGER, z INTEGER, type INTEGER, data INTEGER, meta BLOB, blockdata BLOB, action INTEGER, rolled_back INTEGER)",
    "CREATE TABLE IF NOT EXISTS co_blockdata_map (id INTEGER, data TEXT)",
    "CREATE TABLE IF NOT EXISTS co_chat (time INTEGER, user INTEGER, wid INTEGER, x INTEGER, y INTEGER, z INTEGER, message TEXT)",
    "CREATE TABLE IF NOT EXISTS co_command (time INTEGER, user INTEGER, wid INTEGER, x INTEGER, y INTEGER, z INTEGER, message TEXT)",
    "CREATE TABLE IF NOT EXISTS co_container (time INTEGER, user INTEGER, wid INTEGER, x INTEGER, y INTEGER, z INTEGER, type INTEGER, data INTEGER, amount INTEGER, metadata BLOB, action INTEGER, rolled_back INTEGER)",
    "CREATE TABLE IF NOT EXISTS co_database_lock (status INTEGER, time INTEGER)",
    "CREATE TABLE IF NOT EXISTS co_entity (id INTEGER PRIMARY KEY ASC, time INTEGER, data BLOB)",
    "CREATE TABLE IF NOT EXISTS co_entity_map (id INTEGER, entity TEXT)",
    "CREATE TABLE IF NOT EXISTS co_item (time INTEGER, user INTEGER, wid INTEGER, x INTEGER, y INTEGER, z INTEGER, type INTEGER, data BLOB, amount INTEGER, action INTEGER, rolled_back INTEGER)",
    "CREATE TABLE IF NOT EXISTS co_material_map (id INTEGER, material TEXT)",
    "CREATE TABLE IF NOT EXISTS co_session (time INTEGER, user INTEGER, wid INTEGER, x INTEGER, y INTEGER, z INTEGER, action INTEGER)",
    "CREATE TABLE IF NOT EXISTS co_sign (time INTEGER, user INTEGER, wid INTEGER, x INTEGER, y INTEGER, z INTEGER, action INTEGER, color INTEGER, color_secondary INTEGER, data INTEGER, waxed INTEGER, face INTEGER, line_1 TEXT, line_2 TEXT, line_3 TEXT, line_4 TEXT, line_5 TEXT, line_6 TEXT, line_7 TEXT, line_8 TEXT)",
    "CREATE TABLE IF NOT EXISTS co_skull (id INTEGER PRIMARY KEY ASC, time INTEGER, owner TEXT, skin TEXT)",
    "CREATE TABLE IF NOT EXISTS co_user (id INTEGER PRIMARY KEY ASC, time INTEGER, user TEXT, uuid TEXT)",
    "CREATE TABLE IF NOT EXISTS co_username_log (id INTEGER PRIMARY KEY ASC, time INTEGER, uuid TEXT, user TEXT)",
    "CREATE TABLE IF NOT EXISTS co_version (time INTEGER, version TEXT)",
    "CREATE TABLE IF NOT EXISTS co_world (id INTEGER, world TEXT)",
];

/// All 30 CoreProtect SQLite index DDL statements (exact index parity with CoreProtect 23.3).
pub const INDEX_DDL: &[&str] = &[
    "CREATE INDEX IF NOT EXISTS art_map_id_index ON co_art_map(id)",
    "CREATE INDEX IF NOT EXISTS block_index ON co_block(wid,x,z,time)",
    "CREATE INDEX IF NOT EXISTS block_type_index ON co_block(type,time)",
    "CREATE INDEX IF NOT EXISTS block_user_index ON co_block(user,time)",
    "CREATE INDEX IF NOT EXISTS blockdata_map_id_index ON co_blockdata_map(id)",
    "CREATE INDEX IF NOT EXISTS chat_index ON co_chat(time)",
    "CREATE INDEX IF NOT EXISTS chat_user_index ON co_chat(user,time)",
    "CREATE INDEX IF NOT EXISTS chat_wid_index ON co_chat(wid,x,z,time)",
    "CREATE INDEX IF NOT EXISTS command_index ON co_command(time)",
    "CREATE INDEX IF NOT EXISTS command_user_index ON co_command(user,time)",
    "CREATE INDEX IF NOT EXISTS command_wid_index ON co_command(wid,x,z,time)",
    "CREATE INDEX IF NOT EXISTS container_index ON co_container(wid,x,z,time)",
    "CREATE INDEX IF NOT EXISTS container_type_index ON co_container(type,time)",
    "CREATE INDEX IF NOT EXISTS container_user_index ON co_container(user,time)",
    "CREATE INDEX IF NOT EXISTS entity_map_id_index ON co_entity_map(id)",
    "CREATE INDEX IF NOT EXISTS item_index ON co_item(wid,x,z,time)",
    "CREATE INDEX IF NOT EXISTS item_type_index ON co_item(type,time)",
    "CREATE INDEX IF NOT EXISTS item_user_index ON co_item(user,time)",
    "CREATE INDEX IF NOT EXISTS material_map_id_index ON co_material_map(id)",
    "CREATE INDEX IF NOT EXISTS session_action_index ON co_session(action,time)",
    "CREATE INDEX IF NOT EXISTS session_index ON co_session(wid,x,z,time)",
    "CREATE INDEX IF NOT EXISTS session_time_index ON co_session(time)",
    "CREATE INDEX IF NOT EXISTS session_user_index ON co_session(user,time)",
    "CREATE INDEX IF NOT EXISTS sign_index ON co_sign(wid,x,z,time)",
    "CREATE INDEX IF NOT EXISTS sign_time_index ON co_sign(time)",
    "CREATE INDEX IF NOT EXISTS sign_user_index ON co_sign(user,time)",
    "CREATE INDEX IF NOT EXISTS user_index ON co_user(user)",
    "CREATE INDEX IF NOT EXISTS username_log_uuid_index ON co_username_log(uuid,user)",
    "CREATE INDEX IF NOT EXISTS uuid_index ON co_user(uuid)",
    "CREATE INDEX IF NOT EXISTS world_id_index ON co_world(id)",
];

/// Ensures all CoreProtect tables and indexes exist without modifying existing rows.
///
/// Also seeds `co_version` and `co_database_lock` if those tables are currently empty.
pub fn ensure_schema(conn: &Connection, now_epoch_sec: i64) -> AuditResult<()> {
    for ddl in TABLE_DDL {
        conn.execute_batch(ddl)?;
    }
    for ddl in INDEX_DDL {
        conn.execute_batch(ddl)?;
    }

    let version_count: i64 =
        conn.query_row("SELECT COUNT(*) FROM co_version", [], |row| row.get(0))?;
    if version_count == 0 {
        conn.execute(
            "INSERT INTO co_version (time, version) VALUES (?1, ?2)",
            rusqlite::params![now_epoch_sec, COREPROTECT_SCHEMA_VERSION],
        )?;
    }

    let lock_count: i64 =
        conn.query_row("SELECT COUNT(*) FROM co_database_lock", [], |row| row.get(0))?;
    if lock_count == 0 {
        conn.execute(
            "INSERT INTO co_database_lock (status, time) VALUES (0, ?1)",
            rusqlite::params![now_epoch_sec],
        )?;
    }

    Ok(())
}
