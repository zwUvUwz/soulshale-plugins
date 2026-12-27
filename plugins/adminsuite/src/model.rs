//! Core domain models and CMI-compatible serialization helpers.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use soulshale_plugin::abi::{Location, Uuid, Vec3};

/// Formats an ABI [`Uuid`] into standard hyphenated lowercase UUID string.
#[must_use]
pub fn format_uuid(uuid: Uuid) -> String {
    uuid::Uuid::from_u128(uuid.to_u128()).hyphenated().to_string()
}

/// Parses a hyphenated or compact UUID string into an ABI [`Uuid`].
#[must_use]
pub fn parse_uuid(raw: &str) -> Option<Uuid> {
    let parsed = uuid::Uuid::parse_str(raw.trim()).ok()?;
    Some(Uuid::from_u128(parsed.as_u128()))
}

/// Current Unix epoch time in milliseconds.
#[must_use]
pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// A world location serialized in CMI's exact `world:x:y:z:yaw:pitch` format.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CmiLocation {
    /// World name (e.g. `world`, `world_nether`).
    pub world: String,
    /// X coordinate.
    pub x: f64,
    /// Y coordinate.
    pub y: f64,
    /// Z coordinate.
    pub z: f64,
    /// Pitch angle in degrees.
    pub pitch: f32,
    /// Yaw angle in degrees.
    pub yaw: f32,
}

impl CmiLocation {
    /// Parses CMI's `world:x:y:z[:pitch:yaw]` format (also tolerating `;` separators).
    /// Note: CMI stores `world:x:y:z:pitch:yaw` in `LogOutLocation` (matching the lab DB).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let sep = if trimmed.contains(':') { ':' } else { ';' };
        let parts: Vec<&str> = trimmed.split(sep).collect();
        if parts.len() < 4 {
            return None;
        }
        let world = parts[0].trim();
        if world.is_empty() {
            return None;
        }
        let x = parts[1].trim().parse::<f64>().ok()?;
        let y = parts[2].trim().parse::<f64>().ok()?;
        let z = parts[3].trim().parse::<f64>().ok()?;
        if !x.is_finite() || !y.is_finite() || !z.is_finite() {
            return None;
        }
        let pitch = parts
            .get(4)
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(0.0);
        let yaw = parts
            .get(5)
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(0.0);
        Some(Self {
            world: world.to_owned(),
            x,
            y,
            z,
            pitch,
            yaw,
        })
    }

    /// Formats into CMI's exact `world:x:y:z:pitch:yaw` string.
    #[must_use]
    pub fn format_cmi(&self) -> String {
        format!(
            "{}:{:.2}:{:.2}:{:.2}:{:.2}:{:.2}",
            self.world, self.x, self.y, self.z, self.pitch, self.yaw
        )
    }

    /// Converts this location to an ABI [`Location`] given a resolved world handle.
    #[must_use]
    pub fn to_abi(&self, world: soulshale_plugin::abi::WorldHandle) -> Location {
        Location {
            world,
            pos: Vec3 {
                x: self.x,
                y: self.y,
                z: self.z,
            },
            yaw: self.yaw,
            pitch: self.pitch,
        }
    }

    /// Creates a [`CmiLocation`] from an ABI [`Location`] and world name.
    #[must_use]
    pub fn from_abi(world: impl Into<String>, loc: &Location) -> Self {
        Self {
            world: world.into(),
            x: loc.pos.x,
            y: loc.pos.y,
            z: loc.pos.z,
            pitch: loc.pitch,
            yaw: loc.yaw,
        }
    }
}

/// Escapes CMI's reserved separator tokens when saving text into SQLite columns
/// (matching `com.Zrips.CMI.PlayerManager` `T9C`/`T8C`/`T7C` escape scheme).
#[must_use]
pub fn cmi_escape(text: &str) -> String {
    text.replace("%%", "T9C")
        .replace(':', "T8C")
        .replace(';', "T7C")
}

/// Unescapes CMI's reserved separator tokens when loading text from SQLite columns.
#[must_use]
pub fn cmi_unescape(text: &str) -> String {
    text.replace("T7C", ";")
        .replace("T8C", ":")
        .replace("T9C", "%%")
}

/// Parses CMI's `Homes` column (`homeName%%world:x:y:z:pitch:yaw;...`, matching `PlayerManager`).
#[must_use]
pub fn parse_homes(raw: Option<&str>) -> BTreeMap<String, CmiLocation> {
    let mut map = BTreeMap::new();
    let Some(text) = raw else {
        return map;
    };
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return map;
    }

    // CMI uses either `%%` or `;` between entries; each entry is `name:world:x:y:z:pitch:yaw`
    // or `name%%world:x:y:z:pitch:yaw;...` or JSON map fallback.
    // Live CMI 9.8.x SQLite stores JSON maps whose values are arrays:
    // `{"nha":["Overworld:170.94:80.0:151.43:-106.77:15.11"],"Home":["Overworld:...","b"]}`
    // while legacy JSON exports may use plain string values: `{"Home":"world:..."}`.
    if trimmed.starts_with('{')
        && let Ok(parsed) = serde_json::from_str::<BTreeMap<String, serde_json::Value>>(trimmed)
    {
        for (name, val) in parsed {
            let loc_str = match val {
                serde_json::Value::String(s) => Some(s),
                serde_json::Value::Array(arr) => arr.into_iter().find_map(|el| match el {
                    serde_json::Value::String(s) => Some(s),
                    _ => None,
                }),
                _ => None,
            };
            if let Some(loc_str) = loc_str
                && let Some(loc) = CmiLocation::parse(&loc_str)
            {
                map.insert(name, loc);
            }
        }
        return map;
    }

    for entry in trimmed.split(';').flat_map(|s| s.split('\n')) {
        let e = entry.trim();
        if e.is_empty() {
            continue;
        }
        // Standard CMI sqlite format: `name%%world:x:y:z:pitch:yaw[%%...]`
        if let Some((name, rest)) = e.split_once("%%") {
            let loc_part = rest.split("%%").next().unwrap_or(rest);
            if let Some(loc) = CmiLocation::parse(loc_part) {
                map.insert(cmi_unescape(name.trim()), loc);
            }
            continue;
        }
        // Alternate format: `name:world:x:y:z:pitch:yaw`
        if let Some((name, rest)) = e.split_once(':')
            && let Some(loc) = CmiLocation::parse(rest)
        {
            map.insert(cmi_unescape(name.trim()), loc);
        }
    }
    map
}

/// Serializes homes back into CMI's `Homes` column format (`name%%world:x:y:z:pitch:yaw;...`).
#[must_use]
pub fn format_homes(homes: &BTreeMap<String, CmiLocation>) -> String {
    if homes.is_empty() {
        return String::new();
    }
    homes
        .iter()
        .map(|(name, loc)| format!("{}%%{}", cmi_escape(name), loc.format_cmi()))
        .collect::<Vec<_>>()
        .join(";")
}

/// Parsed mute state stored in CMI's `Muted` text column (`untilMs:reason`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MuteState {
    /// Epoch milliseconds when mute expires (`0` or negative means permanent).
    pub until_ms: i64,
    /// Human-readable reason.
    pub reason: String,
}

impl MuteState {
    /// Parses CMI's `Muted` column.
    #[must_use]
    pub fn parse(raw: Option<&str>) -> Option<Self> {
        let text = raw?.trim();
        if text.is_empty() {
            return None;
        }
        let (until_str, reason) = match text.split_once(':') {
            Some((u, r)) => (u.trim(), cmi_unescape(r.trim())),
            None => (text, String::new()),
        };
        let until_ms = until_str.parse::<i64>().ok()?;
        Some(Self { until_ms, reason })
    }

    /// Formats into CMI's `Muted` column (`untilMs:reason`).
    #[must_use]
    pub fn format_cmi(&self) -> String {
        if self.reason.is_empty() {
            self.until_ms.to_string()
        } else {
            format!("{}:{}", self.until_ms, cmi_escape(&self.reason))
        }
    }

    /// Returns `true` if this mute is active at `now`.
    #[must_use]
    pub fn is_active(&self, now: i64) -> bool {
        self.until_ms <= 0 || self.until_ms > now
    }
}

/// Parses CMI's `Ignores` column (`uuid1;uuid2;...`).
#[must_use]
pub fn parse_ignores(raw: Option<&str>) -> Vec<String> {
    let Some(text) = raw else {
        return Vec::new();
    };
    text.split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

/// Serializes ignore list into CMI's `Ignores` column.
#[must_use]
pub fn format_ignores(ignores: &[String]) -> String {
    ignores.join(";")
}

/// A single mail message stored in CMI's `Mail` column.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailEntry {
    /// Sender username.
    pub sender: String,
    /// Epoch milliseconds when sent.
    pub timestamp_ms: i64,
    /// Message body.
    pub message: String,
}

/// Parses CMI's `Mail` column (`sender;timestamp;message%%...` or JSON array fallback).
#[must_use]
pub fn parse_mail(raw: Option<&str>) -> Vec<MailEntry> {
    let Some(text) = raw else {
        return Vec::new();
    };
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.starts_with('[')
        && let Ok(parsed) = serde_json::from_str::<Vec<MailEntry>>(trimmed)
    {
        return parsed;
    }
    let mut out = Vec::new();
    for entry in trimmed.split("%%") {
        let e = entry.trim();
        if e.is_empty() {
            continue;
        }
        let mut parts = e.splitn(3, ';');
        let sender = cmi_unescape(parts.next().unwrap_or("Console").trim());
        let ts = parts
            .next()
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(0);
        let message = cmi_unescape(parts.next().unwrap_or("").trim());
        if !message.is_empty() {
            out.push(MailEntry {
                sender,
                timestamp_ms: ts,
                message,
            });
        }
    }
    out
}

/// Serializes mail entries back to CMI's `Mail` column.
#[must_use]
pub fn format_mail(entries: &[MailEntry]) -> String {
    entries
        .iter()
        .map(|m| {
            format!(
                "{};{};{}",
                cmi_escape(&m.sender),
                m.timestamp_ms,
                cmi_escape(&m.message)
            )
        })
        .collect::<Vec<_>>()
        .join("%%")
}

/// Parses CMI's `Kits` cooldown column (`kitName%%lastUsedMs;...` or `kitName:lastUsedMs;...`
/// with optional `-X-count` suffix from `PlayerManager.kitPattern`).
#[must_use]
pub fn parse_kit_cooldowns(raw: Option<&str>) -> BTreeMap<String, i64> {
    let mut map = BTreeMap::new();
    let Some(text) = raw else {
        return map;
    };
    for part in text.split(';') {
        let p = part.trim();
        let pair = p.split_once("%%").or_else(|| p.split_once(':'));
        if let Some((k, v)) = pair {
            let key_clean = k.split("-X-").next().unwrap_or(k).trim();
            if let Ok(ms) = v.trim().parse::<i64>() {
                map.insert(cmi_unescape(key_clean).to_ascii_lowercase(), ms);
            }
        }
    }
    map
}

/// Serializes kit cooldowns back to CMI's `Kits` column (`kitName%%lastUsedMs;...`).
#[must_use]
pub fn format_kit_cooldowns(map: &BTreeMap<String, i64>) -> String {
    map.iter()
        .map(|(k, v)| format!("{}%%{v}", cmi_escape(k)))
        .collect::<Vec<_>>()
        .join(";")
}

/// Parses CMI's `Ips` column (`ip1:timestamp;...` or plain `ip1;ip2`).
#[must_use]
pub fn parse_ips(raw: Option<&str>) -> Vec<String> {
    let Some(text) = raw else {
        return Vec::new();
    };
    text.split(';')
        .map(|s| s.split(':').next().unwrap_or(s).trim())
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

/// Appends an IP address to a player's CMI `Ips` list (deduplicated, newest first, max 10).
#[must_use]
pub fn append_ip(existing: Option<&str>, new_ip: &str) -> String {
    let ip = new_ip.trim();
    if ip.is_empty() {
        return existing.unwrap_or_default().to_owned();
    }
    let mut list = vec![ip.to_owned()];
    for old in parse_ips(existing) {
        if old != ip && list.len() < 10 {
            list.push(old);
        }
    }
    list.join(";")
}

/// Parses a duration string like `30s`, `10m`, `2h`, `7d`, `1w`, `perm`/`permanent`/`-1`.
/// Returns `Some(0)` for permanent, `Some(ms)` for timed durations, or `None` if invalid.
#[must_use]
pub fn parse_duration_ms(input: &str) -> Option<i64> {
    let trimmed = input.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return None;
    }
    if matches!(trimmed.as_str(), "perm" | "permanent" | "forever" | "-1" | "0") {
        return Some(0);
    }
    let mut total_secs: i64 = 0;
    let mut num_buf = String::new();
    let mut saw_any = false;
    for ch in trimmed.chars() {
        if ch.is_ascii_digit() {
            num_buf.push(ch);
            continue;
        }
        let val: i64 = num_buf.parse().ok()?;
        num_buf.clear();
        let mult = match ch {
            's' => 1,
            'm' => 60,
            'h' => 3_600,
            'd' => 86_400,
            'w' => 604_800,
            'y' => 31_536_000,
            _ => return None,
        };
        total_secs = total_secs.checked_add(val.checked_mul(mult)?)?;
        saw_any = true;
    }
    if !num_buf.is_empty() {
        let secs: i64 = num_buf.parse().ok()?;
        total_secs = total_secs.checked_add(secs)?;
        saw_any = true;
    }
    if !saw_any || total_secs <= 0 {
        return None;
    }
    total_secs.checked_mul(1_000)
}

/// Formats a millisecond duration into a compact human-readable string (`2d 3h 15m 10s`).
#[must_use]
pub fn format_duration_ms(ms: i64) -> String {
    if ms <= 0 {
        return "permanent".to_owned();
    }
    let mut secs = ms / 1_000;
    let days = secs / 86_400;
    secs %= 86_400;
    let hours = secs / 3_600;
    secs %= 3_600;
    let mins = secs / 60;
    secs %= 60;

    let mut parts = Vec::new();
    if days > 0 {
        parts.push(format!("{days}d"));
    }
    if hours > 0 {
        parts.push(format!("{hours}h"));
    }
    if mins > 0 {
        parts.push(format!("{mins}m"));
    }
    if secs > 0 || parts.is_empty() {
        parts.push(format!("{secs}s"));
    }
    parts.join(" ")
}

/// User row mapped directly onto CMI's exact 56-column `users` SQLite table.
#[derive(Clone, Debug, Default)]
pub struct UserRecord {
    /// Auto-increment primary key.
    pub id: i64,
    /// Player UUID (hyphenated lowercase).
    pub player_uuid: String,
    /// Last known username.
    pub username: String,
    /// Custom nickname (nullable).
    pub nickname: Option<String>,
    /// Last logout location (`world:x:y:z:pitch:yaw`).
    pub logout_location: Option<String>,
    /// Last death location (`world:x:y:z:pitch:yaw`).
    pub death_location: Option<String>,
    /// Last pre-teleport location (`world:x:y:z:pitch:yaw`).
    pub teleport_location: Option<String>,
    /// Serialized homes map.
    pub homes: Option<String>,
    /// Last login epoch ms.
    pub last_login_time: i64,
    /// Last logoff epoch ms.
    pub last_logoff_time: i64,
    /// Cumulative playtime in ms.
    pub total_play_time: i64,
    /// Temporary fly expiry epoch ms.
    pub t_fly: i64,
    /// Temporary god expiry epoch ms.
    pub t_god: i64,
    /// Glow color name.
    pub glow: Option<String>,
    /// Recent IP addresses.
    pub ips: Option<String>,
    /// Personal time offset or fixed time (`-1` = world time).
    pub p_time: i64,
    /// Kit cooldowns (`kit:ms;...`).
    pub kits: Option<String>,
    /// Generic cooldowns text.
    pub cooldowns: Option<String>,
    /// Legacy CMI balance field.
    pub balance: f64,
    /// Staff notes.
    pub notes: Option<String>,
    /// Rank name.
    pub rank: Option<String>,
    /// Ban expiry epoch ms (`0` or negative when set with `banned_at > 0` = permanent).
    pub banned_until: Option<i64>,
    /// Ban creation epoch ms.
    pub banned_at: Option<i64>,
    /// Staff name who issued the ban.
    pub banned_by: Option<String>,
    /// Ban reason text.
    pub ban_reason: Option<String>,
    /// Ignored player UUIDs.
    pub ignores: Option<String>,
    /// Vanish state text.
    pub vanish: Option<String>,
    /// Offline mail queue.
    pub mail: Option<String>,
    /// Flight enabled flag.
    pub flying: bool,
    /// Jail name (nullable).
    pub jail: Option<String>,
    /// Jail expiry epoch ms.
    pub jailed_until: Option<i64>,
    /// Jail reason text.
    pub jail_reason: Option<String>,
    /// Warning records text.
    pub warnings: Option<String>,
    /// Mute record (`untilMs:reason`).
    pub muted: Option<String>,
    /// Display name override.
    pub display_name: Option<String>,
    /// Preferred chat color code.
    pub chat_color: Option<String>,
}

impl UserRecord {
    /// Returns `true` if this user currently has an active ban at `now`.
    #[must_use]
    pub fn is_banned(&self, now: i64) -> bool {
        let has_ban_meta = self.banned_at.unwrap_or(0) > 0 || self.ban_reason.is_some();
        match self.banned_until {
            Some(until) if until > now => true,
            Some(0) | Some(-1) => has_ban_meta,
            _ => false,
        }
    }

    /// Returns active [`MuteState`] at `now`, if muted.
    #[must_use]
    pub fn active_mute(&self, now: i64) -> Option<MuteState> {
        MuteState::parse(self.muted.as_deref()).filter(|m| m.is_active(now))
    }

    /// Returns `true` if currently jailed at `now`.
    #[must_use]
    pub fn is_jailed(&self, now: i64) -> bool {
        let Some(ref jail) = self.jail else {
            return false;
        };
        if jail.trim().is_empty() {
            return false;
        }
        match self.jailed_until {
            Some(until) if until > 0 => until > now,
            _ => true,
        }
    }

    /// Parses this user's homes map.
    #[must_use]
    pub fn homes_map(&self) -> BTreeMap<String, CmiLocation> {
        parse_homes(self.homes.as_deref())
    }

    /// Parses this user's ignored UUID strings.
    #[must_use]
    pub fn ignores_list(&self) -> Vec<String> {
        parse_ignores(self.ignores.as_deref())
    }

    /// Parses this user's mail queue.
    #[must_use]
    pub fn mail_list(&self) -> Vec<MailEntry> {
        parse_mail(self.mail.as_deref())
    }

    /// Parses this user's kit cooldowns.
    #[must_use]
    pub fn kit_cooldowns(&self) -> BTreeMap<String, i64> {
        parse_kit_cooldowns(self.kits.as_deref())
    }

    /// Returns `true` if vanish flag is stored as enabled.
    #[must_use]
    pub fn is_vanished_stored(&self) -> bool {
        self.vanish
            .as_deref()
            .is_some_and(|v| !v.trim().is_empty() && v.trim() != "0" && v.trim() != "false")
    }
}

/// Kind of pending teleport request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TpaKind {
    /// Requester wants to teleport to target (`/tpa`).
    ToTarget,
    /// Requester asks target to teleport to requester (`/tpahere`).
    Here,
}

/// Active pending teleport request stored against target UUID.
#[derive(Clone, Debug)]
pub struct TpaRequest {
    /// UUID of player who sent the request.
    pub sender: Uuid,
    /// Cached name of sender.
    pub sender_name: String,
    /// Request direction.
    pub kind: TpaKind,
    /// Creation timestamp (epoch ms).
    pub created_ms: i64,
    /// Expiration timestamp (epoch ms).
    pub expires_ms: i64,
}

/// Live in-memory session state for an online player.
#[derive(Clone, Debug)]
pub struct SessionState {
    /// Cached username.
    pub username: String,
    /// Login timestamp (epoch ms) for accurate playtime delta tracking.
    pub join_time_ms: i64,
    /// Last user activity timestamp (epoch ms) for AFK detection.
    pub last_activity_ms: i64,
    /// Current AFK status.
    pub is_afk: bool,
    /// Current vanish status.
    pub is_vanished: bool,
    /// Current god-mode status.
    pub is_god: bool,
    /// Current fly-mode status.
    pub is_flying: bool,
    /// Last observed position (for movement-based AFK clear).
    pub last_pos: Option<(String, i32, i32, i32)>,
    /// Last private message partner UUID + timestamp for `/reply`.
    pub last_messenger: Option<(Uuid, i64)>,
    /// Last pre-teleport location for `/back`.
    pub back_location: Option<CmiLocation>,
    /// Last death location for `/dback`.
    pub death_location: Option<CmiLocation>,
    /// Cached nickname.
    pub nickname: Option<String>,
    /// Cached display name.
    pub display_name: Option<String>,
    /// Cached rank name.
    pub rank: Option<String>,
    /// Cached home count for fast placeholder resolution.
    pub home_count: usize,
    /// Cached base playtime (ms) loaded on join before current session delta.
    pub base_playtime_ms: i64,
    /// Cached mute state for fast chat checks.
    pub mute: Option<MuteState>,
    /// Cached jail name & expiry for fast checks.
    pub jail: Option<(String, i64)>,
    /// Cached ignore UUIDs (lowercase hyphenated).
    pub ignores: Vec<String>,
}

impl SessionState {
    /// Builds a session initialized from a stored [`UserRecord`].
    #[must_use]
    pub fn from_record(record: &UserRecord, username: String, now: i64) -> Self {
        Self {
            username,
            join_time_ms: now,
            last_activity_ms: now,
            is_afk: false,
            is_vanished: record.is_vanished_stored(),
            is_god: record.t_god == -1 || record.t_god > now,
            is_flying: record.flying || record.t_fly == -1 || record.t_fly > now,
            last_pos: None,
            last_messenger: None,
            back_location: record.teleport_location.as_deref().and_then(CmiLocation::parse),
            death_location: record.death_location.as_deref().and_then(CmiLocation::parse),
            nickname: record.nickname.clone().filter(|s| !s.is_empty()),
            display_name: record.display_name.clone().filter(|s| !s.is_empty()),
            rank: record.rank.clone().filter(|s| !s.is_empty()),
            home_count: record.homes_map().len(),
            base_playtime_ms: record.total_play_time,
            mute: record.active_mute(now),
            jail: record
                .jail
                .clone()
                .filter(|j| !j.trim().is_empty())
                .map(|j| (j, record.jailed_until.unwrap_or(0))),
            ignores: record
                .ignores_list()
                .into_iter()
                .map(|s| s.to_ascii_lowercase())
                .collect(),
        }
    }

    /// Computes live total playtime in milliseconds including current session duration.
    #[must_use]
    pub fn live_playtime_ms(&self, now: i64) -> i64 {
        let delta = (now - self.join_time_ms).max(0);
        self.base_playtime_ms.saturating_add(delta)
    }

    /// Returns `true` if the player is currently muted at `now`.
    #[must_use]
    pub fn is_muted(&self, now: i64) -> bool {
        self.mute.as_ref().is_some_and(|m| m.is_active(now))
    }

    /// Returns `true` if the player is currently jailed at `now`.
    #[must_use]
    pub fn is_jailed(&self, now: i64) -> bool {
        match &self.jail {
            Some((name, until)) if !name.is_empty() => *until <= 0 || *until > now,
            _ => false,
        }
    }
}

/// Persisted warp record matching CMI's `Saves/Warps.yml`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WarpEntry {
    /// Warp name (preserving original casing).
    pub name: String,
    /// Warp location.
    pub location: CmiLocation,
    /// Optional creator name.
    pub creator: Option<String>,
    /// Whether `cmi.command.warp.<name>` permission is required.
    pub req_perm: bool,
    /// Whether hidden from `/warps`.
    pub hidden: bool,
}
