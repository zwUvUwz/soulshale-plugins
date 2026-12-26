//! Core LuckPerms-compatible data model: nodes, multi-dimensional contexts, users, groups,
//! tracks, audit actions, editor keystore entries, and canonical checksums.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Multi-dimensional context set matching LuckPerms `ImmutableContextSet`.
///
/// Each key maps to one or more lowercase values.
/// Satisfiability follows LuckPerms `at-least-one-value-per-key` semantics:
/// a node's required contexts match a query's contexts iff for EVERY key `k` in `node`,
/// at least one value `v` in `node[k]` is also present in `query[k]`.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ContextSet(pub BTreeMap<String, BTreeSet<String>>);

impl ContextSet {
    /// Creates an empty (global) context set.
    #[inline]
    pub fn global() -> Self {
        Self(BTreeMap::new())
    }

    /// Returns `true` when there are no context constraints.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Inserts a `(key, value)` pair, normalizing both to lowercase trimmed strings.
    /// Values equal to `"global"` or `"any"` for `server`/`world` are ignored as empty constraints.
    pub fn insert(&mut self, key: &str, value: &str) {
        let k = key.trim().to_ascii_lowercase();
        let v = value.trim().to_ascii_lowercase();
        if k.is_empty() || v.is_empty() {
            return;
        }
        if (k == "server" || k == "world") && (v == "global" || v == "any") {
            return;
        }
        self.0.entry(k).or_default().insert(v);
    }

    /// Parses a context slice like `["server=survival", "world=world_nether"]`.
    pub fn from_pairs(pairs: impl IntoIterator<Item = (impl AsRef<str>, impl AsRef<str>)>) -> Self {
        let mut set = Self::global();
        for (k, v) in pairs {
            set.insert(k.as_ref(), v.as_ref());
        }
        set
    }

    /// Parses a single `k=v` token. Returns `None` if it does not contain `=`.
    pub fn parse_kv(token: &str) -> Option<(String, String)> {
        let (k, v) = token.split_once('=')?;
        let k = k.trim().to_ascii_lowercase();
        let v = v.trim().to_ascii_lowercase();
        if k.is_empty() || v.is_empty() {
            None
        } else {
            Some((k, v))
        }
    }

    /// Constructs a [`ContextSet`] from LuckPerms SQL columns (`server`, `world`, `contexts` JSON).
    pub fn from_sql(server: &str, world: &str, contexts_json: &str) -> Self {
        let mut set = Self::global();
        set.insert("server", server);
        set.insert("world", world);
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(contexts_json)
            && let Some(obj) = value.as_object()
        {
            for (k, v) in obj {
                match v {
                    serde_json::Value::String(s) => set.insert(k, s),
                    serde_json::Value::Array(arr) => {
                        for item in arr {
                            if let Some(s) = item.as_str() {
                                set.insert(k, s);
                            }
                        }
                    }
                    other => {
                        let s = other.to_string();
                        set.insert(k, s.trim_matches('"'));
                    }
                }
            }
        }
        set
    }

    /// Serializes into LuckPerms SQL columns: `(server, world, extra_contexts_json)`.
    ///
    /// Note: when `server` or `world` has multiple values, the first value goes into the column
    /// and any additional values are kept in `extra_contexts_json` so zero data is lost!
    pub fn to_sql_parts(&self) -> (String, String, String) {
        let mut server = "global".to_owned();
        let mut world = "global".to_owned();
        let mut extra = BTreeMap::<String, serde_json::Value>::new();

        for (k, values) in &self.0 {
            if values.is_empty() {
                continue;
            }
            if k == "server" && values.len() == 1 {
                server = values.iter().next().cloned().unwrap_or_else(|| "global".to_owned());
            } else if k == "world" && values.len() == 1 {
                world = values.iter().next().cloned().unwrap_or_else(|| "global".to_owned());
            } else if values.len() == 1 {
                let v = values.iter().next().cloned().unwrap_or_default();
                extra.insert(k.clone(), serde_json::Value::String(v));
            } else {
                let arr: Vec<serde_json::Value> = values
                    .iter()
                    .map(|v| serde_json::Value::String(v.clone()))
                    .collect();
                extra.insert(k.clone(), serde_json::Value::Array(arr));
            }
        }
        let json = if extra.is_empty() {
            "{}".to_owned()
        } else {
            serde_json::to_string(&extra).unwrap_or_else(|_| "{}".to_owned())
        };
        (server, world, json)
    }

    /// Serializes to compact LuckPerms JSON map (`{"server":"...","world":["a","b"]}`).
    pub fn to_lp_json_map(&self) -> BTreeMap<String, serde_json::Value> {
        let mut out = BTreeMap::new();
        for (k, vals) in &self.0 {
            if vals.len() == 1 {
                let v = vals.iter().next().cloned().unwrap_or_default();
                out.insert(k.clone(), serde_json::Value::String(v));
            } else if !vals.is_empty() {
                let arr = vals
                    .iter()
                    .map(|v| serde_json::Value::String(v.clone()))
                    .collect();
                out.insert(k.clone(), serde_json::Value::Array(arr));
            }
        }
        out
    }

    /// LuckPerms `at-least-one-value-per-key` satisfiability test.
    ///
    /// Returns `true` if `self` (the node's required contexts) is satisfied by `query`.
    #[inline]
    pub fn is_satisfied_by(&self, query: &ContextSet) -> bool {
        for (key, required_values) in &self.0 {
            if required_values.is_empty() {
                continue;
            }
            let Some(present_values) = query.0.get(key) else {
                return false;
            };
            if !required_values.iter().any(|v| present_values.contains(v)) {
                return false;
            }
        }
        true
    }

    /// Merges all entries from `other` into `self`.
    pub fn merge_from(&mut self, other: &ContextSet) {
        for (k, vals) in &other.0 {
            let entry = self.0.entry(k.clone()).or_default();
            for v in vals {
                entry.insert(v.clone());
            }
        }
    }

    /// Formats contexts for display (`"global"` or `"server=survival world=nether"`).
    pub fn display(&self) -> String {
        if self.0.is_empty() {
            return "global".to_owned();
        }
        let mut parts = Vec::new();
        for (k, vals) in &self.0 {
            for v in vals {
                parts.push(format!("{k}={v}"));
            }
        }
        parts.join(" ")
    }
}

/// A single LuckPerms permission/meta/inheritance node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Node {
    /// Canonical lowercase key (except prefix/suffix/meta/displayname values keep case).
    pub key: String,
    /// `true` = granted/allow, `false` = negated/deny.
    #[serde(default = "default_true")]
    pub value: bool,
    /// Optional expiry timestamp in Unix epoch seconds (`None` or `0` = permanent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expiry: Option<i64>,
    /// Multi-dimensional context constraints (empty = global).
    #[serde(default, skip_serializing_if = "ContextSet::is_empty")]
    pub contexts: ContextSet,
}

fn default_true() -> bool {
    true
}

impl Node {
    /// Creates a permanent global node.
    pub fn new(key: impl Into<String>, value: bool) -> Self {
        let raw = key.into();
        let trimmed = raw.trim_start();
        let canonical = if is_value_preserving_key(trimmed) {
            canonicalize_node_key(trimmed)
        } else {
            canonicalize_node_key(trimmed.trim_end())
        };
        Self {
            key: canonical,
            value,
            expiry: None,
            contexts: ContextSet::global(),
        }
    }

    /// Creates a node with optional expiry and contexts.
    pub fn with_meta(
        key: impl Into<String>,
        value: bool,
        expiry: Option<i64>,
        contexts: ContextSet,
    ) -> Self {
        let raw = key.into();
        let trimmed = raw.trim_start();
        let canonical = if is_value_preserving_key(trimmed) {
            canonicalize_node_key(trimmed)
        } else {
            canonicalize_node_key(trimmed.trim_end())
        };
        Self {
            key: canonical,
            value,
            expiry: expiry.filter(|&e| e > 0),
            contexts,
        }
    }

    /// Returns `true` if the node has expired at `now_secs`.
    #[inline]
    pub fn is_expired(&self, now_secs: i64) -> bool {
        self.expiry.is_some_and(|exp| exp > 0 && now_secs >= exp)
    }

    /// Extracts group name if this is a `group.<name>` inheritance node.
    pub fn as_inheritance_group(&self) -> Option<&str> {
        self.key.strip_prefix("group.").filter(|g| !g.is_empty())
    }

    /// Extracts integer weight if this is a `weight.<n>` node.
    pub fn as_weight(&self) -> Option<i32> {
        if !self.value {
            return None;
        }
        self.key.strip_prefix("weight.")?.parse::<i32>().ok()
    }

    /// Extracts `(priority, text)` if this is a `prefix.<priority>.<text>` node.
    pub fn as_prefix(&self) -> Option<(i32, &str)> {
        if !self.value {
            return None;
        }
        parse_weighted_value(self.key.strip_prefix("prefix.")?)
    }

    /// Extracts `(priority, text)` if this is a `suffix.<priority>.<text>` node.
    pub fn as_suffix(&self) -> Option<(i32, &str)> {
        if !self.value {
            return None;
        }
        parse_weighted_value(self.key.strip_prefix("suffix.")?)
    }

    /// Extracts `(key, value)` if this is a `meta.<key>.<value>` node.
    pub fn as_meta(&self) -> Option<(&str, &str)> {
        if !self.value {
            return None;
        }
        let rest = self.key.strip_prefix("meta.")?;
        let (k, v) = rest.split_once('.')?;
        if k.is_empty() {
            None
        } else {
            Some((k, v))
        }
    }

    /// Extracts display name if this is a `displayname.<name>` node.
    pub fn as_display_name(&self) -> Option<&str> {
        if !self.value {
            return None;
        }
        self.key.strip_prefix("displayname.").filter(|s| !s.is_empty())
    }

    /// Checks identity equality matching LuckPerms (key + contexts, ignoring value/expiry).
    pub fn matches_identity(&self, key: &str, contexts: &ContextSet) -> bool {
        let trimmed = key.trim_start();
        let canonical = if is_value_preserving_key(trimmed) {
            canonicalize_node_key(trimmed)
        } else {
            canonicalize_node_key(trimmed.trim_end())
        };
        self.key == canonical && self.contexts == *contexts
    }

    /// Returns a canonical sort key for deterministic hashing and storage order.
    pub fn canonical_string(&self) -> String {
        let mut ctx_parts = Vec::new();
        for (k, vals) in &self.contexts.0 {
            let joined: Vec<&str> = vals.iter().map(String::as_str).collect();
            ctx_parts.push(format!("{k}=[{}]", joined.join(",")));
        }
        format!(
            "{}|{}|{}|{}",
            self.key,
            u8::from(self.value),
            self.expiry.unwrap_or(0),
            ctx_parts.join(";")
        )
    }
}

/// Returns `true` for node types whose trailing whitespace is significant (prefixes, suffixes,
/// meta values, display names).
fn is_value_preserving_key(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    lower.starts_with("prefix.")
        || lower.starts_with("suffix.")
        || lower.starts_with("meta.")
        || lower.starts_with("displayname.")
}

/// Lowercases node keys while preserving case inside `prefix.*.*`, `suffix.*.*`, `meta.*.*`,
/// `displayname.*`, and `r=*` patterns.
pub fn canonicalize_node_key(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix("prefix.").or_else(|| raw.strip_prefix("PREFIX.")) {
        return format!("prefix.{rest}");
    }
    if let Some(rest) = raw.strip_prefix("suffix.").or_else(|| raw.strip_prefix("SUFFIX.")) {
        return format!("suffix.{rest}");
    }
    if let Some(rest) = raw
        .strip_prefix("displayname.")
        .or_else(|| raw.strip_prefix("DISPLAYNAME."))
    {
        return format!("displayname.{rest}");
    }
    if let Some(rest) = raw.strip_prefix("meta.").or_else(|| raw.strip_prefix("META.")) {
        return match rest.split_once('.') {
            Some((k, v)) => format!("meta.{}.{}", k.to_ascii_lowercase(), v),
            None => format!("meta.{}", rest.to_ascii_lowercase()),
        };
    }
    if raw.starts_with("r=") || raw.starts_with("R=") {
        return format!("r={}", &raw[2..]);
    }
    raw.to_ascii_lowercase()
}

fn parse_weighted_value(rest: &str) -> Option<(i32, &str)> {
    let (prio_str, text) = rest.split_once('.')?;
    let prio = prio_str.parse::<i32>().ok()?;
    Some((prio, text))
}

/// Expands LuckPerms shorthand syntax like `a.(b|c)` or `essentials.(home|spawn.(set|del))`.
/// If there is no shorthand pattern, returns a single-element vec with `node`.
pub fn expand_shorthand(node: &str) -> Vec<String> {
    if node.starts_with("r=") || !node.contains('(') || !node.contains(')') {
        return vec![node.to_owned()];
    }
    let mut results = Vec::new();
    expand_shorthand_inner(node, &mut results, 0);
    if results.is_empty() {
        vec![node.to_owned()]
    } else {
        results
    }
}

const MAX_SHORTHAND_EXPANSION: usize = 256;

fn expand_shorthand_inner(s: &str, out: &mut Vec<String>, depth: usize) {
    if depth > 8 || out.len() >= MAX_SHORTHAND_EXPANSION {
        return;
    }
    // Find first balanced `(...)`
    let Some(open) = s.find('(') else {
        out.push(s.to_owned());
        return;
    };
    let mut level = 0usize;
    let mut close = None;
    let mut pipe_positions = Vec::new();
    for (offset, ch) in s[open..].char_indices() {
        match ch {
            '(' => level += 1,
            ')' => {
                level -= 1;
                if level == 0 {
                    close = Some(open + offset);
                    break;
                }
            }
            '|' if level == 1 => {
                pipe_positions.push(open + offset);
            }
            _ => {}
        }
    }
    let Some(close_idx) = close else {
        out.push(s.to_owned());
        return;
    };
    let prefix = &s[..open];
    let suffix = &s[close_idx + 1..];
    let mut start = open + 1;
    let mut parts = Vec::new();
    for pipe in pipe_positions {
        parts.push(&s[start..pipe]);
        start = pipe + 1;
    }
    parts.push(&s[start..close_idx]);
    for part in parts {
        let candidate = format!("{prefix}{part}{suffix}");
        expand_shorthand_inner(&candidate, out, depth + 1);
        if out.len() >= MAX_SHORTHAND_EXPANSION {
            break;
        }
    }
}

/// Stored player record matching `luckperms_players`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserRecord {
    /// Player UUID (lowercase hyphenated).
    pub uuid: String,
    /// Last known username (lowercase in LuckPerms).
    pub username: String,
    /// Stored primary group name.
    pub primary_group: String,
    /// All assigned nodes.
    #[serde(default)]
    pub nodes: Vec<Node>,
}

/// Stored group record matching `luckperms_groups`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupRecord {
    /// Lowercase group name.
    pub name: String,
    /// All assigned nodes.
    #[serde(default)]
    pub nodes: Vec<Node>,
}

/// Stored track record matching `luckperms_tracks`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackRecord {
    /// Lowercase track name.
    pub name: String,
    /// Ordered list of group names on the track.
    #[serde(default)]
    pub groups: Vec<String>,
}

/// Audit log entry matching `luckperms_actions`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionEntry {
    /// Auto-increment id.
    pub id: i64,
    /// Unix epoch seconds.
    pub time: i64,
    /// Actor UUID string (`00000000-0000-0000-0000-000000000000` for console).
    pub actor_uuid: String,
    /// Actor display name (`"Console"`, player name, or `"WebEditor"`).
    pub actor_name: String,
    /// Single char target type: `'U'` (user), `'G'` (group), `'T'` (track).
    pub action_type: char,
    /// Target UUID (`"null"` for groups/tracks).
    pub acted_uuid: String,
    /// Target name.
    pub acted_name: String,
    /// Human-readable command/action description.
    pub action: String,
}

/// Trusted Ed25519 public key stored in `editor-keystore.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditorKeyEntry {
    /// Short identifier passed to `/lp trusteditor <key-id>`.
    pub key_id: String,
    /// Standard Base64-encoded 32-byte Ed25519 verifying key.
    pub public_key_b64: String,
    /// Optional human label.
    #[serde(default)]
    pub label: String,
    /// Unix epoch seconds when trusted.
    #[serde(default)]
    pub added_at: i64,
}

/// Full raw database snapshot used for compilation, export, import, and checksum parity.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotData {
    /// All users keyed by lowercase UUID string.
    pub users: BTreeMap<String, UserRecord>,
    /// All groups keyed by lowercase group name.
    pub groups: BTreeMap<String, GroupRecord>,
    /// All tracks keyed by lowercase track name.
    pub tracks: BTreeMap<String, TrackRecord>,
}

impl SnapshotData {
    /// Total node count across all users and groups.
    pub fn total_nodes(&self) -> usize {
        self.users.values().map(|u| u.nodes.len()).sum::<usize>()
            + self.groups.values().map(|g| g.nodes.len()).sum::<usize>()
    }

    /// Computes a deterministic SHA-256 hex digest over all users, groups, tracks, and nodes.
    /// Used by `/lp import --dry-run` and tests to prove zero-loss parity!
    pub fn parity_checksum(&self) -> String {
        let mut hasher = Sha256::new();
        for (name, group) in &self.groups {
            hasher.update(format!("G:{name}\n").as_bytes());
            let mut nodes: Vec<String> = group.nodes.iter().map(Node::canonical_string).collect();
            nodes.sort();
            for n in nodes {
                hasher.update(format!("  {n}\n").as_bytes());
            }
        }
        for (name, track) in &self.tracks {
            hasher.update(format!("T:{name}:{}\n", track.groups.join(",")).as_bytes());
        }
        for (uuid, user) in &self.users {
            hasher.update(
                format!("U:{uuid}:{}:{}\n", user.username, user.primary_group).as_bytes(),
            );
            let mut nodes: Vec<String> = user.nodes.iter().map(Node::canonical_string).collect();
            nodes.sort();
            for n in nodes {
                hasher.update(format!("  {n}\n").as_bytes());
            }
        }
        hex::encode(hasher.finalize())
    }
}

/// Parses human-friendly LuckPerms duration strings (`30s`, `15m`, `2h`, `7d`, `1w`, `1mo`, `1y`,
/// or compound `1d12h30m`) into total seconds.
pub fn parse_duration_secs(input: &str) -> Option<i64> {
    let s = input.trim().to_ascii_lowercase();
    if s.is_empty() {
        return None;
    }
    if let Ok(raw_secs) = s.parse::<i64>() {
        return (raw_secs > 0).then_some(raw_secs);
    }
    let mut total: i64 = 0;
    let mut num_buf = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() {
            num_buf.push(c);
            continue;
        }
        if num_buf.is_empty() {
            return None;
        }
        let val = num_buf.parse::<i64>().ok()?;
        num_buf.clear();
        let mut unit = String::new();
        unit.push(c);
        while let Some(&next) = chars.peek() {
            if next.is_ascii_alphabetic() {
                unit.push(next);
                chars.next();
            } else {
                break;
            }
        }
        let mult: i64 = match unit.as_str() {
            "s" | "sec" | "secs" | "second" | "seconds" => 1,
            "m" | "min" | "mins" | "minute" | "minutes" => 60,
            "h" | "hr" | "hrs" | "hour" | "hours" => 3_600,
            "d" | "day" | "days" => 86_400,
            "w" | "wk" | "wks" | "week" | "weeks" => 604_800,
            "mo" | "month" | "months" => 2_592_000,
            "y" | "yr" | "yrs" | "year" | "years" => 31_536_000,
            _ => return None,
        };
        total = total.checked_add(val.checked_mul(mult)?)?;
    }
    if !num_buf.is_empty() {
        return None;
    }
    (total > 0).then_some(total)
}

/// Formats remaining seconds into a concise human string (`2d 4h 12m`).
pub fn format_duration_secs(secs: i64) -> String {
    if secs <= 0 {
        return "expired".to_owned();
    }
    let mut rem = secs;
    let days = rem / 86_400;
    rem %= 86_400;
    let hours = rem / 3_600;
    rem %= 3_600;
    let mins = rem / 60;
    let s = rem % 60;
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
    if s > 0 && parts.is_empty() {
        parts.push(format!("{s}s"));
    }
    if parts.is_empty() {
        "0s".to_owned()
    } else {
        parts.join(" ")
    }
}

/// Returns current Unix epoch timestamp in seconds.
#[inline]
pub fn now_epoch_secs() -> i64 {
    chrono::Utc::now().timestamp()
}
