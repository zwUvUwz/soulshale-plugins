//! CoreProtect parameter grammar parser, duration parser, and time formatting.
//!
//! Supports full CoreProtect syntax:
//! - `u:<user1,user2>` / `user:...`
//! - `t:<1w2d3h4m5s>` / `t:<2w,5d,7h,2m,10s>` / `t:<2.5h>` / `t:<1h-2h>`
//! - `r:<radius|#global|#world|worldname>` / `radius:...`
//! - `a:<+block|-block|block|click|container|+container|-container|chat|command|session|+session|-session|kill|item|+item|-item|sign|username>`
//! - `i:<block1,block2>` / `include:...`
//! - `e:<block_or_user1,...>` / `exclude:...`
//! - Flags: `#preview`, `#verbose`, `#silent`, `#count`

use crate::error::{AuditResult, BlockAuditError};

/// Target action filter parsed from `a:<...>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActionFilter {
    /// Block place + break (`a:block`).
    Block,
    /// Block place only (`a:+block`).
    BlockPlace,
    /// Block break only (`a:-block`).
    BlockBreak,
    /// Block interactions (`a:click` / `a:interaction`).
    Click,
    /// Entity kills (`a:kill`).
    Kill,
    /// Container add + remove (`a:container`).
    Container,
    /// Container add only (`a:+container`).
    ContainerAdd,
    /// Container remove only (`a:-container`).
    ContainerRemove,
    /// Item drop + pickup (`a:item` / `a:inventory`).
    Item,
    /// Item pickup (`a:+item`).
    ItemPickup,
    /// Item drop (`a:-item`).
    ItemDrop,
    /// Player chat messages (`a:chat`).
    Chat,
    /// Player commands (`a:command`).
    Command,
    /// Player login + logout (`a:session`).
    Session,
    /// Player login only (`a:+session`).
    SessionLogin,
    /// Player logout only (`a:-session`).
    SessionLogout,
    /// Sign edits (`a:sign`).
    Sign,
    /// Username change history (`a:username`).
    Username,
}

impl ActionFilter {
    /// Parses a CoreProtect `a:` action specifier.
    pub fn parse(raw: &str) -> AuditResult<Self> {
        let lower = raw.trim().to_ascii_lowercase();
        match lower.as_str() {
            "block" | "blocks" => Ok(Self::Block),
            "+block" | "+blocks" | "place" | "placed" => Ok(Self::BlockPlace),
            "-block" | "-blocks" | "break" | "broke" => Ok(Self::BlockBreak),
            "click" | "clicks" | "interaction" | "interactions" => Ok(Self::Click),
            "kill" | "kills" => Ok(Self::Kill),
            "container" | "containers" => Ok(Self::Container),
            "+container" | "+containers" => Ok(Self::ContainerAdd),
            "-container" | "-containers" => Ok(Self::ContainerRemove),
            "item" | "items" | "inventory" => Ok(Self::Item),
            "+item" | "+items" | "+inventory" | "pickup" => Ok(Self::ItemPickup),
            "-item" | "-items" | "-inventory" | "drop" => Ok(Self::ItemDrop),
            "chat" | "message" | "messages" => Ok(Self::Chat),
            "command" | "commands" => Ok(Self::Command),
            "session" | "sessions" => Ok(Self::Session),
            "+session" | "+sessions" | "login" => Ok(Self::SessionLogin),
            "-session" | "-sessions" | "logout" => Ok(Self::SessionLogout),
            "sign" | "signs" => Ok(Self::Sign),
            "username" | "usernames" => Ok(Self::Username),
            _ => Err(BlockAuditError::InvalidQuery(format!(
                "\"{raw}\" is not a valid action."
            ))),
        }
    }

    /// Canonical display label for this action filter.
    pub fn label(self) -> &'static str {
        match self {
            Self::Block => "block",
            Self::BlockPlace => "+block",
            Self::BlockBreak => "-block",
            Self::Click => "click",
            Self::Kill => "kill",
            Self::Container => "container",
            Self::ContainerAdd => "+container",
            Self::ContainerRemove => "-container",
            Self::Item => "item",
            Self::ItemPickup => "+item",
            Self::ItemDrop => "-item",
            Self::Chat => "chat",
            Self::Command => "command",
            Self::Session => "session",
            Self::SessionLogin => "+session",
            Self::SessionLogout => "-session",
            Self::Sign => "sign",
            Self::Username => "username",
        }
    }
}

/// Radius / spatial scope parsed from `r:<...>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RadiusSpec {
    /// Cubic radius in blocks around the sender's position.
    Blocks(i32),
    /// Global lookup/rollback across all worlds (`r:#global`).
    Global,
    /// Entire current world (`r:#world`).
    CurrentWorld,
    /// Specific named world (`r:world_nether` or `r:#world_nether`).
    World(String),
}

/// Time window parsed from `t:<...>` as inclusive Unix epoch seconds `[min_time, max_time]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeRange {
    /// Earliest Unix timestamp (seconds, inclusive).
    pub min_time: i64,
    /// Optional latest Unix timestamp (seconds, inclusive; `None` means up to now).
    pub max_time: Option<i64>,
    /// Primary lookback duration in seconds (for display).
    pub duration_secs: i64,
}

/// Parsed CoreProtect command parameters.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedParams {
    /// Target usernames (`u:Notch,Steve`).
    pub users: Vec<String>,
    /// Excluded usernames or blocks (`e:stone,Notch`).
    pub excludes: Vec<String>,
    /// Included block/material/entity names (`i:stone,diamond_ore`).
    pub includes: Vec<String>,
    /// Optional time range (`t:1h30m` or `t:1h-2h`).
    pub time: Option<TimeRange>,
    /// Optional radius/world scope (`r:10`, `r:#global`, `r:#world`).
    pub radius: Option<RadiusSpec>,
    /// Optional action filter (`a:+block`, `a:container`, etc.).
    pub action: Option<ActionFilter>,
    /// `#preview` flag.
    pub preview: bool,
    /// `#verbose` flag.
    pub verbose: bool,
    /// `#silent` flag.
    pub silent: bool,
    /// `#count` flag.
    pub count_only: bool,
    /// Raw time token string for display messages.
    pub raw_time: Option<String>,
}

/// Parses CoreProtect duration syntax (e.g. `1w2d3h4m5s`, `2w,5d,7h`, `2.5h`, `30m`) into seconds.
pub fn parse_duration_secs(raw: &str) -> AuditResult<i64> {
    let cleaned = raw.trim().replace(',', "").to_ascii_lowercase();
    if cleaned.is_empty() {
        return Err(BlockAuditError::InvalidQuery(
            "Time duration cannot be empty.".to_owned(),
        ));
    }

    let mut total_secs: f64 = 0.0;
    let mut num_buf = String::new();
    let mut matched_any = false;

    for ch in cleaned.chars() {
        if ch.is_ascii_digit() || ch == '.' {
            num_buf.push(ch);
            continue;
        }
        let mult = match ch {
            's' => 1.0,
            'm' => 60.0,
            'h' => 3_600.0,
            'd' => 86_400.0,
            'w' => 604_800.0,
            'y' => 31_536_000.0,
            _ => {
                return Err(BlockAuditError::InvalidQuery(format!(
                    "Invalid time unit '{ch}' in \"{raw}\"."
                )));
            }
        };
        if num_buf.is_empty() {
            return Err(BlockAuditError::InvalidQuery(format!(
                "Missing numeric value before '{ch}' in \"{raw}\"."
            )));
        }
        let val: f64 = num_buf.parse().map_err(|_| {
            BlockAuditError::InvalidQuery(format!("Invalid number \"{num_buf}\" in \"{raw}\"."))
        })?;
        if val < 0.0 || !val.is_finite() {
            return Err(BlockAuditError::InvalidQuery(format!(
                "Invalid duration value in \"{raw}\"."
            )));
        }
        total_secs += val * mult;
        num_buf.clear();
        matched_any = true;
    }

    if !num_buf.is_empty() {
        // Bare number without unit defaults to seconds if nothing else matched.
        if !matched_any {
            let val: f64 = num_buf.parse().map_err(|_| {
                BlockAuditError::InvalidQuery(format!("Invalid time \"{raw}\"."))
            })?;
            if val < 0.0 || !val.is_finite() {
                return Err(BlockAuditError::InvalidQuery(format!(
                    "Invalid duration value in \"{raw}\"."
                )));
            }
            total_secs = val;
            matched_any = true;
        } else {
            return Err(BlockAuditError::InvalidQuery(format!(
                "Trailing number without unit in \"{raw}\"."
            )));
        }
    }

    if !matched_any || total_secs <= 0.0 {
        return Err(BlockAuditError::InvalidQuery(format!(
            "Time \"{raw}\" must be greater than 0 seconds."
        )));
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "clamped positive duration seconds fit safely in i64"
    )]
    let secs = total_secs.round().min(3_153_600_000.0) as i64;
    Ok(secs.max(1))
}

/// Normalizes a Minecraft material/entity name to lowercase `minecraft:<name>` when unnamespaced.
pub fn normalize_material_name(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.contains(':') {
        trimmed
    } else {
        format!("minecraft:{trimmed}")
    }
}

/// Strips the leading `minecraft:` prefix for concise CoreProtect-style chat display.
pub fn short_material_name(material: &str) -> &str {
    material.strip_prefix("minecraft:").unwrap_or(material)
}

/// Parses CoreProtect parameter tokens into [`ParsedParams`].
pub fn parse_params(tokens: &[&str], now_epoch_sec: i64) -> AuditResult<ParsedParams> {
    let mut parsed = ParsedParams::default();

    for raw_token in tokens {
        let token = raw_token.trim();
        if token.is_empty() {
            continue;
        }

        // Hash flags: #preview, #verbose, #silent, #count
        if token.starts_with('#') {
            match token.to_ascii_lowercase().as_str() {
                "#preview" => parsed.preview = true,
                "#verbose" => parsed.verbose = true,
                "#silent" => parsed.silent = true,
                "#count" | "#sum" => parsed.count_only = true,
                _ => {
                    return Err(BlockAuditError::InvalidQuery(format!(
                        "Unknown flag \"{token}\"."
                    )));
                }
            }
            continue;
        }

        let Some((prefix, value)) = token.split_once(':') else {
            return Err(BlockAuditError::InvalidQuery(format!(
                "Invalid parameter \"{token}\". Expected key:value (e.g. u:, t:, r:, a:, i:, e:)."
            )));
        };

        let key = prefix.to_ascii_lowercase();
        let val = value.trim();
        if val.is_empty() {
            return Err(BlockAuditError::InvalidQuery(format!(
                "Parameter \"{prefix}:\" requires a value."
            )));
        }

        match key.as_str() {
            "u" | "user" | "users" | "p" => {
                for item in val.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    parsed.users.push(item.to_owned());
                }
            }
            "t" | "time" => {
                parsed.raw_time = Some(val.to_owned());
                if let Some((left, right)) = val.split_once('-') {
                    let s1 = parse_duration_secs(left)?;
                    let s2 = parse_duration_secs(right)?;
                    let older = s1.max(s2);
                    let newer = s1.min(s2);
                    parsed.time = Some(TimeRange {
                        min_time: now_epoch_sec.saturating_sub(older),
                        max_time: Some(now_epoch_sec.saturating_sub(newer)),
                        duration_secs: older,
                    });
                } else {
                    let secs = parse_duration_secs(val)?;
                    parsed.time = Some(TimeRange {
                        min_time: now_epoch_sec.saturating_sub(secs),
                        max_time: None,
                        duration_secs: secs,
                    });
                }
            }
            "r" | "radius" => {
                let lower = val.to_ascii_lowercase();
                if lower == "#global" || lower == "global" {
                    parsed.radius = Some(RadiusSpec::Global);
                } else if lower == "#world" || lower == "world" {
                    if lower == "#world" {
                        parsed.radius = Some(RadiusSpec::CurrentWorld);
                    } else {
                        parsed.radius = Some(RadiusSpec::World(val.to_owned()));
                    }
                } else if let Some(world_name) = val.strip_prefix('#') {
                    if world_name.eq_ignore_ascii_case("worldedit")
                        || world_name.eq_ignore_ascii_case("we")
                    {
                        return Err(BlockAuditError::InvalidQuery(
                            "WorldEdit selection not found.".to_owned(),
                        ));
                    }
                    if world_name.is_empty() {
                        return Err(BlockAuditError::InvalidQuery(
                            "Please enter a valid radius.".to_owned(),
                        ));
                    }
                    parsed.radius = Some(RadiusSpec::World(world_name.to_owned()));
                } else if let Ok(blocks) = val.parse::<i32>() {
                    if blocks < 0 {
                        return Err(BlockAuditError::InvalidQuery(
                            "Please enter a valid radius.".to_owned(),
                        ));
                    }
                    parsed.radius = Some(RadiusSpec::Blocks(blocks));
                } else {
                    // Named world (e.g. r:world_nether)
                    parsed.radius = Some(RadiusSpec::World(val.to_owned()));
                }
            }
            "a" | "action" => {
                parsed.action = Some(ActionFilter::parse(val)?);
            }
            "i" | "include" | "b" | "block" | "blocks" => {
                for item in val.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    parsed.includes.push(normalize_material_name(item));
                }
            }
            "e" | "exclude" => {
                for item in val.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    parsed.excludes.push(item.to_owned());
                }
            }
            _ => {
                return Err(BlockAuditError::InvalidQuery(format!(
                    "Unknown parameter \"{prefix}:\"."
                )));
            }
        }
    }

    Ok(parsed)
}

/// Formats an elapsed time in seconds into CoreProtect's compact relative style (`0.25/m`, `1.50/h`, `3.10/d`).
pub fn format_time_ago(elapsed_secs: i64) -> String {
    let secs = elapsed_secs.max(0);
    #[allow(clippy::cast_precision_loss, reason = "display-only relative duration")]
    let f = secs as f64;
    if secs < 60 {
        format!("{secs}s ago")
    } else if secs < 3_600 {
        format!("{:.2}/m ago", f / 60.0)
    } else if secs < 86_400 {
        format!("{:.2}/h ago", f / 3_600.0)
    } else {
        format!("{:.2}/d ago", f / 86_400.0)
    }
}

/// Splits a Minecraft block state string (`minecraft:oak_log[axis=y,waterlogged=false]`)
/// into `(normalized_material, sorted_properties)`.
pub fn split_block_state_text(state_text: &str) -> (String, Vec<String>) {
    let trimmed = state_text.trim();
    if let Some((mat, rest)) = trimmed.split_once('[') {
        let material = normalize_material_name(mat);
        let props_raw = rest.trim_end_matches(']');
        let props: Vec<String> = props_raw
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        (material, props)
    } else {
        (normalize_material_name(trimmed), Vec::new())
    }
}

/// Reconstructs a full Minecraft block state string from material and `co_blockdata_map` properties.
pub fn reconstruct_block_state_text(material: &str, props: &[String]) -> String {
    let mat = normalize_material_name(material);
    if props.is_empty() {
        mat
    } else {
        format!("{mat}[{}]", props.join(","))
    }
}

/// Encodes `co_blockdata_map` IDs into CoreProtect's comma-separated ASCII BLOB format (`b"1,2"`).
pub fn encode_blockdata_blob(ids: &[i64]) -> Option<Vec<u8>> {
    if ids.is_empty() {
        return None;
    }
    let joined: Vec<String> = ids.iter().map(i64::to_string).collect();
    Some(joined.join(",").into_bytes())
}

/// Decodes CoreProtect's comma-separated ASCII `blockdata` BLOB (`b"1,2"`) into `co_blockdata_map` IDs.
pub fn decode_blockdata_blob(blob: &[u8]) -> Vec<i64> {
    let Ok(text) = std::str::from_utf8(blob) else {
        return Vec::new();
    };
    text.split(',')
        .map(str::trim)
        .filter_map(|part| part.parse::<i64>().ok())
        .collect()
}
