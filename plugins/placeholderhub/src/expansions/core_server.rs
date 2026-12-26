//! 11 Core/Server built-in expansions:
//! `player`, `server`, `servertime`, `localtime`, `world`, `statistic`,
//! `advancements`, `armor`, `teams`, `playerlist`, `playertime`.

use chrono::{DateTime, Datelike, FixedOffset, Local, Timelike, Utc};
use uuid::Uuid;

use crate::config::{HubConfig, java_date_format_to_chrono};
use crate::registry::{ArmorItemSnapshot, Expansion, ExpansionRegistry, PlayerSnapshot, ResolveEnv};

/// Registers the 11 Core/Server expansions.
pub fn register(registry: &ExpansionRegistry) {
    registry.register(Box::new(PlayerExpansion), true);
    registry.register(Box::new(ServerExpansion), true);
    registry.register(Box::new(ServerTimeExpansion), true);
    registry.register(Box::new(LocalTimeExpansion), true);
    registry.register(Box::new(WorldExpansion), true);
    registry.register(Box::new(StatisticExpansion), true);
    registry.register(Box::new(AdvancementsExpansion), true);
    registry.register(Box::new(ArmorExpansion), true);
    registry.register(Box::new(TeamsExpansion), true);
    registry.register(Box::new(PlayerListExpansion), true);
    registry.register(Box::new(PlayerTimeExpansion), true);
}

fn format_gamemode(gm: u32) -> &'static str {
    match gm {
        0 => "SURVIVAL",
        1 => "CREATIVE",
        2 => "ADVENTURE",
        3 => "SPECTATOR",
        _ => "SURVIVAL",
    }
}

fn format_direction(yaw: f32) -> (&'static str, &'static str) {
    let norm = ((yaw % 360.0) + 360.0) % 360.0;
    if !(22.5..337.5).contains(&norm) {
        ("SOUTH", "S")
    } else if norm < 67.5 {
        ("SOUTH_WEST", "SW")
    } else if norm < 112.5 {
        ("WEST", "W")
    } else if norm < 157.5 {
        ("NORTH_WEST", "NW")
    } else if norm < 202.5 {
        ("NORTH", "N")
    } else if norm < 247.5 {
        ("NORTH_EAST", "NE")
    } else if norm < 292.5 {
        ("EAST", "E")
    } else {
        ("SOUTH_EAST", "SE")
    }
}

fn format_weather(weather: u32, raining: bool, thundering: bool) -> &'static str {
    if thundering && raining {
        "THUNDER"
    } else if raining || weather == 1 {
        "RAIN"
    } else if weather == 2 {
        "THUNDER"
    } else {
        "CLEAR"
    }
}

fn format_world_time_12h(ticks: i64) -> String {
    let day_ticks = ticks.rem_euclid(24_000);
    let hours_24 = ((day_ticks / 1000) + 6) % 24;
    let minutes = ((day_ticks % 1000) * 60) / 1000;
    let period = if hours_24 >= 12 { "PM" } else { "AM" };
    let hours_12 = match hours_24 % 12 {
        0 => 12,
        h => h,
    };
    format!("{hours_12}:{minutes:02} {period}")
}

fn format_world_time_24h(ticks: i64) -> String {
    let day_ticks = ticks.rem_euclid(24_000);
    let hours_24 = ((day_ticks / 1000) + 6) % 24;
    let minutes = ((day_ticks % 1000) * 60) / 1000;
    format!("{hours_24:02}:{minutes:02}")
}

fn format_uptime(secs: u64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    let s = secs % 60;
    if days > 0 {
        format!("{days}d {hours}h {mins}m {s}s")
    } else if hours > 0 {
        format!("{hours}h {mins}m {s}s")
    } else if mins > 0 {
        format!("{mins}m {s}s")
    } else {
        format!("{s}s")
    }
}

fn colored_tps(tps: f64) -> String {
    if tps >= 18.0 {
        format!("&a{tps:.1}")
    } else if tps >= 15.0 {
        format!("&e{tps:.1}")
    } else {
        format!("&c{tps:.1}")
    }
}

fn strip_namespace(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

fn format_armor_item(item: &ArmorItemSnapshot, field: &str) -> Option<String> {
    match field {
        "" => Some(strip_namespace(&item.id).to_ascii_uppercase()),
        "name" => Some(if !item.display_name.is_empty() {
            item.display_name.clone()
        } else {
            strip_namespace(&item.id).replace('_', " ")
        }),
        "durability" => {
            if item.max_damage > 0 {
                Some((item.max_damage - item.damage).max(0).to_string())
            } else {
                Some("0".to_owned())
            }
        }
        "damage" => Some(item.damage.max(0).to_string()),
        "max_durability" => Some(item.max_damage.max(0).to_string()),
        "percent" => {
            if item.max_damage > 0 {
                let rem = (item.max_damage - item.damage).max(0) as f64;
                let pct = (rem / item.max_damage as f64) * 100.0;
                Some(format!("{pct:.0}"))
            } else {
                Some("0".to_owned())
            }
        }
        _ => None,
    }
}

fn format_ts_ms(ms: i64, cfg: &HubConfig) -> String {
    if ms <= 0 {
        return String::new();
    }
    DateTime::<Utc>::from_timestamp_millis(ms)
        .map(|dt| dt.with_timezone(&Local).format(&cfg.chrono_date_format).to_string())
        .unwrap_or_default()
}

fn xp_to_next_level(level: i64) -> i64 {
    let l = level.max(0);
    if l >= 30 {
        112 + (l - 30) * 9
    } else if l >= 15 {
        37 + (l - 15) * 5
    } else {
        7 + l * 2
    }
}

fn lookup_stat(p: &PlayerSnapshot, candidates: &[&str]) -> i32 {
    for &key in candidates {
        if let Some(&val) = p.stats.get(key) {
            return val;
        }
    }
    0
}

fn format_duration_short(total_seconds: i64) -> String {
    let s = total_seconds.max(0);
    let days = s / 86_400;
    let hours = (s % 86_400) / 3_600;
    let mins = (s % 3_600) / 60;
    let secs = s % 60;
    if days > 0 {
        format!("{days}d {hours}h {mins}m {secs}s")
    } else if hours > 0 {
        format!("{hours}h {mins}m {secs}s")
    } else if mins > 0 {
        format!("{mins}m {secs}s")
    } else {
        format!("{secs}s")
    }
}

fn is_us_dst(dt: DateTime<Utc>) -> bool {
    let m = dt.month();
    let d = dt.day();
    let h = dt.hour();
    match m {
        1 | 2 | 12 => false,
        4..=10 => true,
        3 => {
            // Second Sunday of March at 07:00 UTC (for ET) — approximate cleanly via weekday math.
            let first_dow = Utc
                .with_ymd_and_hms(dt.year(), 3, 1, 0, 0, 0)
                .single()
                .map(|t| t.weekday().num_days_from_sunday())
                .unwrap_or(0);
            let second_sun = 1 + ((7 - first_dow) % 7) + 7;
            d > second_sun || (d == second_sun && h >= 7)
        }
        11 => {
            let first_dow = Utc
                .with_ymd_and_hms(dt.year(), 11, 1, 0, 0, 0)
                .single()
                .map(|t| t.weekday().num_days_from_sunday())
                .unwrap_or(0);
            let first_sun = 1 + ((7 - first_dow) % 7);
            d < first_sun || (d == first_sun && h < 6)
        }
        _ => false,
    }
}

fn is_eu_dst(dt: DateTime<Utc>) -> bool {
    let m = dt.month();
    let d = dt.day();
    let h = dt.hour();
    match m {
        1 | 2 | 11 | 12 => false,
        4..=9 => true,
        3 => {
            let last_sun = last_sunday_of_month(dt.year(), 3);
            d > last_sun || (d == last_sun && h >= 1)
        }
        10 => {
            let last_sun = last_sunday_of_month(dt.year(), 10);
            d < last_sun || (d == last_sun && h < 1)
        }
        _ => false,
    }
}

fn is_au_sydney_dst(dt: DateTime<Utc>) -> bool {
    let m = dt.month();
    let d = dt.day();
    match m {
        11 | 12 | 1 | 2 | 3 => true,
        5..=9 => false,
        4 => d < first_sunday_of_month(dt.year(), 4),
        10 => d >= first_sunday_of_month(dt.year(), 10),
        _ => false,
    }
}

fn first_sunday_of_month(year: i32, month: u32) -> u32 {
    use chrono::TimeZone as _;
    let first_dow = Utc
        .with_ymd_and_hms(year, month, 1, 0, 0, 0)
        .single()
        .map(|t| t.weekday().num_days_from_sunday())
        .unwrap_or(0);
    1 + ((7 - first_dow) % 7)
}

fn last_sunday_of_month(year: i32, month: u32) -> u32 {
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0) {
                29
            } else {
                28
            }
        }
        _ => 30,
    };
    use chrono::TimeZone as _;
    let last_dow = Utc
        .with_ymd_and_hms(year, month, days, 0, 0, 0)
        .single()
        .map(|t| t.weekday().num_days_from_sunday())
        .unwrap_or(0);
    days - last_dow
}

use chrono::TimeZone as _;

/// Resolves a timezone string (IANA names, `GMT+7`, `UTC-05:00`, `+07:00`, etc.) to a fixed offset.
pub fn resolve_timezone_offset(tz: &str, now_utc: DateTime<Utc>) -> Option<FixedOffset> {
    let trimmed = tz.trim();
    if trimmed.is_empty() {
        return None;
    }
    let upper = trimmed.to_ascii_uppercase();
    if upper == "UTC" || upper == "GMT" || upper == "Z" {
        return FixedOffset::east_opt(0);
    }

    // Parse `UTC+07:00`, `GMT-5`, `+07:00`, `-0500`, etc.
    let offset_part = upper
        .strip_prefix("UTC")
        .or_else(|| upper.strip_prefix("GMT"))
        .or_else(|| upper.strip_prefix("ETC/GMT"));
    if let Some(rest) = offset_part {
        if rest.is_empty() {
            return FixedOffset::east_opt(0);
        }
        if upper.starts_with("ETC/GMT") {
            // POSIX sign inversion: Etc/GMT-7 is UTC+7
            if let Ok(hours) = rest.parse::<i32>() {
                return FixedOffset::east_opt((-hours).saturating_mul(3600));
            }
        }
        if let Some(off) = parse_numeric_offset(rest) {
            return Some(off);
        }
    }
    if (trimmed.starts_with('+') || trimmed.starts_with('-'))
        && let Some(off) = parse_numeric_offset(trimmed)
    {
        return Some(off);
    }

    // Built-in IANA lookup covering Asia, Europe, Americas, and Oceania.
    let secs = match trimmed.to_ascii_lowercase().as_str() {
        "asia/ho_chi_minh" | "asia/saigon" | "asia/bangkok" | "asia/jakarta" | "asia/phnom_penh"
        | "asia/vientiane" | "ict" => 7 * 3600,
        "asia/singapore" | "asia/shanghai" | "asia/hong_kong" | "asia/taipei" | "asia/manila"
        | "asia/kuala_lumpur" | "cst_cn" | "sgt" | "hkt" => 8 * 3600,
        "asia/tokyo" | "asia/seoul" | "jst" | "kst" => 9 * 3600,
        "asia/kolkata" | "asia/calcutta" | "ist" => 5 * 3600 + 1800,
        "asia/dubai" | "gst" => 4 * 3600,
        "asia/moscow" | "europe/moscow" | "msk" => 3 * 3600,
        "europe/london" | "europe/dublin" | "europe/lisbon" | "bst" => {
            if is_eu_dst(now_utc) { 3600 } else { 0 }
        }
        "europe/paris" | "europe/berlin" | "europe/madrid" | "europe/rome" | "europe/amsterdam"
        | "europe/vienna" | "europe/warsaw" | "europe/stockholm" | "europe/prague" | "cet"
        | "cest" => {
            if is_eu_dst(now_utc) { 2 * 3600 } else { 3600 }
        }
        "europe/athens" | "europe/helsinki" | "europe/bucharest" | "europe/kyiv" | "eet" => {
            if is_eu_dst(now_utc) { 3 * 3600 } else { 2 * 3600 }
        }
        "america/new_york" | "us/eastern" | "est" | "edt" => {
            if is_us_dst(now_utc) { -4 * 3600 } else { -5 * 3600 }
        }
        "america/chicago" | "us/central" | "cst" | "cdt" => {
            if is_us_dst(now_utc) { -5 * 3600 } else { -6 * 3600 }
        }
        "america/denver" | "us/mountain" | "mst" | "mdt" => {
            if is_us_dst(now_utc) { -6 * 3600 } else { -7 * 3600 }
        }
        "america/los_angeles" | "us/pacific" | "pst" | "pdt" => {
            if is_us_dst(now_utc) { -7 * 3600 } else { -8 * 3600 }
        }
        "america/sao_paulo" | "brt" => -3 * 3600,
        "australia/sydney" | "australia/melbourne" | "aest" | "aedt" => {
            if is_au_sydney_dst(now_utc) { 11 * 3600 } else { 10 * 3600 }
        }
        "pacific/auckland" | "nzst" => 12 * 3600,
        "local" => return Some(*Local::now().offset()),
        _ => return None,
    };
    FixedOffset::east_opt(secs)
}

fn parse_numeric_offset(s: &str) -> Option<FixedOffset> {
    let (sign, rest) = if let Some(r) = s.strip_prefix('+') {
        (1i32, r)
    } else {
        let r = s.strip_prefix('-')?;
        (-1i32, r)
    };

    let (h, m) = if let Some((hs, ms)) = rest.split_once(':') {
        (hs.parse::<i32>().ok()?, ms.parse::<i32>().ok()?)
    } else if rest.len() == 4 && rest.bytes().all(|b| b.is_ascii_digit()) {
        (rest[..2].parse::<i32>().ok()?, rest[2..].parse::<i32>().ok()?)
    } else {
        (rest.parse::<i32>().ok()?, 0)
    };
    if !(0..=23).contains(&h) || !(0..=59).contains(&m) {
        return None;
    }
    FixedOffset::east_opt(sign * (h * 3600 + m * 60))
}

// -----------------------------------------------------------------------------
// 1. player
// -----------------------------------------------------------------------------
struct PlayerExpansion;

impl Expansion for PlayerExpansion {
    fn id(&self) -> &'static str {
        "player"
    }
    fn description(&self) -> &'static str {
        "Player attributes, location, vitals, client, and permissions"
    }
    fn resolve(
        &self,
        env: &dyn ResolveEnv,
        cfg: &HubConfig,
        player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        let uuid = player?;
        let p = env.player_snapshot(uuid)?;
        let (dir_full, dir_short) = format_direction(p.yaw);

        if let Some(node) = params.strip_prefix("has_permission_") {
            let has = env.has_permission(uuid, node).unwrap_or(false);
            return Some(cfg.format_bool(has).to_owned());
        }

        Some(match params {
            "name" => p.name,
            "displayname" => {
                if p.display_name.is_empty() {
                    p.name
                } else {
                    p.display_name
                }
            }
            "list_name" | "listname" => {
                if p.list_name.is_empty() {
                    p.name
                } else {
                    p.list_name
                }
            }
            "uuid" => uuid.to_string(),
            "world" => p.world,
            "world_type" => {
                env.world_info(&p.world)
                    .map(|w| match w.environment {
                        1 => "NETHER",
                        2 => "THE_END",
                        3 => "CUSTOM",
                        _ => "NORMAL",
                    })
                    .unwrap_or("NORMAL")
                    .to_owned()
            }
            "x" => format!("{}", p.x.floor() as i64),
            "y" => format!("{}", p.y.floor() as i64),
            "z" => format!("{}", p.z.floor() as i64),
            "x_exact" => format!("{:.2}", p.x),
            "y_exact" => format!("{:.2}", p.y),
            "z_exact" => format!("{:.2}", p.z),
            "yaw" => format!("{:.1}", p.yaw),
            "pitch" => format!("{:.1}", p.pitch),
            "biome" => strip_namespace(&p.biome).to_ascii_uppercase(),
            "biome_capitalized" => strip_namespace(&p.biome).replace('_', " "),
            "direction" => dir_full.to_owned(),
            "compass" => dir_short.to_owned(),
            "gamemode" => format_gamemode(p.gamemode).to_owned(),
            "health" => format!("{:.2}", p.health),
            "health_rounded" => format!("{}", p.health.round() as i64),
            "health_scale" => "20".to_owned(),
            "max_health" => format!("{:.2}", p.max_health),
            "max_health_rounded" => format!("{}", p.max_health.round() as i64),
            "absorption" => format!("{:.1}", p.absorption),
            "food_level" => p.food.to_string(),
            "saturation" => format!("{:.1}", p.saturation),
            "level" => p.xp_level.to_string(),
            "exp" => format!("{:.2}", p.xp_progress),
            "total_exp" => p.xp_total.to_string(),
            "exp_to_level" => xp_to_next_level(p.xp_level).to_string(),
            "ping" => p.ping.to_string(),
            "colored_ping" => {
                if p.ping < 80 {
                    format!("&a{}", p.ping)
                } else if p.ping < 180 {
                    format!("&e{}", p.ping)
                } else {
                    format!("&c{}", p.ping)
                }
            }
            "ip" => p.ip.split(':').next().unwrap_or(&p.ip).to_owned(),
            "is_op" => cfg.format_bool(p.op_level > 0).to_owned(),
            "has_empty_slot" => cfg.format_bool(p.empty_slots > 0).to_owned(),
            "empty_slots" => p.empty_slots.to_string(),
            "selected_slot" => p.selected_slot.to_string(),
            "item_in_hand" => strip_namespace(&p.main_hand.id).to_ascii_uppercase(),
            "item_in_hand_name" => {
                if !p.main_hand.display_name.is_empty() {
                    p.main_hand.display_name
                } else {
                    strip_namespace(&p.main_hand.id).replace('_', " ")
                }
            }
            "item_in_offhand" => strip_namespace(&p.off_hand.id).to_ascii_uppercase(),
            "is_flying" => cfg.format_bool(p.flying).to_owned(),
            "allow_flight" => cfg.format_bool(p.may_fly).to_owned(),
            "is_sneaking" => cfg.format_bool(p.sneaking).to_owned(),
            "is_sprinting" => cfg.format_bool(p.sprinting).to_owned(),
            "is_on_ground" => cfg.format_bool(p.on_ground).to_owned(),
            "is_gliding" => cfg.format_bool(p.gliding).to_owned(),
            "is_swimming" => cfg.format_bool(p.swimming).to_owned(),
            "is_sleeping" => cfg.format_bool(p.sleeping).to_owned(),
            "air" | "remaining_air" => p.air.to_string(),
            "walk_speed" => format!("{:.2}", p.walk_speed),
            "fly_speed" => format!("{:.2}", p.fly_speed),
            "light_level" => p.light_block.max(p.light_sky).to_string(),
            "block_light" => p.light_block.to_string(),
            "sky_light" => p.light_sky.to_string(),
            "first_join" => p.first_played_ms.to_string(),
            "first_join_date" => format_ts_ms(p.first_played_ms, cfg),
            "last_join" => p.last_played_ms.to_string(),
            "last_join_date" => format_ts_ms(p.last_played_ms, cfg),
            "has_played_before" => cfg.format_bool(p.played_before).to_owned(),
            "online" | "is_online" => cfg.format_bool(env.is_online(uuid)).to_owned(),
            "client_brand" => p.brand,
            "client_version" => p.client_version,
            "edition" => if p.edition == 1 { "BEDROCK" } else { "JAVA" }.to_owned(),
            _ => return None,
        })
    }
}

// -----------------------------------------------------------------------------
// 2. server
// -----------------------------------------------------------------------------
struct ServerExpansion;

impl Expansion for ServerExpansion {
    fn id(&self) -> &'static str {
        "server"
    }
    fn description(&self) -> &'static str {
        "Server TPS, MSPT, memory, uptime, version, MOTD, and player counts"
    }
    fn resolve(
        &self,
        env: &dyn ResolveEnv,
        cfg: &HubConfig,
        _player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        let m = env.server_metrics();
        if let Some(world_name) = params.strip_prefix("online_") {
            let count = env
                .world_info(world_name)
                .map(|w| w.players)
                .unwrap_or_else(|| {
                    env.online_players()
                        .iter()
                        .filter(|(_, _, w)| w.eq_ignore_ascii_case(world_name))
                        .count() as u32
                });
            return Some(count.to_string());
        }
        if let Some(fmt) = params.strip_prefix("time_") {
            let chrono_fmt = java_date_format_to_chrono(fmt);
            let dt = DateTime::<Utc>::from_timestamp_millis(env.unix_timestamp_ms())
                .map(|u| u.with_timezone(&Local))?;
            return Some(dt.format(&chrono_fmt).to_string());
        }

        let mib = |b: u64| b / (1024 * 1024);
        Some(match params {
            "online" => m.online.to_string(),
            "max_players" => m.max_players.to_string(),
            "tps" => format!("{:.1}", m.tps),
            "tps_1" => format!("{:.1}", m.tps_1),
            "tps_5" => format!("{:.1}", m.tps_5),
            "tps_15" => format!("{:.1}", m.tps_15),
            "tps_1_colored" => colored_tps(m.tps_1),
            "tps_5_colored" => colored_tps(m.tps_5),
            "tps_15_colored" => colored_tps(m.tps_15),
            "mspt" => format!("{:.2}", m.mspt),
            "ram_used" => mib(m.ram_used_bytes).to_string(),
            "ram_free" => mib(m.ram_free_bytes).to_string(),
            "ram_total" => mib(m.ram_total_bytes).to_string(),
            "ram_max" => mib(m.ram_max_bytes).to_string(),
            "uptime" => format_uptime(m.uptime_secs),
            "uptime_seconds" => m.uptime_secs.to_string(),
            "version" => m.version,
            "protocol" => m.protocol.to_string(),
            "software" | "name" => {
                if m.software.is_empty() {
                    "Soulshale".to_owned()
                } else {
                    m.software
                }
            }
            "software_version" => m.software_version,
            "motd" => m.motd,
            "unique_joins" => m.unique_joins.to_string(),
            "has_whitelist" => cfg.format_bool(m.whitelist_on).to_owned(),
            "is_paused" => cfg.format_bool(m.paused).to_owned(),
            "tick" => m.tick.to_string(),
            "total_worlds" => env.all_worlds().len().to_string(),
            _ => return None,
        })
    }
}

// -----------------------------------------------------------------------------
// 3. servertime
// -----------------------------------------------------------------------------
struct ServerTimeExpansion;

impl Expansion for ServerTimeExpansion {
    fn id(&self) -> &'static str {
        "servertime"
    }
    fn description(&self) -> &'static str {
        "Formats the server's current local time using Java SimpleDateFormat patterns"
    }
    fn resolve(
        &self,
        env: &dyn ResolveEnv,
        cfg: &HubConfig,
        _player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        let now_utc = DateTime::<Utc>::from_timestamp_millis(env.unix_timestamp_ms())?;
        let now_local = now_utc.with_timezone(&Local);
        let fmt = if params.is_empty() {
            cfg.chrono_date_format.clone()
        } else {
            java_date_format_to_chrono(params)
        };
        Some(now_local.format(&fmt).to_string())
    }
}

// -----------------------------------------------------------------------------
// 4. localtime
// -----------------------------------------------------------------------------
struct LocalTimeExpansion;

impl Expansion for LocalTimeExpansion {
    fn id(&self) -> &'static str {
        "localtime"
    }
    fn description(&self) -> &'static str {
        "Formats current time with timezone conversion and custom formats"
    }
    fn resolve(
        &self,
        env: &dyn ResolveEnv,
        cfg: &HubConfig,
        _player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        let now_utc = DateTime::<Utc>::from_timestamp_millis(env.unix_timestamp_ms())?;
        let default_fmt = cfg
            .expansion_opt("localtime", "date_format")
            .map(java_date_format_to_chrono)
            .unwrap_or_else(|| cfg.chrono_date_format.clone());

        if params.is_empty() || params == "time" {
            return Some(now_utc.with_timezone(&Local).format(&default_fmt).to_string());
        }
        if let Some(fmt) = params.strip_prefix("time_") {
            let chrono_fmt = java_date_format_to_chrono(fmt);
            return Some(now_utc.with_timezone(&Local).format(&chrono_fmt).to_string());
        }
        if let Some(rest) = params.strip_prefix("timezone_") {
            let (tz, fmt_opt) = match rest.split_once(',') {
                Some((t, f)) => (t, Some(f)),
                None => (rest, None),
            };
            let offset = resolve_timezone_offset(tz, now_utc)?;
            let chrono_fmt = fmt_opt
                .map(java_date_format_to_chrono)
                .unwrap_or(default_fmt);
            return Some(now_utc.with_timezone(&offset).format(&chrono_fmt).to_string());
        }
        None
    }
}

// -----------------------------------------------------------------------------
// 5. world
// -----------------------------------------------------------------------------
struct WorldExpansion;

impl Expansion for WorldExpansion {
    fn id(&self) -> &'static str {
        "world"
    }
    fn description(&self) -> &'static str {
        "World name, time, weather, player count, seed, and dimensions"
    }
    fn resolve(
        &self,
        env: &dyn ResolveEnv,
        cfg: &HubConfig,
        player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        if params == "total_worlds" {
            return Some(env.all_worlds().len().to_string());
        }
        if let Some(target) = params.strip_prefix("exists_") {
            return Some(cfg.format_bool(env.world_info(target).is_some()).to_owned());
        }
        if let Some(target) = params.strip_prefix("players_") {
            let w = env.world_info(target)?;
            return Some(w.players.to_string());
        }

        let target_world_name = if let Some(rest) = params.strip_prefix("name_") {
            return env.world_info(rest).map(|w| w.name);
        } else if let Some(uuid) = player {
            env.player_snapshot(uuid).map(|p| p.world)
        } else {
            env.all_worlds().first().map(|w| w.name.clone())
        }?;

        let w = env.world_info(&target_world_name)?;
        Some(match params {
            "name" => w.name,
            "dimension" => w.dimension,
            "time" => w.time.to_string(),
            "time_in_12_hour" => format_world_time_12h(w.time),
            "time_in_24_hour" => format_world_time_24h(w.time),
            "weather" => format_weather(w.weather, w.raining, w.thundering).to_owned(),
            "is_raining" => cfg.format_bool(w.raining || w.weather == 1).to_owned(),
            "is_thundering" => cfg.format_bool(w.thundering || w.weather == 2).to_owned(),
            "is_clear" => cfg
                .format_bool(!w.raining && !w.thundering && w.weather == 0)
                .to_owned(),
            "players" => w.players.to_string(),
            "seed" => w.seed.to_string(),
            "difficulty" => {
                if w.difficulty.is_empty() {
                    "NORMAL".to_owned()
                } else {
                    w.difficulty
                }
            }
            "environment" => match w.environment {
                1 => "NETHER",
                2 => "THE_END",
                3 => "CUSTOM",
                _ => "NORMAL",
            }
            .to_owned(),
            "min_y" => w.min_y.to_string(),
            "max_y" => (w.min_y + w.height as i32).to_string(),
            "height" => w.height.to_string(),
            _ => return None,
        })
    }
}

// -----------------------------------------------------------------------------
// 6. statistic  (CRITICAL for DeluxeMenus 46 JS requirements!)
// -----------------------------------------------------------------------------
struct StatisticExpansion;

impl Expansion for StatisticExpansion {
    fn id(&self) -> &'static str {
        "statistic"
    }
    fn description(&self) -> &'static str {
        "Vanilla player statistics including hours_played, deaths, kills, and mined blocks"
    }
    fn resolve(
        &self,
        env: &dyn ResolveEnv,
        _cfg: &HubConfig,
        player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        let uuid = player?;
        let p = env.player_snapshot(uuid)?;
        let ticks_played = i64::from(lookup_stat(
            &p,
            &["minecraft:custom:minecraft:play_time", "play_time"],
        ));
        let seconds_played = ticks_played / 20;

        match params {
            "ticks_played" => Some(ticks_played.to_string()),
            "seconds_played" | "time_played:seconds" => Some(seconds_played.to_string()),
            "minutes_played" | "time_played:minutes" => Some((seconds_played / 60).to_string()),
            "hours_played" | "time_played:hours" => Some((seconds_played / 3600).to_string()),
            "days_played" | "time_played:days" => Some((seconds_played / 86_400).to_string()),
            "time_played" => Some(format_duration_short(seconds_played)),
            "deaths" => Some(
                lookup_stat(&p, &["minecraft:custom:minecraft:deaths", "deaths"]).to_string(),
            ),
            "mob_kills" => Some(
                lookup_stat(&p, &["minecraft:custom:minecraft:mob_kills", "mob_kills"]).to_string(),
            ),
            "player_kills" => Some(
                lookup_stat(
                    &p,
                    &["minecraft:custom:minecraft:player_kills", "player_kills"],
                )
                .to_string(),
            ),
            "jump" | "jumps" => {
                Some(lookup_stat(&p, &["minecraft:custom:minecraft:jump", "jump"]).to_string())
            }
            "damage_dealt" => Some(
                lookup_stat(
                    &p,
                    &["minecraft:custom:minecraft:damage_dealt", "damage_dealt"],
                )
                .to_string(),
            ),
            "damage_taken" => Some(
                lookup_stat(
                    &p,
                    &["minecraft:custom:minecraft:damage_taken", "damage_taken"],
                )
                .to_string(),
            ),
            "leave_game" => Some(
                lookup_stat(&p, &["minecraft:custom:minecraft:leave_game", "leave_game"])
                    .to_string(),
            ),
            "sleep_in_bed" => Some(
                lookup_stat(
                    &p,
                    &["minecraft:custom:minecraft:sleep_in_bed", "sleep_in_bed"],
                )
                .to_string(),
            ),
            "fish_caught" => Some(
                lookup_stat(
                    &p,
                    &["minecraft:custom:minecraft:fish_caught", "fish_caught"],
                )
                .to_string(),
            ),
            "animals_bred" => Some(
                lookup_stat(
                    &p,
                    &["minecraft:custom:minecraft:animals_bred", "animals_bred"],
                )
                .to_string(),
            ),
            "traded_with_villager" => Some(
                lookup_stat(
                    &p,
                    &[
                        "minecraft:custom:minecraft:traded_with_villager",
                        "traded_with_villager",
                    ],
                )
                .to_string(),
            ),
            "walk_one_cm" => Some(
                lookup_stat(&p, &["minecraft:custom:minecraft:walk_one_cm", "walk_one_cm"])
                    .to_string(),
            ),
            "sprint_one_cm" => Some(
                lookup_stat(
                    &p,
                    &["minecraft:custom:minecraft:sprint_one_cm", "sprint_one_cm"],
                )
                .to_string(),
            ),
            "fly_one_cm" => Some(
                lookup_stat(&p, &["minecraft:custom:minecraft:fly_one_cm", "fly_one_cm"])
                    .to_string(),
            ),
            "swim_one_cm" => Some(
                lookup_stat(&p, &["minecraft:custom:minecraft:swim_one_cm", "swim_one_cm"])
                    .to_string(),
            ),
            "boat_one_cm" => Some(
                lookup_stat(&p, &["minecraft:custom:minecraft:boat_one_cm", "boat_one_cm"])
                    .to_string(),
            ),
            "fall_one_cm" => Some(
                lookup_stat(&p, &["minecraft:custom:minecraft:fall_one_cm", "fall_one_cm"])
                    .to_string(),
            ),
            "mine_block" => {
                let sum: i64 = p
                    .stats
                    .iter()
                    .filter(|(k, _)| k.starts_with("minecraft:mined:"))
                    .map(|(_, &v)| i64::from(v))
                    .sum();
                Some(sum.to_string())
            }
            "use_item" => {
                let sum: i64 = p
                    .stats
                    .iter()
                    .filter(|(k, _)| k.starts_with("minecraft:used:"))
                    .map(|(_, &v)| i64::from(v))
                    .sum();
                Some(sum.to_string())
            }
            "craft_item" => {
                let sum: i64 = p
                    .stats
                    .iter()
                    .filter(|(k, _)| k.starts_with("minecraft:crafted:"))
                    .map(|(_, &v)| i64::from(v))
                    .sum();
                Some(sum.to_string())
            }
            other => {
                if let Some((cat, sub)) = other.split_once(':') {
                    let prefix = match cat.to_ascii_lowercase().as_str() {
                        "mine_block" | "mined" => "minecraft:mined",
                        "use_item" | "used" => "minecraft:used",
                        "craft_item" | "crafted" => "minecraft:crafted",
                        "break_item" | "broken" => "minecraft:broken",
                        "pickup" | "picked_up" => "minecraft:picked_up",
                        "drop" | "dropped" => "minecraft:dropped",
                        "kill_entity" | "killed" => "minecraft:killed",
                        "entity_killed_by" | "killed_by" => "minecraft:killed_by",
                        "custom" => "minecraft:custom",
                        _ => return p.stats.get(other).map(i32::to_string),
                    };
                    let sub_lower = sub.to_ascii_lowercase();
                    let full = if sub_lower.contains(':') {
                        format!("{prefix}:{sub_lower}")
                    } else {
                        format!("{prefix}:minecraft:{sub_lower}")
                    };
                    let val = p
                        .stats
                        .get(&full)
                        .or_else(|| p.stats.get(other))
                        .copied()
                        .unwrap_or(0);
                    return Some(val.to_string());
                }
                let custom_key = format!("minecraft:custom:minecraft:{}", other.to_ascii_lowercase());
                Some(
                    p.stats
                        .get(&custom_key)
                        .or_else(|| p.stats.get(other))
                        .copied()
                        .unwrap_or(0)
                        .to_string(),
                )
            }
        }
    }
}

// -----------------------------------------------------------------------------
// 7. advancements
// -----------------------------------------------------------------------------
struct AdvancementsExpansion;

impl Expansion for AdvancementsExpansion {
    fn id(&self) -> &'static str {
        "advancements"
    }
    fn description(&self) -> &'static str {
        "Player advancement completion count, percentage, and checks"
    }
    fn resolve(
        &self,
        env: &dyn ResolveEnv,
        cfg: &HubConfig,
        player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        let p = env.player_snapshot(player?)?;
        if let Some(key) = params
            .strip_prefix("done_")
            .or_else(|| params.strip_prefix("has_"))
        {
            let full = if key.contains(':') {
                key.to_owned()
            } else {
                format!("minecraft:{key}")
            };
            let done = p.advancements_done.contains(&full) || p.advancements_done.contains(key);
            return Some(cfg.format_bool(done).to_owned());
        }
        match params {
            "completed_amount" | "done" => Some(p.advancements_done.len().to_string()),
            "total_amount" | "total" => Some(p.total_advancements.to_string()),
            "progress_percent" | "percent" => {
                if p.total_advancements == 0 {
                    Some("0".to_owned())
                } else {
                    let pct = (p.advancements_done.len() as f64 / p.total_advancements as f64) * 100.0;
                    Some(format!("{pct:.1}"))
                }
            }
            _ => None,
        }
    }
}

// -----------------------------------------------------------------------------
// 8. armor
// -----------------------------------------------------------------------------
struct ArmorExpansion;

impl Expansion for ArmorExpansion {
    fn id(&self) -> &'static str {
        "armor"
    }
    fn description(&self) -> &'static str {
        "Equipped armor material, name, durability, and percentage"
    }
    fn resolve(
        &self,
        env: &dyn ResolveEnv,
        cfg: &HubConfig,
        player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        let p = env.player_snapshot(player?)?;
        if params == "all_equipped" {
            let all = p.armor.iter().all(|a| !a.id.is_empty() && a.id != "minecraft:air");
            return Some(cfg.format_bool(all).to_owned());
        }
        for (idx, prefix) in [(0, "helmet"), (1, "chestplate"), (2, "leggings"), (3, "boots")] {
            if params == prefix {
                return format_armor_item(&p.armor[idx], "");
            }
            if let Some(rest) = params
                .strip_prefix(prefix)
                .and_then(|s| s.strip_prefix('_'))
            {
                return format_armor_item(&p.armor[idx], rest);
            }
        }
        None
    }
}

// -----------------------------------------------------------------------------
// 9. teams
// -----------------------------------------------------------------------------
struct TeamsExpansion;

impl Expansion for TeamsExpansion {
    fn id(&self) -> &'static str {
        "teams"
    }
    fn description(&self) -> &'static str {
        "Main scoreboard team name, prefix, suffix, color, and options"
    }
    fn resolve(
        &self,
        env: &dyn ResolveEnv,
        cfg: &HubConfig,
        player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        let p = env.player_snapshot(player?)?;
        let team = env.team_of(&p.name);
        if params == "in_team" {
            return Some(cfg.format_bool(team.is_some()).to_owned());
        }
        let t = team?;
        Some(match params {
            "name" => t.name,
            "display_name" => t.display_name,
            "prefix" => t.prefix,
            "suffix" => t.suffix,
            "color" => t.color,
            "members_count" => t.member_count.to_string(),
            "friendly_fire" => cfg.format_bool(t.friendly_fire).to_owned(),
            "collision_rule" => t.collision_rule,
            "nametag_visibility" => t.nametag_visibility,
            _ => return None,
        })
    }
}

// -----------------------------------------------------------------------------
// 10. playerlist
// -----------------------------------------------------------------------------
struct PlayerListExpansion;

impl Expansion for PlayerListExpansion {
    fn id(&self) -> &'static str {
        "playerlist"
    }
    fn description(&self) -> &'static str {
        "Online player lists, counts per world, and average ping"
    }
    fn resolve(
        &self,
        env: &dyn ResolveEnv,
        _cfg: &HubConfig,
        _player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        let players = env.online_players();
        if let Some(world) = params.strip_prefix("online_") {
            let count = players
                .iter()
                .filter(|(_, _, w)| w.eq_ignore_ascii_case(world))
                .count();
            return Some(count.to_string());
        }
        if let Some(world) = params.strip_prefix("list_")
            && world != "sorted"
        {
            let names: Vec<&str> = players
                .iter()
                .filter(|(_, _, w)| w.eq_ignore_ascii_case(world))
                .map(|(_, n, _)| n.as_str())
                .collect();
            return Some(names.join(", "));
        }

        match params {
            "online" | "all" | "amount" => Some(players.len().to_string()),
            "max" => Some(env.server_metrics().max_players.to_string()),
            "list" => {
                let names: Vec<&str> = players.iter().map(|(_, n, _)| n.as_str()).collect();
                Some(names.join(", "))
            }
            "list_sorted" => {
                let mut names: Vec<&str> = players.iter().map(|(_, n, _)| n.as_str()).collect();
                names.sort_unstable();
                Some(names.join(", "))
            }
            "random" => {
                if players.is_empty() {
                    return Some(String::new());
                }
                let idx = (env.unix_timestamp_ms().unsigned_abs() as usize) % players.len();
                Some(players[idx].1.clone())
            }
            "ping_avg" => {
                if players.is_empty() {
                    return Some("0".to_owned());
                }
                let sum: i64 = players
                    .iter()
                    .filter_map(|(u, _, _)| env.player_snapshot(*u))
                    .map(|s| i64::from(s.ping))
                    .sum();
                Some((sum / players.len() as i64).to_string())
            }
            _ => None,
        }
    }
}

// -----------------------------------------------------------------------------
// 11. playertime
// -----------------------------------------------------------------------------
struct PlayerTimeExpansion;

impl Expansion for PlayerTimeExpansion {
    fn id(&self) -> &'static str {
        "playertime"
    }
    fn description(&self) -> &'static str {
        "Player-relative time, fixed offset, and personal weather"
    }
    fn resolve(
        &self,
        env: &dyn ResolveEnv,
        cfg: &HubConfig,
        player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        let p = env.player_snapshot(player?)?;
        let world_time = env.world_info(&p.world).map(|w| w.time).unwrap_or(0);
        let effective_time = if p.player_time_fixed {
            p.player_time
        } else {
            world_time + p.player_time
        };
        let day_ticks = effective_time.rem_euclid(24_000);
        Some(match params {
            "time" => effective_time.to_string(),
            "time_12" => format_world_time_12h(effective_time),
            "time_24" => format_world_time_24h(effective_time),
            "offset" => p.player_time.to_string(),
            "fixed" => cfg.format_bool(p.player_time_fixed).to_owned(),
            "is_relative" => cfg.format_bool(!p.player_time_fixed).to_owned(),
            "weather" => match p.player_weather {
                1 => "CLEAR",
                2 => "DOWNFALL",
                _ => "WORLD",
            }
            .to_owned(),
            "is_day" => cfg.format_bool(day_ticks < 12_542).to_owned(),
            "is_night" => cfg.format_bool(day_ticks >= 12_542).to_owned(),
            _ => return None,
        })
    }
}
