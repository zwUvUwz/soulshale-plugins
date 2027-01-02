//! Built-in TAB placeholders, `%animation:<name>%`, `%condition:<name>%`,
//! `placeholder-output-replacements`, and delegation to `soulshale.services`.

use std::collections::HashMap;

use chrono::{Duration, Local};
use soulshale_plugin::Uuid;
use soulshale_plugin::services;

use crate::animations::AnimationEngine;
use crate::conditions::{ConditionContext, evaluate_condition_list};
use crate::config::TabState;

/// Snapshot of a player's live server context used for placeholder & condition resolution.
///
/// Pure data (no host handles) so it can be evaluated concurrently and unit-tested offline.
#[derive(Clone, Debug)]
pub struct PlayerSnapshot {
    pub uuid: Uuid,
    pub uuid_str: String,
    pub name: String,
    pub world: String,
    pub ping: i32,
    pub group: String,
    pub groups: Vec<String>,
    pub prefix: String,
    pub suffix: String,
    pub online: usize,
    pub max_players: u32,
    pub world_online: usize,
    pub staff_online: usize,
    pub tps: f64,
    pub tps_1s: f64,
    pub tps_5s: f64,
    pub tps_1m: f64,
    pub tps_5m: f64,
    pub tps_15m: f64,
    pub mspt: f64,
    pub memory_used_mb: u64,
    pub memory_max_mb: u64,
    pub memory_free_mb: u64,
    pub protocol: i32,
    pub bedrock: bool,
    pub health: f64,
    pub max_health: f64,
    pub is_staff: bool,
    pub op_level: u32,
}

impl Default for PlayerSnapshot {
    fn default() -> Self {
        Self {
            uuid: Uuid::from_u128(0),
            uuid_str: "00000000-0000-0000-0000-000000000000".to_owned(),
            name: String::new(),
            world: "world".to_owned(),
            ping: 0,
            group: "default".to_owned(),
            groups: vec!["default".to_owned()],
            prefix: String::new(),
            suffix: String::new(),
            online: 0,
            max_players: 100,
            world_online: 0,
            staff_online: 0,
            tps: 20.0,
            tps_1s: 20.0,
            tps_5s: 20.0,
            tps_1m: 20.0,
            tps_5m: 20.0,
            tps_15m: 20.0,
            mspt: 0.0,
            memory_used_mb: 0,
            memory_max_mb: 0,
            memory_free_mb: 0,
            protocol: 769,
            bedrock: false,
            health: 20.0,
            max_health: 20.0,
            is_staff: false,
            op_level: 0,
        }
    }
}

/// Resolution environment combining loaded config, animations, player snapshot, current clock,
/// and pluggable host/permission delegates.
pub struct ResolveEnv<'a> {
    pub state: &'a TabState,
    pub animations: &'a AnimationEngine,
    pub player: &'a PlayerSnapshot,
    pub now_ms: u64,
    pub date_str: &'a str,
    pub time_str: &'a str,
    pub external_resolver: &'a dyn Fn(Option<Uuid>, &str) -> String,
    pub perm_checker: &'a dyn Fn(&str) -> bool,
}

impl std::fmt::Debug for ResolveEnv<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolveEnv")
            .field("player", &self.player.name)
            .field("world", &self.player.world)
            .field("now_ms", &self.now_ms)
            .finish()
    }
}

impl ConditionContext for ResolveEnv<'_> {
    fn resolve(&self, text: &str) -> String {
        self.resolve_text(text)
    }

    fn has_permission(&self, node: &str) -> bool {
        (self.perm_checker)(node)
    }
}

impl<'a> ResolveEnv<'a> {
    /// Resolves animations, custom `%condition:<name>%`, built-in TAB placeholders,
    /// external `soulshale.services` placeholders, and `placeholder-output-replacements`.
    pub fn resolve_text(&self, input: &str) -> String {
        self.resolve_depth(input, 0)
    }

    fn resolve_depth(&self, input: &str, depth: usize) -> String {
        if input.is_empty() || depth > 4 || !input.contains('%') {
            return input.to_owned();
        }

        // 1. Expand `%animation:<name>%` first so animated frames may contain dynamic placeholders.
        let mut text = self.animations.expand(input, self.now_ms);

        // 2. Expand `%condition:<name>%` from `config.yml` `conditions:`.
        if text.contains("%condition:") && !self.state.config.conditions.is_empty() {
            text = self.expand_conditions(&text, depth);
        }

        // 3. Expand built-in TAB placeholders (with output replacements).
        text = self.expand_builtins(&text);

        // 4. Delegate any remaining `%<ident>%` placeholders to `soulshale.services` (e.g. PlaceholderHub / LuckPerms / Vault).
        if has_placeholder_token(&text) {
            let resolved = (self.external_resolver)(Some(self.player.uuid), &text);
            text = self.apply_output_replacements(&text, &resolved);
        }

        text
    }

    fn expand_conditions(&self, input: &str, depth: usize) -> String {
        let mut out = String::with_capacity(input.len());
        let mut rest = input;

        while let Some(start) = rest.find("%condition:") {
            out.push_str(&rest[..start]);
            let after = &rest[start + "%condition:".len()..];
            if let Some(end) = after.find('%') {
                let name = &after[..end];
                if let Some(def) = self.state.config.conditions.get(name) {
                    let matched = evaluate_condition_list(&def.conditions, def.is_or, self);
                    let branch = if matched {
                        &def.true_text
                    } else {
                        &def.false_text
                    };
                    out.push_str(&self.resolve_depth(branch, depth + 1));
                } else {
                    out.push_str(&rest[start..start + "%condition:".len() + end + 1]);
                }
                rest = &after[end + 1..];
            } else {
                out.push_str(&rest[start..]);
                return out;
            }
        }
        out.push_str(rest);
        out
    }

    fn expand_builtins(&self, input: &str) -> String {
        let mut out = String::with_capacity(input.len());
        let mut rest = input;

        while let Some(open) = rest.find('%') {
            out.push_str(&rest[..open]);
            let after_open = &rest[open + 1..];
            let Some(close) = after_open.find('%') else {
                out.push_str(&rest[open..]);
                return out;
            };
            let token = &after_open[..close];
            let full_token = &rest[open..open + close + 2];

            if let Some(value) = self.resolve_builtin_token(token) {
                let replaced = self.replace_output(full_token, &value);
                out.push_str(&replaced);
            } else {
                out.push_str(full_token);
            }
            rest = &after_open[close + 1..];
        }

        out.push_str(rest);
        out
    }

    fn resolve_builtin_token(&self, token: &str) -> Option<String> {
        let p = self.player;
        match token {
            "player" => Some(p.name.clone()),
            "world" => Some(p.world.clone()),
            "online" | "server_online" => Some(p.online.to_string()),
            "maxplayers" | "server_max_players" => Some(p.max_players.to_string()),
            "worldonline" => Some(p.world_online.to_string()),
            "staffonline" => Some(p.staff_online.to_string()),
            "ping" | "player_ping" => Some(p.ping.to_string()),
            "tps" | "server_tps" | "server_tps_1" => Some(format!("{:.1}", p.tps.min(20.0))),
            "tps_1s" | "server_tps_1s" => Some(format!("{:.1}", p.tps_1s.min(20.0))),
            "tps_5s" | "server_tps_5s" => Some(format!("{:.1}", p.tps_5s.min(20.0))),
            "tps_1m" | "server_tps_1m" => Some(format!("{:.1}", p.tps_1m.min(20.0))),
            "tps_5m" | "server_tps_5m" => Some(format!("{:.1}", p.tps_5m.min(20.0))),
            "tps_15m" | "server_tps_15m" => Some(format!("{:.1}", p.tps_15m.min(20.0))),
            "server_tps_colored" | "server_tps_1_colored" => Some(format_colored_tps(p.tps)),
            "server_tps_1s_colored" => Some(format_colored_tps(p.tps_1s)),
            "server_tps_5s_colored" => Some(format_colored_tps(p.tps_5s)),
            "server_tps_1m_colored" => Some(format_colored_tps(p.tps_1m)),
            "server_tps_5m_colored" => Some(format_colored_tps(p.tps_5m)),
            "server_tps_15m_colored" => Some(format_colored_tps(p.tps_15m)),
            "mspt" => Some(format!("{:.1}", p.mspt)),
            "memory-used" | "server_ram_used" | "server_ram_total" => {
                Some(p.memory_used_mb.to_string())
            }
            "memory-max" | "server_ram_max" => Some(p.memory_max_mb.to_string()),
            "memory-free" | "server_ram_free" => Some(p.memory_free_mb.to_string()),
            "group" => Some(p.group.clone()),
            "luckperms-prefix" | "luckperms_prefix" | "vault-prefix" | "vault_prefix" => {
                Some(p.prefix.clone())
            }
            "luckperms-suffix" | "luckperms_suffix" | "vault-suffix" | "vault_suffix" => {
                Some(p.suffix.clone())
            }
            "player-version-id" => Some(p.protocol.to_string()),
            "bedrock" => Some(if p.bedrock { "true" } else { "false" }.to_owned()),
            "health" | "player_health" => Some(format!("{:.0}", p.health)),
            "player_max_health" => Some(format!("{:.0}", p.max_health)),
            "date" => Some(self.date_str.to_owned()),
            "time" => Some(self.time_str.to_owned()),
            other => {
                if let Some(fmt) = other
                    .strip_prefix("server_time_")
                    .or_else(|| other.strip_prefix("servertime_"))
                {
                    let pattern = fmt.trim();
                    if !pattern.is_empty() && !pattern.starts_with('<') {
                        return Some(format_java_time(
                            pattern,
                            self.state.config.placeholders.time_offset_hours,
                        ));
                    }
                }
                if let Some(prop) = other.strip_prefix("tab_") {
                    return self
                        .state
                        .resolve_property(&p.uuid_str, &p.name, &p.group, &p.world, prop)
                        .map(str::to_owned);
                }
                None
            }
        }
    }

    fn replace_output(&self, placeholder: &str, value: &str) -> String {
        if let Some(map) = self
            .state
            .config
            .placeholder_output_replacements
            .get(placeholder)
            && let Some(mapped) = lookup_replacement(map, value)
        {
            return mapped.to_owned();
        }
        value.to_owned()
    }

    fn apply_output_replacements(&self, template: &str, resolved: &str) -> String {
        if self.state.config.placeholder_output_replacements.is_empty() {
            return resolved.to_owned();
        }
        // If the entire template was a single placeholder like `%essentials_vanished%`, apply
        // its replacement map directly to the resolved output.
        if let Some(map) = self
            .state
            .config
            .placeholder_output_replacements
            .get(template.trim())
            && let Some(mapped) = lookup_replacement(map, resolved)
        {
            return mapped.to_owned();
        }
        resolved.to_owned()
    }
}

fn has_placeholder_token(text: &str) -> bool {
    let mut rest = text;
    while let Some(open) = rest.find('%') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('%') else {
            return false;
        };
        let token = &after[..close];
        if !token.is_empty()
            && !token.bytes().any(|b| b.is_ascii_whitespace())
            && token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.' | b'/'))
        {
            return true;
        }
        rest = &after[close + 1..];
    }
    false
}

fn lookup_replacement<'a>(map: &'a HashMap<String, String>, value: &str) -> Option<&'a str> {
    if let Some(exact) = map.get(value) {
        return Some(exact.as_str());
    }
    if let Some((_, v)) = map.iter().find(|(k, _)| k.eq_ignore_ascii_case(value)) {
        return Some(v.as_str());
    }
    map.get("else").map(String::as_str)
}

/// Host delegate calling `soulshale_plugin::services::resolve_placeholders`.
pub fn resolve_host_placeholders(player: Option<Uuid>, text: &str) -> String {
    services::resolve_placeholders(player, text).unwrap_or_else(|_| text.to_owned())
}

/// Converts a subset of Java `SimpleDateFormat` patterns (used by TAB's `date-format` /
/// `time-format`) into `chrono` strftime output with optional hour offset.
///
/// Caches compiled strftime format strings in a small thread-safe map so recurring
/// `%server_time_<fmt>%` placeholders on every refresh tick never re-parse patterns.
pub fn format_java_time(java_pattern: &str, offset_hours: i64) -> String {
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let now = Local::now() + Duration::hours(offset_hours);
    if let Ok(guard) = cache.lock()
        && let Some(cached) = guard.get(java_pattern)
    {
        return now.format(cached).to_string();
    }
    let strftime = java_pattern_to_strftime(java_pattern);
    let rendered = now.format(&strftime).to_string();
    if let Ok(mut guard) = cache.lock()
        && guard.len() < 128
    {
        guard.insert(java_pattern.to_owned(), strftime);
    }
    rendered
}

/// Translates common Java `SimpleDateFormat` tokens (`yyyy`, `yy`, `YY`, `MMMM`, `MMM`,
/// `MM`, `M`, `dd`, `d`, `HH`, `H`, `hh`, `h`, `mm`, `ss`, `a`, and `'literal'` escapes)
/// into `chrono` strftime tokens.
pub fn java_pattern_to_strftime(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len() + 8);
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        // Quoted literal text in SimpleDateFormat (`'at'`, `''`).
        if chars[i] == '\'' {
            if i + 1 < chars.len() && chars[i + 1] == '\'' {
                out.push('\'');
                i += 2;
                continue;
            }
            i += 1;
            while i < chars.len() && chars[i] != '\'' {
                if chars[i] == '%' {
                    out.push_str("%%");
                } else {
                    out.push(chars[i]);
                }
                i += 1;
            }
            if i < chars.len() {
                i += 1;
            }
            continue;
        }
        let rest = &chars[i..];
        if rest.starts_with(&['y', 'y', 'y', 'y']) || rest.starts_with(&['Y', 'Y', 'Y', 'Y']) {
            out.push_str("%Y");
            i += 4;
        } else if rest.starts_with(&['y', 'y']) || rest.starts_with(&['Y', 'Y']) {
            out.push_str("%y");
            i += 2;
        } else if rest.starts_with(&['M', 'M', 'M', 'M']) {
            out.push_str("%B");
            i += 4;
        } else if rest.starts_with(&['M', 'M', 'M']) {
            out.push_str("%b");
            i += 3;
        } else if rest.starts_with(&['M', 'M']) {
            out.push_str("%m");
            i += 2;
        } else if rest.starts_with(&['d', 'd']) {
            out.push_str("%d");
            i += 2;
        } else if rest.starts_with(&['H', 'H']) {
            out.push_str("%H");
            i += 2;
        } else if rest.starts_with(&['h', 'h']) {
            out.push_str("%I");
            i += 2;
        } else if rest.starts_with(&['m', 'm']) {
            out.push_str("%M");
            i += 2;
        } else if rest.starts_with(&['s', 's']) {
            out.push_str("%S");
            i += 2;
        } else if chars[i] == 'M' && !is_ascii_alpha(chars.get(i.wrapping_sub(1)), i > 0) && !is_ascii_alpha(chars.get(i + 1), true) {
            out.push_str("%-m");
            i += 1;
        } else if chars[i] == 'd' && !is_ascii_alpha(chars.get(i.wrapping_sub(1)), i > 0) && !is_ascii_alpha(chars.get(i + 1), true) {
            out.push_str("%-d");
            i += 1;
        } else if chars[i] == 'H' && !is_ascii_alpha(chars.get(i.wrapping_sub(1)), i > 0) && !is_ascii_alpha(chars.get(i + 1), true) {
            out.push_str("%-H");
            i += 1;
        } else if chars[i] == 'h' {
            out.push_str("%-I");
            i += 1;
        } else if chars[i] == 'a' {
            // Only treat standalone 'a' (surrounded by non-alphabetic chars) as AM/PM marker.
            let prev_alpha = i > 0 && chars[i - 1].is_ascii_alphabetic();
            let next_alpha = i + 1 < chars.len() && chars[i + 1].is_ascii_alphabetic();
            if !prev_alpha && !next_alpha {
                out.push_str("%p");
            } else {
                out.push('a');
            }
            i += 1;
        } else if chars[i] == '%' {
            out.push_str("%%");
            i += 1;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

#[inline]
fn is_ascii_alpha(ch: Option<&char>, valid: bool) -> bool {
    valid && ch.is_some_and(|c| c.is_ascii_alphabetic())
}

/// Returns `(used_mb, max_mb, free_mb)` of system memory cleanly without external crates.
#[cfg(windows)]
pub fn system_memory_mb() -> (u64, u64, u64) {
    #[repr(C)]
    struct MemoryStatusEx {
        dw_length: u32,
        dw_memory_load: u32,
        ull_total_phys: u64,
        ull_avail_phys: u64,
        ull_total_page_file: u64,
        ull_avail_page_file: u64,
        ull_total_virtual: u64,
        ull_avail_virtual: u64,
        ull_avail_extended_virtual: u64,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
    }

    let mut status = MemoryStatusEx {
        dw_length: u32::try_from(std::mem::size_of::<MemoryStatusEx>()).unwrap_or(64),
        dw_memory_load: 0,
        ull_total_phys: 0,
        ull_avail_phys: 0,
        ull_total_page_file: 0,
        ull_avail_page_file: 0,
        ull_total_virtual: 0,
        ull_avail_virtual: 0,
        ull_avail_extended_virtual: 0,
    };

    // SAFETY: `status` is stack-allocated with `dw_length` set to its exact byte size as
    // required by Win32 `GlobalMemoryStatusEx`.
    let ok = unsafe { GlobalMemoryStatusEx(&raw mut status) };
    if ok == 0 {
        return (0, 0, 0);
    }
    let total_mb = status.ull_total_phys / (1024 * 1024);
    let free_mb = status.ull_avail_phys / (1024 * 1024);
    let used_mb = total_mb.saturating_sub(free_mb);
    (used_mb, total_mb, free_mb)
}

/// Returns `(used_mb, max_mb, free_mb)` on non-Windows platforms via `/proc/meminfo`.
#[cfg(not(windows))]
pub fn system_memory_mb() -> (u64, u64, u64) {
    let Ok(content) = std::fs::read_to_string("/proc/meminfo") else {
        return (0, 0, 0);
    };
    let mut total_kb = 0u64;
    let mut avail_kb = 0u64;
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total_kb = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail_kb = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
        }
    }
    let total_mb = total_kb / 1024;
    let free_mb = avail_kb / 1024;
    let used_mb = total_mb.saturating_sub(free_mb);
    (used_mb, total_mb, free_mb)
}

fn format_colored_tps(val: f64) -> String {
    let clamped = val.clamp(0.0, 20.0);
    let color = if clamped >= 18.0 {
        "&a"
    } else if clamped >= 15.0 {
        "&e"
    } else {
        "&c"
    };
    format!("{color}{clamped:.1}")
}
