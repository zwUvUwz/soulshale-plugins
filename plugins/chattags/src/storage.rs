//! Exact 1:1 SQLite WAL storage compatible with `database-alonsotags.db`.
//!
//! Preserves AlonsoTagsPro's exact table schema (`alonsotags` with columns `uuid`,
//! `playername`, `selected_tag`, `purchased_tags`, `selected_color`, `selected_filter`,
//! `custom_tag`, `custom_recognition_title`) without ever dropping or migrating existing rows.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use parking_lot::{Mutex, RwLock};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use uuid::Uuid;

use crate::error::{ChatTagsError, ChatTagsResult};
use crate::text::is_safe_sql_ident;

/// Sentinel stored in `selected_tag` when the player uses a custom tag.
pub const CUSTOM_TAG_SENTINEL: &str = "custom";

/// Sentinel stored in `selected_tag` when no tag is equipped.
pub const NO_TAG_SENTINEL: &str = "none";

/// Persistent player record matching a row in `alonsotags`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayerTagData {
    /// Player UUID (stored as hyphenated lowercase `VARCHAR(36)`).
    pub uuid: Uuid,
    /// Last known player username.
    pub playername: String,
    /// Currently selected tag ID, `"none"`, or `"custom"`.
    pub selected_tag: String,
    /// Purchased/granted tag IDs (stored delimited in `purchased_tags`).
    pub purchased_tags: Vec<String>,
    /// Selected color ID from `colors.yml` (default `"default"`), or direct color code.
    pub selected_color: String,
    /// Persisted GUI filter mode (`0` = All, `1` = Unlocked, `2` = Locked).
    pub selected_filter: i32,
    /// Player custom tag string.
    pub custom_tag: String,
    /// Player custom recognition title string.
    pub custom_recognition_title: String,
}

impl PlayerTagData {
    /// Creates default initial state for a player with no existing row.
    #[must_use]
    pub fn default_for(uuid: Uuid, playername: impl Into<String>) -> Self {
        let name = playername.into();
        Self {
            uuid,
            playername: if name.is_empty() {
                "Unknown".to_owned()
            } else {
                name
            },
            selected_tag: NO_TAG_SENTINEL.to_owned(),
            purchased_tags: Vec::new(),
            selected_color: "default".to_owned(),
            selected_filter: 0,
            custom_tag: String::new(),
            custom_recognition_title: String::new(),
        }
    }

    /// Returns `true` if a tag (regular or custom) is currently active.
    #[must_use]
    pub fn has_active_tag(&self) -> bool {
        let sel = self.selected_tag.trim();
        if sel.is_empty() || sel.eq_ignore_ascii_case(NO_TAG_SENTINEL) {
            return false;
        }
        if is_custom_tag_sentinel(sel) {
            return !self.custom_tag.trim().is_empty();
        }
        true
    }

    /// Returns `true` if the player currently has a custom tag equipped.
    #[must_use]
    pub fn is_using_custom_tag(&self) -> bool {
        is_custom_tag_sentinel(&self.selected_tag) && !self.custom_tag.trim().is_empty()
    }

    /// Returns `true` if `tag_id` is in `purchased_tags` (case-insensitive).
    #[must_use]
    pub fn has_purchased(&self, tag_id: &str) -> bool {
        self.purchased_tags
            .iter()
            .any(|t| t.eq_ignore_ascii_case(tag_id))
    }
}

/// Checks whether a `selected_tag` column value refers to a custom tag.
#[must_use]
pub fn is_custom_tag_sentinel(val: &str) -> bool {
    val.eq_ignore_ascii_case(CUSTOM_TAG_SENTINEL)
        || val.eq_ignore_ascii_case("CUSTOM_TAG")
        || val.eq_ignore_ascii_case("custom-tag")
}

/// Thread-safe SQLite WAL + write-through memory cache backing `database-alonsotags.db`.
#[derive(Debug)]
pub struct TagStorage {
    conn: Mutex<Connection>,
    table: String,
    read_only: bool,
    cache: RwLock<HashMap<Uuid, PlayerTagData>>,
}

impl TagStorage {
    /// Opens (or creates) `db_path` in WAL mode and ensures the exact `alonsotags` table exists.
    pub fn open(db_path: &Path, table: &str) -> ChatTagsResult<Self> {
        if !is_safe_sql_ident(table) {
            return Err(ChatTagsError::InvalidTableName(table.to_owned()));
        }
        if let Some(parent) = db_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(db_path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;",
        )?;
        let create_sql = format!(
            "CREATE TABLE IF NOT EXISTS {table} (
                uuid VARCHAR(36) PRIMARY KEY,
                playername VARCHAR(36) DEFAULT 'Unknown',
                selected_tag VARCHAR(36) DEFAULT 'none',
                purchased_tags VARCHAR(3000) DEFAULT '',
                selected_color VARCHAR(50) DEFAULT 'default',
                selected_filter INTEGER DEFAULT 0,
                custom_tag VARCHAR(1000) DEFAULT '',
                custom_recognition_title VARCHAR(1000) DEFAULT ''
            )"
        );
        conn.execute(&create_sql, [])?;

        let storage = Self {
            conn: Mutex::new(conn),
            table: table.to_owned(),
            read_only: false,
            cache: RwLock::new(HashMap::new()),
        };
        storage.warm_cache()?;
        Ok(storage)
    }

    /// Opens an existing SQLite database strictly read-only without creating WAL/journal files.
    pub fn open_readonly(db_path: &Path, table: &str) -> ChatTagsResult<Self> {
        if !is_safe_sql_ident(table) {
            return Err(ChatTagsError::InvalidTableName(table.to_owned()));
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(db_path, flags)?;
        let storage = Self {
            conn: Mutex::new(conn),
            table: table.to_owned(),
            read_only: true,
            cache: RwLock::new(HashMap::new()),
        };
        storage.warm_cache()?;
        Ok(storage)
    }

    /// Loads all existing rows into the in-memory cache for zero-DB-latency placeholder lookups.
    fn warm_cache(&self) -> ChatTagsResult<()> {
        let sql = format!(
            "SELECT uuid, playername, selected_tag, purchased_tags, selected_color,
                    selected_filter, custom_tag, custom_recognition_title
             FROM {}",
            self.table
        );
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], row_to_player_data)?;
        let mut guard = self.cache.write();
        for row in rows {
            if let Ok(Some(data)) = row {
                guard.insert(data.uuid, data);
            }
        }
        Ok(())
    }

    /// Returns cached player data (or default if unknown), without performing disk I/O.
    #[must_use]
    pub fn get_cached(&self, uuid: Uuid) -> PlayerTagData {
        self.cache
            .read()
            .get(&uuid)
            .cloned()
            .unwrap_or_else(|| PlayerTagData::default_for(uuid, "Unknown"))
    }

    /// Returns total number of tracked player rows.
    #[must_use]
    pub fn player_count(&self) -> usize {
        self.cache.read().len()
    }

    /// Returns all cached player records (snapshot).
    #[must_use]
    pub fn all_players(&self) -> Vec<PlayerTagData> {
        self.cache.read().values().cloned().collect()
    }

    /// Finds a player's UUID by username (case-insensitive) from cached/stored rows.
    #[must_use]
    pub fn find_uuid_by_name(&self, username: &str) -> Option<Uuid> {
        let needle = username.trim();
        self.cache
            .read()
            .values()
            .find(|p| p.playername.eq_ignore_ascii_case(needle))
            .map(|p| p.uuid)
    }

    /// Loads a player row from SQLite (or creates one on join) and updates their username.
    pub fn ensure_player_join(&self, uuid: Uuid, playername: &str) -> ChatTagsResult<PlayerTagData> {
        let mut data = self.load_from_db(uuid)?.unwrap_or_else(|| {
            PlayerTagData::default_for(uuid, playername)
        });
        if !playername.is_empty() && data.playername != playername {
            data.playername = playername.to_owned();
        }
        self.upsert(&data)?;
        Ok(data)
    }

    /// Sets a player's active tag ID (and optional color override) and persists immediately.
    pub fn set_selected_tag(
        &self,
        uuid: Uuid,
        playername: Option<&str>,
        tag_id: &str,
        color_override: Option<&str>,
    ) -> ChatTagsResult<PlayerTagData> {
        let mut data = self.get_cached(uuid);
        if let Some(name) = playername
            && !name.is_empty()
        {
            data.playername = name.to_owned();
        }
        data.selected_tag = if tag_id.trim().is_empty() {
            NO_TAG_SENTINEL.to_owned()
        } else {
            tag_id.trim().to_owned()
        };
        if let Some(color) = color_override {
            let trimmed = color.trim();
            if !trimmed.is_empty() {
                data.selected_color = trimmed.to_owned();
            }
        }
        self.upsert(&data)?;
        Ok(data)
    }

    /// Clears a player's active tag (`selected_tag = "none"`).
    pub fn clear_selected_tag(
        &self,
        uuid: Uuid,
        playername: Option<&str>,
    ) -> ChatTagsResult<PlayerTagData> {
        self.set_selected_tag(uuid, playername, NO_TAG_SENTINEL, None)
    }

    /// Updates a player's active tag dye color.
    pub fn set_selected_color(
        &self,
        uuid: Uuid,
        playername: Option<&str>,
        color_id: &str,
    ) -> ChatTagsResult<PlayerTagData> {
        let mut data = self.get_cached(uuid);
        if let Some(name) = playername
            && !name.is_empty()
        {
            data.playername = name.to_owned();
        }
        let trimmed = color_id.trim();
        data.selected_color = if trimmed.is_empty() {
            "default".to_owned()
        } else {
            trimmed.to_owned()
        };
        self.upsert(&data)?;
        Ok(data)
    }

    /// Updates a player's persisted GUI filter index.
    pub fn set_selected_filter(
        &self,
        uuid: Uuid,
        playername: Option<&str>,
        filter: i32,
    ) -> ChatTagsResult<PlayerTagData> {
        let mut data = self.get_cached(uuid);
        if let Some(name) = playername
            && !name.is_empty()
        {
            data.playername = name.to_owned();
        }
        data.selected_filter = filter.clamp(0, 2);
        self.upsert(&data)?;
        Ok(data)
    }

    /// Grants / records a purchased tag for a player (idempotent).
    pub fn add_purchased_tag(
        &self,
        uuid: Uuid,
        playername: Option<&str>,
        tag_id: &str,
    ) -> ChatTagsResult<PlayerTagData> {
        let mut data = self.get_cached(uuid);
        if let Some(name) = playername
            && !name.is_empty()
        {
            data.playername = name.to_owned();
        }
        let clean = tag_id.trim();
        if !clean.is_empty() && !data.has_purchased(clean) {
            data.purchased_tags.push(clean.to_owned());
        }
        self.upsert(&data)?;
        Ok(data)
    }

    /// Sets and equips a player's custom tag and optional recognition title.
    pub fn set_custom_tag(
        &self,
        uuid: Uuid,
        playername: Option<&str>,
        custom_tag: &str,
        custom_recognition_title: Option<&str>,
    ) -> ChatTagsResult<PlayerTagData> {
        let mut data = self.get_cached(uuid);
        if let Some(name) = playername
            && !name.is_empty()
        {
            data.playername = name.to_owned();
        }
        data.selected_tag = CUSTOM_TAG_SENTINEL.to_owned();
        data.custom_tag = custom_tag.to_owned();
        if let Some(title) = custom_recognition_title {
            data.custom_recognition_title = title.to_owned();
        }
        self.upsert(&data)?;
        Ok(data)
    }

    /// Flushes all cached player records back to SQLite (safe no-op if read-only).
    pub fn flush_all(&self) -> ChatTagsResult<()> {
        if self.read_only {
            return Ok(());
        }
        let snapshot: Vec<PlayerTagData> = self.cache.read().values().cloned().collect();
        let conn = self.conn.lock();
        let sql = self.upsert_sql();
        let mut stmt = conn.prepare(&sql)?;
        for row in &snapshot {
            stmt.execute(params![
                row.uuid.hyphenated().to_string(),
                row.playername,
                row.selected_tag,
                encode_purchased_tags(&row.purchased_tags),
                row.selected_color,
                row.selected_filter,
                row.custom_tag,
                row.custom_recognition_title,
            ])?;
        }
        Ok(())
    }

    fn load_from_db(&self, uuid: Uuid) -> ChatTagsResult<Option<PlayerTagData>> {
        let sql = format!(
            "SELECT uuid, playername, selected_tag, purchased_tags, selected_color,
                    selected_filter, custom_tag, custom_recognition_title
             FROM {} WHERE uuid = ?1",
            self.table
        );
        let conn = self.conn.lock();
        let row = conn
            .query_row(&sql, [uuid.hyphenated().to_string()], row_to_player_data)
            .optional()?
            .flatten();
        Ok(row)
    }

    fn upsert(&self, data: &PlayerTagData) -> ChatTagsResult<()> {
        self.cache.write().insert(data.uuid, data.clone());
        if self.read_only {
            return Ok(());
        }
        let sql = self.upsert_sql();
        let conn = self.conn.lock();
        conn.execute(
            &sql,
            params![
                data.uuid.hyphenated().to_string(),
                data.playername,
                data.selected_tag,
                encode_purchased_tags(&data.purchased_tags),
                data.selected_color,
                data.selected_filter,
                data.custom_tag,
                data.custom_recognition_title,
            ],
        )?;
        Ok(())
    }

    fn upsert_sql(&self) -> String {
        format!(
            "INSERT INTO {} (
                uuid, playername, selected_tag, purchased_tags, selected_color,
                selected_filter, custom_tag, custom_recognition_title
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
            ON CONFLICT(uuid) DO UPDATE SET
                playername = excluded.playername,
                selected_tag = excluded.selected_tag,
                purchased_tags = excluded.purchased_tags,
                selected_color = excluded.selected_color,
                selected_filter = excluded.selected_filter,
                custom_tag = excluded.custom_tag,
                custom_recognition_title = excluded.custom_recognition_title",
            self.table
        )
    }
}

fn row_to_player_data(row: &rusqlite::Row<'_>) -> rusqlite::Result<Option<PlayerTagData>> {
    let raw_uuid: String = row.get(0)?;
    let Ok(uuid) = Uuid::parse_str(raw_uuid.trim()) else {
        return Ok(None);
    };
    let playername: String = row
        .get::<_, Option<String>>(1)?
        .unwrap_or_else(|| "Unknown".to_owned());
    let selected_tag: String = row
        .get::<_, Option<String>>(2)?
        .unwrap_or_else(|| NO_TAG_SENTINEL.to_owned());
    let purchased_raw: String = row.get::<_, Option<String>>(3)?.unwrap_or_default();
    let selected_color: String = row
        .get::<_, Option<String>>(4)?
        .unwrap_or_else(|| "default".to_owned());
    let selected_filter: i32 = row.get::<_, Option<i32>>(5)?.unwrap_or(0);
    let custom_tag: String = row.get::<_, Option<String>>(6)?.unwrap_or_default();
    let custom_recognition_title: String = row.get::<_, Option<String>>(7)?.unwrap_or_default();

    Ok(Some(PlayerTagData {
        uuid,
        playername,
        selected_tag,
        purchased_tags: decode_purchased_tags(&purchased_raw),
        selected_color,
        selected_filter,
        custom_tag,
        custom_recognition_title,
    }))
}

/// Decodes AlonsoTags `purchased_tags` column (`;`, `,`, or `|` delimited).
#[must_use]
pub fn decode_purchased_tags(raw: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for part in raw.split([';', ',', '|']) {
        let trimmed = part.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_ascii_lowercase()) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

/// Encodes purchased tag IDs back to `;`-delimited format.
#[must_use]
pub fn encode_purchased_tags(tags: &[String]) -> String {
    tags.iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(";")
}
