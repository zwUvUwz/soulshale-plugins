//! Normalized SQLite WAL schema for `claimcore`.

use rusqlite::Connection;

use crate::error::ClaimResult;

/// Current SQLite schema revision.
pub const SCHEMA_VERSION: i64 = 1;

/// Initializes all tables, indexes, and WAL pragmas.
pub fn init_schema(conn: &Connection) -> ClaimResult<()> {
    conn.execute_batch(
        r#"
        PRAGMA auto_vacuum = INCREMENTAL;
        PRAGMA journal_mode = WAL;
        PRAGMA journal_size_limit = 1048576;
        PRAGMA synchronous = NORMAL;
        PRAGMA foreign_keys = ON;
        PRAGMA busy_timeout = 5000;

        CREATE TABLE IF NOT EXISTS meta_kv (
            key   TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS claims (
            id                  INTEGER PRIMARY KEY AUTOINCREMENT,
            world               TEXT NOT NULL,
            parent_id           INTEGER NULL REFERENCES claims(id) ON DELETE CASCADE,
            group_id            TEXT NULL,
            claim_type          TEXT NOT NULL DEFAULT 'basic',
            owner_uuid          TEXT NULL,
            owner_name          TEXT NOT NULL DEFAULT '',
            name                TEXT NULL,
            bounds_json         TEXT NOT NULL,
            inherit_parent      INTEGER NOT NULL DEFAULT 1,
            allow_all_neighbors INTEGER NOT NULL DEFAULT 0,
            spawn_json          TEXT NULL,
            real_estate_json    TEXT NOT NULL DEFAULT '{}',
            bluemap_color       TEXT NULL,
            expires_at          INTEGER NULL,
            created_at          INTEGER NOT NULL,
            updated_at          INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_claims_world ON claims(world);
        CREATE INDEX IF NOT EXISTS idx_claims_owner ON claims(owner_uuid);
        CREATE INDEX IF NOT EXISTS idx_claims_parent ON claims(parent_id);

        CREATE TABLE IF NOT EXISTS claim_trusts (
            claim_id INTEGER NOT NULL REFERENCES claims(id) ON DELETE CASCADE,
            subject  TEXT NOT NULL,
            level    TEXT NOT NULL,
            PRIMARY KEY (claim_id, subject)
        );

        CREATE TABLE IF NOT EXISTS claim_denied (
            claim_id INTEGER NOT NULL REFERENCES claims(id) ON DELETE CASCADE,
            subject  TEXT NOT NULL,
            PRIMARY KEY (claim_id, subject)
        );

        CREATE TABLE IF NOT EXISTS claim_combat_trust (
            claim_id INTEGER NOT NULL REFERENCES claims(id) ON DELETE CASCADE,
            kind     TEXT NOT NULL, -- 'pvp' | 'pve'
            subject  TEXT NOT NULL,
            PRIMARY KEY (claim_id, kind, subject)
        );

        CREATE TABLE IF NOT EXISTS claim_flags (
            claim_id INTEGER NOT NULL REFERENCES claims(id) ON DELETE CASCADE,
            flag     TEXT NOT NULL,
            value    TEXT NOT NULL,
            PRIMARY KEY (claim_id, flag)
        );

        CREATE TABLE IF NOT EXISTS scoped_flags (
            scope_kind TEXT NOT NULL, -- 'server' | 'world' | 'type' | 'group'
            scope_key  TEXT NOT NULL,
            flag       TEXT NOT NULL,
            value      TEXT NOT NULL,
            PRIMARY KEY (scope_kind, scope_key, flag)
        );

        CREATE TABLE IF NOT EXISTS player_accounts (
            uuid                  TEXT PRIMARY KEY,
            last_name             TEXT NOT NULL DEFAULT '',
            accrued_blocks        INTEGER NOT NULL DEFAULT 0,
            bonus_blocks          INTEGER NOT NULL DEFAULT 0,
            last_seen_ms          INTEGER NOT NULL DEFAULT 0,
            onboarding_seen       INTEGER NOT NULL DEFAULT 0,
            visualizer_enabled    INTEGER NOT NULL DEFAULT 1,
            visualizer_mode       TEXT NOT NULL DEFAULT 'fake_block',
            border_titles_enabled INTEGER NOT NULL DEFAULT 1,
            enter_alerts_enabled  INTEGER NOT NULL DEFAULT 1,
            language              TEXT NOT NULL DEFAULT 'vi',
            auto_trust_enabled    INTEGER NOT NULL DEFAULT 1,
            auto_trust_json       TEXT NOT NULL DEFAULT '{}'
        );
        CREATE INDEX IF NOT EXISTS idx_players_name ON player_accounts(last_name COLLATE NOCASE);

        CREATE TABLE IF NOT EXISTS claim_logs (
            id         INTEGER PRIMARY KEY AUTOINCREMENT,
            claim_id   INTEGER NOT NULL,
            world      TEXT NOT NULL,
            x          INTEGER NOT NULL,
            y          INTEGER NOT NULL,
            z          INTEGER NOT NULL,
            actor_uuid TEXT NULL,
            actor_name TEXT NOT NULL,
            action     TEXT NOT NULL,
            detail     TEXT NOT NULL DEFAULT '',
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_logs_claim ON claim_logs(claim_id, created_at DESC);
        CREATE INDEX IF NOT EXISTS idx_logs_actor ON claim_logs(actor_name COLLATE NOCASE, created_at DESC);
        CREATE INDEX IF NOT EXISTS idx_logs_world ON claim_logs(world, x, z);
        CREATE INDEX IF NOT EXISTS idx_logs_created ON claim_logs(created_at);

        CREATE TABLE IF NOT EXISTS shop_tx (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            player_uuid TEXT NOT NULL,
            player_name TEXT NOT NULL,
            tx_type     TEXT NOT NULL,
            quantity    INTEGER NOT NULL,
            currency    TEXT NOT NULL,
            price       REAL NOT NULL,
            created_at  INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_shop_tx_player ON shop_tx(player_uuid, created_at DESC);

        CREATE TABLE IF NOT EXISTS snapshots (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            claim_id    INTEGER NOT NULL REFERENCES claims(id) ON DELETE CASCADE,
            label       TEXT NOT NULL,
            payload     BLOB NOT NULL,
            created_at  INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_snapshots_claim ON snapshots(claim_id, created_at DESC);
        "#,
    )?;

    conn.execute(
        "INSERT OR REPLACE INTO meta_kv(key, value) VALUES ('schema_version', ?1)",
        [SCHEMA_VERSION.to_string()],
    )?;
    Ok(())
}
