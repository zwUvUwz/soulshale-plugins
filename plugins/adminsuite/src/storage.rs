//! SQLite WAL persistence layer preserving CMI's exact `cmi.sqlite.db` schema.
//!
//! Never drops or alters existing rows in `users`, `inventories`, `playtime`, or
//! `playtimereward`. Creates tables only with `CREATE TABLE IF NOT EXISTS`.

use std::path::Path;

use parking_lot::Mutex;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

use crate::error::AdminResult;
use crate::model::{CmiLocation, UserRecord, format_homes, format_ignores, format_kit_cooldowns, format_mail, now_ms};

/// Exact CMI `users` DDL matching `cmi.sqlite.db` (56 columns).
const CREATE_USERS_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS `users` (
    `id` INTEGER PRIMARY KEY AUTOINCREMENT,
    `player_uuid` text,
    `username` text,
    `nickname` text,
    `LogOutLocation` text,
    `DeathLocation` text,
    `TeleportLocation` text,
    `Homes` text,
    `LastLoginTime` bigint,
    `LastLogoffTime` bigint,
    `TotalPlayTime` bigint,
    `tFly` bigint,
    `tGod` bigint,
    `Glow` text,
    `Ips` text,
    `Cuffed` boolean,
    `AlertUntil` bigint,
    `AlertReason` text,
    `JoinedCounter` boolean,
    `LockedIps` text,
    `pTime` bigint,
    `Kits` text,
    `Charges` text,
    `Cooldowns` mediumtext,
    `Balance` double,
    `Notes` text,
    `Rank` text,
    `BannedUntil` bigint,
    `BannedAt` bigint,
    `BannedBy` text,
    `BanReason` text,
    `Ignores` text,
    `Vanish` text,
    `Economy` text,
    `Mail` mediumtext,
    `FlightCharge` double,
    `UserMeta` text,
    `Flying` boolean,
    `Votifier` int,
    `Jail` text,
    `JailedUntil` bigint,
    `FakeAccount` boolean,
    `PlaytimeOptimized` bigint,
    `flightChargeEnabled` boolean,
    `JailReason` text,
    `Skin` text,
    `Collision` boolean,
    `NamePrefix` text,
    `NameSuffix` text,
    `Warnings` text,
    `NameColor` text,
    `Muted` text,
    `AFRecharge` text,
    `DisplayName` text,
    `Options` text,
    `ChatColor` text
)"#;

const CREATE_INVENTORIES_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS `inventories` (
    `id` INTEGER PRIMARY KEY AUTOINCREMENT,
    `player_id` int,
    `inventories` longtext
)"#;

const CREATE_PLAYTIME_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS `playtime` (
    `id` INTEGER PRIMARY KEY AUTOINCREMENT,
    `player_id` int,
    `date` int,
    `h0` bigint, `h1` bigint, `h2` bigint, `h3` bigint, `h4` bigint, `h5` bigint,
    `h6` bigint, `h7` bigint, `h8` bigint, `h9` bigint, `h10` bigint, `h11` bigint,
    `h12` bigint, `h13` bigint, `h14` bigint, `h15` bigint, `h16` bigint, `h17` bigint,
    `h18` bigint, `h19` bigint, `h20` bigint, `h21` bigint, `h22` bigint, `h23` bigint
)"#;

const CREATE_PLAYTIMEREWARD_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS `playtimereward` (
    `id` INTEGER PRIMARY KEY AUTOINCREMENT,
    `player_id` int,
    `repeatable` text,
    `onetime` longtext
)"#;

const SELECT_USER_COLS: &str = r#"
    id, player_uuid, username, nickname,
    LogOutLocation, DeathLocation, TeleportLocation, Homes,
    LastLoginTime, LastLogoffTime, TotalPlayTime,
    tFly, tGod, Glow, Ips, pTime,
    Kits, Cooldowns, Balance, Notes, Rank,
    BannedUntil, BannedAt, BannedBy, BanReason,
    Ignores, Vanish, Mail, Flying,
    Jail, JailedUntil, JailReason, Warnings,
    Muted, DisplayName, ChatColor
"#;

/// Thread-safe SQLite WAL storage wrapper for CMI's `cmi.sqlite.db`.
#[derive(Debug)]
pub struct CmiStorage {
    conn: Mutex<Connection>,
    read_only: bool,
}

impl CmiStorage {
    /// Opens or creates `cmi.sqlite.db` in read-write WAL mode, ensuring the 4 CMI tables exist
    /// without altering any existing data.
    pub fn open(path: &Path) -> AdminResult<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "busy_timeout", 5_000)?;
        conn.execute_batch(CREATE_USERS_SQL)?;
        conn.execute_batch(CREATE_INVENTORIES_SQL)?;
        conn.execute_batch(CREATE_PLAYTIME_SQL)?;
        conn.execute_batch(CREATE_PLAYTIMEREWARD_SQL)?;
        Ok(Self {
            conn: Mutex::new(conn),
            read_only: false,
        })
    }

    /// Opens an existing `cmi.sqlite.db` strictly read-only (safe for verifying production/lab DBs).
    pub fn open_read_only(path: &Path) -> AdminResult<Self> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(path, flags)?;
        Ok(Self {
            conn: Mutex::new(conn),
            read_only: true,
        })
    }

    /// Returns `true` if opened read-only.
    #[must_use]
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// Returns total row count in `users`.
    pub fn count_users(&self) -> AdminResult<i64> {
        let conn = self.conn.lock();
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?;
        Ok(count)
    }

    /// Verifies that all 4 expected CMI tables exist.
    pub fn existing_tables(&self) -> AdminResult<Vec<String>> {
        let conn = self.conn.lock();
        let mut stmt =
            conn.prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Fetches a user record by UUID (case-insensitive).
    pub fn get_user_by_uuid(&self, uuid: &str) -> AdminResult<Option<UserRecord>> {
        let conn = self.conn.lock();
        let sql = format!(
            "SELECT {SELECT_USER_COLS} FROM users WHERE LOWER(player_uuid) = LOWER(?1) LIMIT 1"
        );
        conn.query_row(&sql, params![uuid], map_user_row)
            .optional()
            .map_err(Into::into)
    }

    /// Fetches a user record by username (case-insensitive).
    pub fn get_user_by_name(&self, name: &str) -> AdminResult<Option<UserRecord>> {
        let conn = self.conn.lock();
        let sql = format!(
            "SELECT {SELECT_USER_COLS} FROM users WHERE LOWER(username) = LOWER(?1) ORDER BY LastLoginTime DESC LIMIT 1"
        );
        conn.query_row(&sql, params![name], map_user_row)
            .optional()
            .map_err(Into::into)
    }

    /// Ensures a row exists for `(uuid, username)` and returns it.
    pub fn ensure_user(&self, uuid: &str, username: &str) -> AdminResult<UserRecord> {
        if let Some(existing) = self.get_user_by_uuid(uuid)? {
            return Ok(existing);
        }
        let now = now_ms();
        {
            let conn = self.conn.lock();
            conn.execute(
                "INSERT INTO users (player_uuid, username, LastLoginTime, LastLogoffTime, TotalPlayTime, tFly, tGod, Cuffed, AlertUntil, JoinedCounter, pTime, Balance, FlightCharge, Flying, Votifier, FakeAccount, PlaytimeOptimized, flightChargeEnabled, Collision)
                 VALUES (?1, ?2, ?3, 0, 0, 0, 0, 0, 0, 0, -1, 0.0, 0.0, 0, 0, 0, 0, 0, 1)",
                params![uuid, username, now],
            )?;
        }
        self.get_user_by_uuid(uuid)?
            .ok_or_else(|| crate::error::AdminError::NotFound(uuid.to_owned()))
    }

    /// Lists all user rows ordered by `id`.
    pub fn list_users(&self, limit: usize) -> AdminResult<Vec<UserRecord>> {
        let conn = self.conn.lock();
        let sql = format!("SELECT {SELECT_USER_COLS} FROM users ORDER BY id ASC LIMIT ?1");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![limit as i64], map_user_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Updates login metadata (`username`, `LastLoginTime`, `Ips`).
    pub fn record_login(&self, uuid: &str, username: &str, ip: Option<&str>, login_ms: i64) -> AdminResult<UserRecord> {
        let existing = self.ensure_user(uuid, username)?;
        let next_ips = match ip {
            Some(addr) if !addr.trim().is_empty() => {
                crate::model::append_ip(existing.ips.as_deref(), addr)
            }
            _ => existing.ips.clone().unwrap_or_default(),
        };
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE users SET username = ?1, LastLoginTime = ?2, Ips = ?3 WHERE id = ?4",
            params![username, login_ms, empty_to_null(&next_ips), existing.id],
        )?;
        drop(conn);
        let mut updated = existing;
        updated.username = username.to_owned();
        updated.last_login_time = login_ms;
        updated.ips = if next_ips.is_empty() {
            None
        } else {
            Some(next_ips)
        };
        Ok(updated)
    }

    /// Updates quit metadata (`LastLogoffTime`, `TotalPlayTime`, `LogOutLocation`, `Flying`).
    pub fn record_quit(
        &self,
        uuid: &str,
        logoff_ms: i64,
        total_playtime_ms: i64,
        logout_loc: Option<&CmiLocation>,
        flying: bool,
    ) -> AdminResult<()> {
        let loc_str = logout_loc.map(CmiLocation::format_cmi);
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE users SET LastLogoffTime = ?1, TotalPlayTime = ?2, LogOutLocation = COALESCE(?3, LogOutLocation), Flying = ?4 WHERE LOWER(player_uuid) = LOWER(?5)",
            params![logoff_ms, total_playtime_ms, loc_str, i32::from(flying), uuid],
        )?;
        Ok(())
    }

    /// Stores the player's last death location.
    pub fn set_death_location(&self, uuid: &str, loc: &CmiLocation) -> AdminResult<()> {
        let loc_str = loc.format_cmi();
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE users SET DeathLocation = ?1 WHERE LOWER(player_uuid) = LOWER(?2)",
            params![loc_str, uuid],
        )?;
        Ok(())
    }

    /// Stores the player's last pre-teleport location (`/back`).
    pub fn set_teleport_location(&self, uuid: &str, loc: &CmiLocation) -> AdminResult<()> {
        let loc_str = loc.format_cmi();
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE users SET TeleportLocation = ?1 WHERE LOWER(player_uuid) = LOWER(?2)",
            params![loc_str, uuid],
        )?;
        Ok(())
    }

    /// Adds or inspired by a named home for a player.
    pub fn set_home(&self, uuid: &str, username: &str, name: &str, loc: &CmiLocation) -> AdminResult<usize> {
        let user = self.ensure_user(uuid, username)?;
        let mut homes = user.homes_map();
        homes.insert(name.to_owned(), loc.clone());
        let encoded = format_homes(&homes);
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE users SET Homes = ?1 WHERE id = ?2",
            params![empty_to_null(&encoded), user.id],
        )?;
        Ok(homes.len())
    }

    /// Deletes a named home (case-insensitive match). Returns `(deleted, remaining_count)`.
    pub fn delete_home(&self, uuid: &str, name: &str) -> AdminResult<(bool, usize)> {
        let Some(user) = self.get_user_by_uuid(uuid)? else {
            return Ok((false, 0));
        };
        let mut homes = user.homes_map();
        let key = homes
            .keys()
            .find(|k| k.eq_ignore_ascii_case(name))
            .cloned();
        let Some(actual_key) = key else {
            return Ok((false, homes.len()));
        };
        homes.remove(&actual_key);
        let encoded = format_homes(&homes);
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE users SET Homes = ?1 WHERE id = ?2",
            params![empty_to_null(&encoded), user.id],
        )?;
        Ok((true, homes.len()))
    }

    /// Sets a player's ban fields (`until_ms = 0` for permanent).
    pub fn set_ban(
        &self,
        uuid: &str,
        username: &str,
        until_ms: i64,
        banned_at_ms: i64,
        banned_by: &str,
        reason: &str,
    ) -> AdminResult<()> {
        let user = self.ensure_user(uuid, username)?;
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE users SET BannedUntil = ?1, BannedAt = ?2, BannedBy = ?3, BanReason = ?4 WHERE id = ?5",
            params![until_ms, banned_at_ms, banned_by, reason, user.id],
        )?;
        Ok(())
    }

    /// Clears a player's ban fields.
    pub fn clear_ban(&self, uuid: &str) -> AdminResult<bool> {
        let conn = self.conn.lock();
        let changed = conn.execute(
            "UPDATE users SET BannedUntil = NULL, BannedAt = NULL, BannedBy = NULL, BanReason = NULL WHERE LOWER(player_uuid) = LOWER(?1)",
            params![uuid],
        )?;
        Ok(changed > 0)
    }

    /// Sets or clears a player's mute column (`untilMs:reason`).
    pub fn set_mute(&self, uuid: &str, username: &str, mute_encoded: Option<&str>) -> AdminResult<()> {
        let user = self.ensure_user(uuid, username)?;
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE users SET Muted = ?1 WHERE id = ?2",
            params![mute_encoded, user.id],
        )?;
        Ok(())
    }

    /// Sets or clears a player's jail fields.
    pub fn set_jail(
        &self,
        uuid: &str,
        username: &str,
        jail_name: Option<&str>,
        until_ms: Option<i64>,
        reason: Option<&str>,
    ) -> AdminResult<()> {
        let user = self.ensure_user(uuid, username)?;
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE users SET Jail = ?1, JailedUntil = ?2, JailReason = ?3 WHERE id = ?4",
            params![jail_name, until_ms, reason, user.id],
        )?;
        Ok(())
    }

    /// Appends a warning record to the player's `Warnings` column.
    pub fn add_warning(&self, uuid: &str, username: &str, issuer: &str, reason: &str, ts_ms: i64) -> AdminResult<usize> {
        let user = self.ensure_user(uuid, username)?;
        let mut entries: Vec<String> = user
            .warnings
            .as_deref()
            .map(|s| s.split("%%").filter(|p| !p.trim().is_empty()).map(ToOwned::to_owned).collect())
            .unwrap_or_default();
        entries.push(format!(
            "{};{};{}",
            issuer.replace("%%", " ").replace(';', " "),
            ts_ms,
            reason.replace("%%", " ")
        ));
        let encoded = entries.join("%%");
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE users SET Warnings = ?1 WHERE id = ?2",
            params![encoded, user.id],
        )?;
        Ok(entries.len())
    }

    /// Updates a player's `ChatColor` column in `cmi.sqlite.db` without altering schema.
    pub fn set_chat_color(&self, uuid: &str, color: Option<&str>) -> AdminResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE users SET ChatColor = ?1 WHERE LOWER(player_uuid) = LOWER(?2)",
            params![color, uuid],
        )?;
        Ok(())
    }

    /// Updates a player's nickname and display name.
    pub fn set_nickname(&self, uuid: &str, nickname: Option<&str>) -> AdminResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE users SET nickname = ?1, DisplayName = ?1 WHERE LOWER(player_uuid) = LOWER(?2)",
            params![nickname, uuid],
        )?;
        Ok(())
    }

    /// Updates vanish flag in CMI's `Vanish` column.
    pub fn set_vanish(&self, uuid: &str, vanished: bool) -> AdminResult<()> {
        let val = if vanished { Some("1") } else { None };
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE users SET Vanish = ?1 WHERE LOWER(player_uuid) = LOWER(?2)",
            params![val, uuid],
        )?;
        Ok(())
    }

    /// Updates fly flag and temporary fly timer (`-1` = permanent).
    pub fn set_flying(&self, uuid: &str, flying: bool) -> AdminResult<()> {
        let t_fly = if flying { -1i64 } else { 0i64 };
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE users SET Flying = ?1, tFly = ?2 WHERE LOWER(player_uuid) = LOWER(?3)",
            params![i32::from(flying), t_fly, uuid],
        )?;
        Ok(())
    }

    /// Updates god timer (`-1` = permanent, `0` = off).
    pub fn set_god(&self, uuid: &str, god: bool) -> AdminResult<()> {
        let t_god = if god { -1i64 } else { 0i64 };
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE users SET tGod = ?1 WHERE LOWER(player_uuid) = LOWER(?2)",
            params![t_god, uuid],
        )?;
        Ok(())
    }

    /// Toggles ignoring `target_uuid` for `uuid`. Returns `true` if now ignored.
    pub fn toggle_ignore(&self, uuid: &str, target_uuid: &str) -> AdminResult<(bool, Vec<String>)> {
        let Some(user) = self.get_user_by_uuid(uuid)? else {
            return Ok((false, Vec::new()));
        };
        let target_lower = target_uuid.to_ascii_lowercase();
        let mut ignores: Vec<String> = user
            .ignores_list()
            .into_iter()
            .map(|s| s.to_ascii_lowercase())
            .collect();
        let added = if let Some(pos) = ignores.iter().position(|x| x == &target_lower) {
            ignores.remove(pos);
            false
        } else {
            ignores.push(target_lower);
            true
        };
        let encoded = format_ignores(&ignores);
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE users SET Ignores = ?1 WHERE id = ?2",
            params![empty_to_null(&encoded), user.id],
        )?;
        Ok((added, ignores))
    }

    /// Appends an offline mail entry for a recipient.
    pub fn send_mail(&self, recipient_uuid: &str, recipient_name: &str, sender: &str, message: &str, ts_ms: i64) -> AdminResult<()> {
        let user = self.ensure_user(recipient_uuid, recipient_name)?;
        let mut mails = user.mail_list();
        mails.push(crate::model::MailEntry {
            sender: sender.to_owned(),
            timestamp_ms: ts_ms,
            message: message.to_owned(),
        });
        let encoded = format_mail(&mails);
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE users SET Mail = ?1 WHERE id = ?2",
            params![encoded, user.id],
        )?;
        Ok(())
    }

    /// Clears all mail for a player and returns how many were cleared.
    pub fn clear_mail(&self, uuid: &str) -> AdminResult<usize> {
        let Some(user) = self.get_user_by_uuid(uuid)? else {
            return Ok(0);
        };
        let count = user.mail_list().len();
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE users SET Mail = NULL WHERE id = ?1",
            params![user.id],
        )?;
        Ok(count)
    }

    /// Records the last claim timestamp for a kit.
    pub fn record_kit_claim(&self, uuid: &str, username: &str, kit_name: &str, ts_ms: i64) -> AdminResult<()> {
        let user = self.ensure_user(uuid, username)?;
        let mut kits = user.kit_cooldowns();
        kits.insert(kit_name.to_ascii_lowercase(), ts_ms);
        let encoded = format_kit_cooldowns(&kits);
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE users SET Kits = ?1 WHERE id = ?2",
            params![empty_to_null(&encoded), user.id],
        )?;
        Ok(())
    }

    /// Stores personal time (`pTime` column; `-1` = world time).
    pub fn set_ptime(&self, uuid: &str, ptime: i64) -> AdminResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE users SET pTime = ?1 WHERE LOWER(player_uuid) = LOWER(?2)",
            params![ptime, uuid],
        )?;
        Ok(())
    }

    /// Updates a player's `Rank` column in `cmi.sqlite.db`.
    pub fn set_rank(&self, uuid: &str, username: &str, rank: &str) -> AdminResult<()> {
        let user = self.ensure_user(uuid, username)?;
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE users SET Rank = ?1 WHERE id = ?2",
            params![rank, user.id],
        )?;
        Ok(())
    }

    /// Saves a serialized plugin location override (e.g. spawn) in `users`? No, spawn is stored
    /// in world spawn via ABI AND optionally persisted to `spawn.yml` inside `data_dir`.
    pub fn save_playtime_hour(&self, player_id: i64, date_yyyymmdd: i32, hour: usize, add_ms: i64) -> AdminResult<()> {
        if hour >= 24 || add_ms <= 0 {
            return Ok(());
        }
        let col = format!("h{hour}");
        let conn = self.conn.lock();
        let existing: Option<i64> = conn
            .query_row(
                "SELECT id FROM playtime WHERE player_id = ?1 AND date = ?2 LIMIT 1",
                params![player_id, date_yyyymmdd],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(row_id) = existing {
            let sql = format!("UPDATE playtime SET {col} = COALESCE({col}, 0) + ?1 WHERE id = ?2");
            conn.execute(&sql, params![add_ms, row_id])?;
        } else {
            conn.execute(
                "INSERT INTO playtime (player_id, date, h0, h1, h2, h3, h4, h5, h6, h7, h8, h9, h10, h11, h12, h13, h14, h15, h16, h17, h18, h19, h20, h21, h22, h23)
                 VALUES (?1, ?2, 0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0)",
                params![player_id, date_yyyymmdd],
            )?;
            let upd = format!("UPDATE playtime SET {col} = ?1 WHERE player_id = ?2 AND date = ?3");
            conn.execute(&upd, params![add_ms, player_id, date_yyyymmdd])?;
        }
        Ok(())
    }
}

fn empty_to_null(s: &str) -> Option<&str> {
    if s.is_empty() { None } else { Some(s) }
}

fn map_user_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<UserRecord> {
    Ok(UserRecord {
        id: row.get(0)?,
        player_uuid: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
        username: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
        nickname: row.get(3)?,
        logout_location: row.get(4)?,
        death_location: row.get(5)?,
        teleport_location: row.get(6)?,
        homes: row.get(7)?,
        last_login_time: row.get::<_, Option<i64>>(8)?.unwrap_or(0),
        last_logoff_time: row.get::<_, Option<i64>>(9)?.unwrap_or(0),
        total_play_time: row.get::<_, Option<i64>>(10)?.unwrap_or(0),
        t_fly: row.get::<_, Option<i64>>(11)?.unwrap_or(0),
        t_god: row.get::<_, Option<i64>>(12)?.unwrap_or(0),
        glow: row.get(13)?,
        ips: row.get(14)?,
        p_time: row.get::<_, Option<i64>>(15)?.unwrap_or(-1),
        kits: row.get(16)?,
        cooldowns: row.get(17)?,
        balance: row.get::<_, Option<f64>>(18)?.unwrap_or(0.0),
        notes: row.get(19)?,
        rank: row.get(20)?,
        banned_until: row.get(21)?,
        banned_at: row.get(22)?,
        banned_by: row.get(23)?,
        ban_reason: row.get(24)?,
        ignores: row.get(25)?,
        vanish: row.get(26)?,
        mail: row.get(27)?,
        flying: row.get::<_, Option<i64>>(28)?.unwrap_or(0) != 0,
        jail: row.get(29)?,
        jailed_until: row.get(30)?,
        jail_reason: row.get(31)?,
        warnings: row.get(32)?,
        muted: row.get(33)?,
        display_name: row.get(34)?,
        chat_color: row.get(35)?,
    })
}
