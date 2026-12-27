//! Lock-free compiled O(1) permission tree and multi-dimensional context evaluator.
//!
//! Zero database hits on hot path: every mutation swaps a new `Arc<CompiledSnapshot>`.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Instant;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::config::{InheritanceTraversal, PermCoreConfig, PrimaryGroupCalc};
use crate::model::{ContextSet, GroupRecord, Node, SnapshotData, TrackRecord, UserRecord, expand_shorthand};

/// Three-valued permission lookup result matching Soulshale/LuckPerms semantics.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tristate {
    /// Explicitly denied (`value = false`).
    False,
    /// Explicitly granted (`value = true`).
    True,
    /// No matching node found.
    Undefined,
}

impl Tristate {
    /// Converts a boolean into [`Tristate`].
    #[inline]
    pub const fn from_bool(v: bool) -> Self {
        if v { Self::True } else { Self::False }
    }

    /// Returns `true` only when explicitly granted.
    #[inline]
    pub const fn as_bool(self) -> bool {
        matches!(self, Self::True)
    }

    /// Converts to `Option<bool>`.
    #[inline]
    pub const fn as_option(self) -> Option<bool> {
        match self {
            Self::True => Some(true),
            Self::False => Some(false),
            Self::Undefined => None,
        }
    }

    /// Numeric code matching `soulshale_abi::commands::permission::{DENY=0, ALLOW=1, UNDEFINED=2}`.
    #[inline]
    pub const fn to_abi_code(self) -> u32 {
        match self {
            Self::False => 0,
            Self::True => 1,
            Self::Undefined => 2,
        }
    }
}

/// Verbose trace record returned by `/lp check` and `/lp verbose`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CheckTrace {
    /// Final evaluated result.
    pub result: Tristate,
    /// Permission node that was checked (lowercased).
    pub queried_node: String,
    /// Matched node key (if any).
    pub matched_node: Option<String>,
    /// Holder label (`"user:<uuid>"`, `"group:<name>"`, or `"none"`).
    pub source: String,
    /// Inherited group name if resolved from a parent group.
    pub via_group: Option<String>,
    /// Active query contexts used.
    pub contexts: ContextSet,
    /// Evaluation time in microseconds.
    pub duration_us: u64,
}

/// A compiled permission node entry.
#[derive(Clone, Debug)]
struct CompiledPerm {
    raw_key: String,
    value: bool,
    expiry: Option<i64>,
    contexts: ContextSet,
}

impl CompiledPerm {
    #[inline]
    fn matches(&self, ctx: &ContextSet, now_secs: i64) -> bool {
        if let Some(exp) = self.expiry
            && exp > 0
            && now_secs >= exp
        {
            return false;
        }
        self.contexts.is_satisfied_by(ctx)
    }
}

/// A compiled `group.<name>` inheritance edge.
#[derive(Clone, Debug)]
pub struct CompiledParent {
    /// Lowercase parent group name.
    pub group: String,
    /// Optional expiry timestamp in Unix epoch seconds.
    pub expiry: Option<i64>,
    /// Context requirement for this inheritance link.
    pub contexts: ContextSet,
}

impl CompiledParent {
    #[inline]
    fn active(&self, ctx: &ContextSet, now_secs: i64) -> bool {
        if let Some(exp) = self.expiry
            && exp > 0
            && now_secs >= exp
        {
            return false;
        }
        self.contexts.is_satisfied_by(ctx)
    }
}

/// A compiled `prefix.<priority>.<text>` / `suffix.<priority>.<text>` / `meta.<k>.<v>` entry.
#[derive(Clone, Debug)]
struct CompiledMeta {
    priority: i32,
    value: String,
    expiry: Option<i64>,
    contexts: ContextSet,
}

impl CompiledMeta {
    #[inline]
    fn active(&self, ctx: &ContextSet, now_secs: i64) -> bool {
        if let Some(exp) = self.expiry
            && exp > 0
            && now_secs >= exp
        {
            return false;
        }
        self.contexts.is_satisfied_by(ctx)
    }
}

/// Precompiled node bucket for a single holder (user or group).
#[derive(Clone, Debug, Default)]
pub struct CompiledHolder {
    exact: HashMap<String, Vec<CompiledPerm>>,
    /// Map from prefix (`""` for `*`, `"a.b"` for `a.b.*`) -> matching wildcard nodes.
    wildcards: HashMap<String, Vec<CompiledPerm>>,
    regexes: Vec<(Regex, CompiledPerm)>,
    parents: Vec<CompiledParent>,
    weights: Vec<CompiledMeta>,
    prefixes: Vec<CompiledMeta>,
    suffixes: Vec<CompiledMeta>,
    metas: HashMap<String, Vec<CompiledMeta>>,
    display_name: Option<String>,
    /// Original node count (for GUI/info stats).
    pub node_count: usize,
}

impl CompiledHolder {
    fn compile(nodes: &[Node]) -> Self {
        let mut h = Self {
            node_count: nodes.len(),
            ..Self::default()
        };
        for node in nodes {
            // Inheritance edge
            if let Some(parent_group) = node.as_inheritance_group()
                && node.value
            {
                h.parents.push(CompiledParent {
                    group: parent_group.to_owned(),
                    expiry: node.expiry,
                    contexts: node.contexts.clone(),
                });
            }
            // Weight
            if let Some(w) = node.as_weight() {
                h.weights.push(CompiledMeta {
                    priority: w,
                    value: w.to_string(),
                    expiry: node.expiry,
                    contexts: node.contexts.clone(),
                });
            }
            // Prefix / Suffix / Meta / DisplayName
            if let Some((prio, text)) = node.as_prefix() {
                h.prefixes.push(CompiledMeta {
                    priority: prio,
                    value: text.to_owned(),
                    expiry: node.expiry,
                    contexts: node.contexts.clone(),
                });
            } else if let Some((prio, text)) = node.as_suffix() {
                h.suffixes.push(CompiledMeta {
                    priority: prio,
                    value: text.to_owned(),
                    expiry: node.expiry,
                    contexts: node.contexts.clone(),
                });
            } else if let Some((k, v)) = node.as_meta() {
                h.metas
                    .entry(k.to_ascii_lowercase())
                    .or_default()
                    .push(CompiledMeta {
                        priority: 0,
                        value: v.to_owned(),
                        expiry: node.expiry,
                        contexts: node.contexts.clone(),
                    });
            } else if let Some(dn) = node.as_display_name() {
                h.display_name = Some(dn.to_owned());
            }

            // Expand shorthand `a.(b|c)` into individual lookup keys
            for expanded in expand_shorthand(&node.key) {
                let perm = CompiledPerm {
                    raw_key: node.key.clone(),
                    value: node.value,
                    expiry: node.expiry,
                    contexts: node.contexts.clone(),
                };
                if let Some(pattern) = expanded.strip_prefix("r=") {
                    if let Ok(re) = Regex::new(pattern) {
                        h.regexes.push((re, perm));
                    }
                    continue;
                }
                let lower = expanded.to_ascii_lowercase();
                if lower == "*" {
                    h.wildcards.entry(String::new()).or_default().push(perm);
                } else if let Some(prefix) = lower.strip_suffix(".*") {
                    h.wildcards
                        .entry(prefix.to_owned())
                        .or_default()
                        .push(perm);
                } else {
                    h.exact.entry(lower).or_default().push(perm);
                }
            }
        }
        h
    }

    /// Evaluates `weight` for this holder in `ctx` (returns 0 if unset).
    fn weight(&self, ctx: &ContextSet, now_secs: i64) -> i32 {
        self.weights
            .iter()
            .filter(|m| m.active(ctx, now_secs))
            .map(|m| m.priority)
            .max()
            .unwrap_or(0)
    }

    /// Returns the matching exact perm in this holder (most-specific context wins, then last).
    fn lookup_exact(&self, key: &str, ctx: &ContextSet, now_secs: i64) -> Option<&CompiledPerm> {
        let entries = self.exact.get(key)?;
        best_matching_perm(entries, ctx, now_secs)
    }

    /// Walks wildcard prefixes from longest (`a.b.c`) down to root (`*`).
    fn lookup_wildcard(&self, key: &str, ctx: &ContextSet, now_secs: i64) -> Option<(usize, &CompiledPerm)> {
        // Check progressive prefixes from longest to shortest.
        let mut search = key;
        while let Some(dot) = search.rfind('.') {
            let prefix = &key[..dot];
            if let Some(entries) = self.wildcards.get(prefix)
                && let Some(best) = best_matching_perm(entries, ctx, now_secs)
            {
                return Some((prefix.len() + 1, best));
            }
            search = prefix;
        }
        // Check global root wildcard `*`
        if let Some(entries) = self.wildcards.get("")
            && let Some(best) = best_matching_perm(entries, ctx, now_secs)
        {
            return Some((0, best));
        }
        None
    }

    /// Evaluates compiled regex nodes (`r=...`).
    fn lookup_regex(&self, key: &str, ctx: &ContextSet, now_secs: i64) -> Option<&CompiledPerm> {
        let mut best: Option<(usize, &CompiledPerm)> = None;
        for (re, perm) in &self.regexes {
            if perm.matches(ctx, now_secs) && re.is_match(key) {
                let spec = perm.contexts.0.len();
                if best.is_none_or(|(b_spec, _)| spec >= b_spec) {
                    best = Some((spec, perm));
                }
            }
        }
        best.map(|(_, p)| p)
    }

    /// Checks this holder's own expiry time for an exact node key.
    fn expiry_for(&self, key: &str, ctx: &ContextSet, now_secs: i64) -> Option<i64> {
        self.lookup_exact(key, ctx, now_secs)
            .and_then(|p| p.expiry)
            .filter(|&e| e > now_secs)
    }
}

/// Among matching perms, prefer higher context specificity (more constrained keys),
/// breaking ties in favor of explicit negation or later insertion.
fn best_matching_perm<'a>(
    entries: &'a [CompiledPerm],
    ctx: &ContextSet,
    now_secs: i64,
) -> Option<&'a CompiledPerm> {
    let mut best: Option<(usize, &'a CompiledPerm)> = None;
    for perm in entries {
        if !perm.matches(ctx, now_secs) {
            continue;
        }
        let spec = perm.contexts.0.len();
        match best {
            None => best = Some((spec, perm)),
            Some((b_spec, _)) if spec >= b_spec => best = Some((spec, perm)),
            _ => {}
        }
    }
    best.map(|(_, p)| p)
}

/// Precompiled user entry.
#[derive(Clone, Debug)]
pub struct CompiledUser {
    /// Player UUID (lowercase hyphenated).
    pub uuid: String,
    /// Last known username.
    pub username: String,
    /// Stored primary group.
    pub primary_group: String,
    /// Precompiled node holder.
    pub holder: CompiledHolder,
}

/// Precompiled group entry.
#[derive(Clone, Debug)]
pub struct CompiledGroup {
    /// Group name (lowercase).
    pub name: String,
    /// Precompiled node holder.
    pub holder: CompiledHolder,
    /// Baseline global weight (for sorting in UI/GUI).
    pub base_weight: i32,
}

/// Precomputed static-inheritance flags for fast context-free permission checks.
#[derive(Clone, Copy, Debug, Default)]
pub struct ContextKeyUsage {
    /// Any node/parent/meta/weight in the snapshot constrains `world`.
    pub world: bool,
    /// Any node/parent/meta/weight in the snapshot constrains `dimension`.
    pub dimension: bool,
    /// Any node/parent/meta/weight in the snapshot constrains `gamemode`.
    pub gamemode: bool,
}

impl ContextKeyUsage {
    #[inline]
    pub const fn any_dynamic(self) -> bool {
        self.world || self.dimension || self.gamemode
    }

    #[inline]
    fn record(&mut self, ctx: &ContextSet) {
        if ctx.is_empty() {
            return;
        }
        if ctx.0.contains_key("world") {
            self.world = true;
        }
        if ctx.0.contains_key("dimension") {
            self.dimension = true;
        }
        if ctx.0.contains_key("gamemode") {
            self.gamemode = true;
        }
    }
}

/// Immutable, lock-free compiled permission snapshot swapped atomically on mutation.
#[derive(Clone, Debug)]
pub struct CompiledSnapshot {
    /// Monotonic revision number.
    pub revision: u64,
    /// Server context configured (`"global"` = none).
    pub server_name: String,
    /// Static contexts loaded from `contexts.json`.
    pub static_contexts: ContextSet,
    /// Which live player context keys are actually referenced by any rule.
    pub context_usage: ContextKeyUsage,
    /// Primary group calculation mode.
    pub primary_group_calc: PrimaryGroupCalc,
    /// Graph traversal algorithm.
    pub traversal: InheritanceTraversal,
    /// Users keyed by lowercase UUID.
    pub users: HashMap<String, CompiledUser>,
    /// Fast ABI UUID (`(hi, lo)` big-endian pair -> `uuid_lower` key).
    users_by_uuid: HashMap<(u64, u64), String>,
    /// Precomputed static inheritance group chain per user (present when no parent edge
    /// along the reachable graph has expiry or context constraints).
    user_static_chains: HashMap<String, Vec<String>>,
    /// Precomputed static inheritance group chain for users with no direct record (`default`).
    default_static_chain: Option<Vec<String>>,
    /// Username (lowercase) -> UUID index.
    pub name_to_uuid: HashMap<String, String>,
    /// Groups keyed by lowercase group name.
    pub groups: HashMap<String, CompiledGroup>,
    /// Tracks keyed by lowercase track name.
    pub tracks: HashMap<String, TrackRecord>,
    /// Raw snapshot kept for export/search/web editor without hitting SQLite!
    pub raw: SnapshotData,
}

impl CompiledSnapshot {
    /// Compiles a raw [`SnapshotData`] into an O(1) lookup snapshot.
    pub fn compile(raw: SnapshotData, cfg: &PermCoreConfig, revision: u64) -> Self {
        let mut static_contexts = ContextSet::global();
        if cfg.server != "global" {
            static_contexts.insert("server", &cfg.server);
        }
        for (k, v) in &cfg.contexts.static_contexts {
            static_contexts.insert(k, v);
        }

        let mut context_usage = ContextKeyUsage::default();
        let mut users = HashMap::with_capacity(raw.users.len());
        let mut users_by_uuid = HashMap::with_capacity(raw.users.len());
        let mut name_to_uuid = HashMap::with_capacity(raw.users.len());
        for (uuid, rec) in &raw.users {
            for node in &rec.nodes {
                context_usage.record(&node.contexts);
            }
            let uuid_lower = uuid.to_ascii_lowercase();
            let username_lower = rec.username.to_ascii_lowercase();
            if !username_lower.is_empty() {
                name_to_uuid.insert(username_lower, uuid_lower.clone());
            }
            if let Ok(parsed) = uuid::Uuid::parse_str(&uuid_lower) {
                let bytes = parsed.as_bytes();
                let hi = u64::from_be_bytes([
                    bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
                ]);
                let lo = u64::from_be_bytes([
                    bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14],
                    bytes[15],
                ]);
                users_by_uuid.insert((hi, lo), uuid_lower.clone());
            }
            users.insert(
                uuid_lower.clone(),
                CompiledUser {
                    uuid: uuid_lower,
                    username: rec.username.clone(),
                    primary_group: rec.primary_group.to_ascii_lowercase(),
                    holder: CompiledHolder::compile(&rec.nodes),
                },
            );
        }

        let mut groups = HashMap::with_capacity(raw.groups.len());
        for (name, rec) in &raw.groups {
            for node in &rec.nodes {
                context_usage.record(&node.contexts);
            }
            let name_lower = name.to_ascii_lowercase();
            let holder = CompiledHolder::compile(&rec.nodes);
            let base_weight = holder.weight(&ContextSet::global(), 0);
            groups.insert(
                name_lower.clone(),
                CompiledGroup {
                    name: name_lower,
                    holder,
                    base_weight,
                },
            );
        }

        let mut tracks = HashMap::with_capacity(raw.tracks.len());
        for (name, rec) in &raw.tracks {
            tracks.insert(name.to_ascii_lowercase(), rec.clone());
        }

        let mut snap = Self {
            revision,
            server_name: cfg.server.clone(),
            static_contexts,
            context_usage,
            primary_group_calc: cfg.primary_group_calculation,
            traversal: cfg.inheritance_traversal,
            users,
            users_by_uuid,
            user_static_chains: HashMap::new(),
            default_static_chain: None,
            name_to_uuid,
            groups,
            tracks,
            raw,
        };
        let empty = ContextSet::global();
        let all_groups_static = snap.groups.values().all(|g| {
            g.holder
                .parents
                .iter()
                .all(|p| p.expiry.is_none() && p.contexts.is_empty())
                && g.holder
                    .weights
                    .iter()
                    .all(|w| w.expiry.is_none() && w.contexts.is_empty())
        });
        if all_groups_static {
            snap.default_static_chain = Some(snap.resolve_inheritance_for_holder(
                &[],
                &empty,
                0,
                true,
            ));
            let mut static_chains = HashMap::with_capacity(snap.users.len());
            for (uuid_lower, u) in &snap.users {
                let user_static = u
                    .holder
                    .parents
                    .iter()
                    .all(|p| p.expiry.is_none() && p.contexts.is_empty());
                if user_static {
                    let chain = snap.resolve_inheritance_for_holder(
                        &u.holder.parents,
                        &empty,
                        0,
                        true,
                    );
                    static_chains.insert(uuid_lower.clone(), chain);
                }
            }
            snap.user_static_chains = static_chains;
        }
        snap
    }

    /// Merges server/static contexts into `query` without cloning when one side is empty.
    #[inline]
    pub fn effective_contexts<'a>(&'a self, query: &'a ContextSet) -> Cow<'a, ContextSet> {
        if query.is_empty() {
            Cow::Borrowed(&self.static_contexts)
        } else if self.static_contexts.is_empty() {
            Cow::Borrowed(query)
        } else {
            let mut merged = self.static_contexts.clone();
            merged.merge_from(query);
            Cow::Owned(merged)
        }
    }

    /// Fast lock-free permission check keyed directly by ABI UUID `(hi, lo)` bits.
    /// Zero `Instant::now()`, zero UUID string formatting, zero chain/source allocations,
    /// and stack ASCII lowercase buffer for nodes up to 128 bytes.
    #[inline]
    pub fn check_user_abi_fast(
        &self,
        hi: u64,
        lo: u64,
        node: &str,
        query_ctx: &ContextSet,
        now_secs: i64,
    ) -> Tristate {
        let trimmed = node.trim();
        let mut lower_buf = [0u8; 128];
        let lower_owned;
        let queried_node = if trimmed.is_ascii() && trimmed.len() <= lower_buf.len() {
            for (dst, src) in lower_buf[..trimmed.len()].iter_mut().zip(trimmed.bytes()) {
                *dst = src.to_ascii_lowercase();
            }
            // SAFETY: ASCII bytes lowercased in place remain valid UTF-8.
            std::str::from_utf8(&lower_buf[..trimmed.len()]).unwrap_or(trimmed)
        } else {
            lower_owned = trimmed.to_ascii_lowercase();
            lower_owned.as_str()
        };
        let ctx = self.effective_contexts(query_ctx);
        let user_key = self.users_by_uuid.get(&(hi, lo));
        let user = user_key.and_then(|k| self.users.get(k));

        if let Some(u) = user
            && let Some(res) = eval_holder_fast(&u.holder, queried_node, &ctx, now_secs)
        {
            return res;
        }
        let static_chain = match user_key {
            Some(k) => self.user_static_chains.get(k).map(Vec::as_slice),
            None => self.default_static_chain.as_deref(),
        };
        if let Some(chain) = static_chain {
            for gname in chain {
                if let Some(g) = self.groups.get(gname)
                    && let Some(res) = eval_holder_fast(&g.holder, queried_node, &ctx, now_secs)
                {
                    return res;
                }
            }
            return Tristate::Undefined;
        }
        let initial_parents = user.map_or(&[][..], |u| u.holder.parents.as_slice());
        for gname in self.resolve_inheritance_for_holder(initial_parents, &ctx, now_secs, true) {
            if let Some(g) = self.groups.get(&gname)
                && let Some(res) = eval_holder_fast(&g.holder, queried_node, &ctx, now_secs)
            {
                return res;
            }
        }
        Tristate::Undefined
    }

    /// Returns all groups sorted by weight descending, then name ascending.
    pub fn groups_sorted_by_weight(&self) -> Vec<&CompiledGroup> {
        let mut list: Vec<&CompiledGroup> = self.groups.values().collect();
        list.sort_by(|a, b| b.base_weight.cmp(&a.base_weight).then_with(|| a.name.cmp(&b.name)));
        list
    }

    /// Resolves a username or UUID string to a canonical lowercase UUID if known.
    pub fn resolve_user_uuid(&self, name_or_uuid: &str) -> Option<String> {
        let lower = name_or_uuid.trim().to_ascii_lowercase();
        if self.users.contains_key(&lower) {
            return Some(lower);
        }
        self.name_to_uuid.get(&lower).cloned()
    }

    /// Collects all inherited group names for a starting holder using configured traversal
    /// (`depth-first-pre-order` or `breadth-first`), ordered with **highest weight first**
    /// (preserving traversal order on equal weights).
    pub fn resolve_inheritance_for_holder(
        &self,
        initial_parents: &[CompiledParent],
        ctx: &ContextSet,
        now_secs: i64,
        include_default: bool,
    ) -> Vec<String> {
        let mut visited = HashSet::<String>::new();
        let mut ordered = Vec::<(usize, i32, String)>::new();
        let mut seq = 0usize;

        let mut push_group = |name: &str, snap: &CompiledSnapshot, visited: &mut HashSet<String>| -> bool {
            let lower = name.to_ascii_lowercase();
            if !visited.insert(lower.clone()) {
                return false;
            }
            let weight = snap
                .groups
                .get(&lower)
                .map_or(0, |g| g.holder.weight(ctx, now_secs));
            ordered.push((seq, weight, lower));
            seq += 1;
            true
        };

        let seeds: Vec<String> = {
            let mut s: Vec<String> = initial_parents
                .iter()
                .filter(|p| p.active(ctx, now_secs))
                .map(|p| p.group.clone())
                .collect();
            if include_default
                && self.groups.contains_key("default")
                && !s.iter().any(|g| g == "default")
            {
                s.push("default".to_owned());
            }
            s
        };

        match self.traversal {
            InheritanceTraversal::DepthFirstPreOrder => {
                // Use explicit stack to avoid recursion blowup on deep graphs.
                let mut stack: Vec<String> = seeds.into_iter().rev().collect();
                while let Some(name) = stack.pop() {
                    if !push_group(&name, self, &mut visited) {
                        continue;
                    }
                    if let Some(group) = self.groups.get(&name) {
                        for parent in group.holder.parents.iter().rev() {
                            if parent.active(ctx, now_secs) && !visited.contains(&parent.group) {
                                stack.push(parent.group.clone());
                            }
                        }
                    }
                }
            }
            InheritanceTraversal::BreadthFirst => {
                let mut queue: VecDeque<String> = seeds.into_iter().collect();
                while let Some(name) = queue.pop_front() {
                    if !push_group(&name, self, &mut visited) {
                        continue;
                    }
                    if let Some(group) = self.groups.get(&name) {
                        for parent in &group.holder.parents {
                            if parent.active(ctx, now_secs) && !visited.contains(&parent.group) {
                                queue.push_back(parent.group.clone());
                            }
                        }
                    }
                }
            }
        }

        // Highest weight wins first; equal weight keeps traversal order.
        ordered.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        ordered.into_iter().map(|(_, _, name)| name).collect()
    }

    /// Evaluates a permission check for a user with full verbose trace.
    pub fn check_user_verbose(
        &self,
        uuid: &str,
        node: &str,
        query_ctx: &ContextSet,
        now_secs: i64,
    ) -> CheckTrace {
        let start = Instant::now();
        let uuid_lower = uuid.trim().to_ascii_lowercase();
        let queried_node = node.trim().to_ascii_lowercase();
        let ctx = self.effective_contexts(query_ctx);

        let user = self.users.get(&uuid_lower);
        let initial_parents = user.map_or(&[][..], |u| u.holder.parents.as_slice());
        let inherited = self.resolve_inheritance_for_holder(initial_parents, &ctx, now_secs, true);

        // Build holder chain: user first, then inherited groups (weight desc, DFS pre-order).
        let mut chain: Vec<(&CompiledHolder, String, Option<String>)> =
            Vec::with_capacity(inherited.len() + 1);
        if let Some(u) = user {
            chain.push((&u.holder, format!("user:{uuid_lower}"), None));
        }
        for gname in inherited {
            if let Some(g) = self.groups.get(&gname) {
                chain.push((&g.holder, format!("group:{gname}"), Some(gname)));
            }
        }

        let (result, matched_node, source, via_group) =
            eval_chain(&chain, &queried_node, &ctx, now_secs);

        CheckTrace {
            result,
            queried_node,
            matched_node,
            source,
            via_group,
            contexts: ctx.into_owned(),
            duration_us: start.elapsed().as_micros() as u64,
        }
    }

    /// Fast lock-free permission check for a user.
    #[inline]
    pub fn check_user(
        &self,
        uuid: &str,
        node: &str,
        query_ctx: &ContextSet,
        now_secs: i64,
    ) -> Tristate {
        if let Ok(parsed) = uuid::Uuid::parse_str(uuid.trim()) {
            let bytes = parsed.as_bytes();
            let hi = u64::from_be_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
            ]);
            let lo = u64::from_be_bytes([
                bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14],
                bytes[15],
            ]);
            return self.check_user_abi_fast(hi, lo, node, query_ctx, now_secs);
        }
        self.check_user_verbose(uuid, node, query_ctx, now_secs).result
    }

    /// Evaluates a permission check directly on a group (including its inherited parents).
    pub fn check_group_verbose(
        &self,
        group_name: &str,
        node: &str,
        query_ctx: &ContextSet,
        now_secs: i64,
    ) -> CheckTrace {
        let start = Instant::now();
        let g_lower = group_name.trim().to_ascii_lowercase();
        let queried_node = node.trim().to_ascii_lowercase();
        let ctx = self.effective_contexts(query_ctx);

        let Some(group) = self.groups.get(&g_lower) else {
            return CheckTrace {
                result: Tristate::Undefined,
                queried_node,
                matched_node: None,
                source: "none".to_owned(),
                via_group: None,
                contexts: ctx.into_owned(),
                duration_us: start.elapsed().as_micros() as u64,
            };
        };

        let inherited =
            self.resolve_inheritance_for_holder(&group.holder.parents, &ctx, now_secs, false);
        let mut chain = vec![(&group.holder, format!("group:{g_lower}"), None)];
        for parent in inherited {
            if parent != g_lower
                && let Some(pg) = self.groups.get(&parent)
            {
                chain.push((&pg.holder, format!("group:{parent}"), Some(parent)));
            }
        }
        let (result, matched_node, source, via_group) =
            eval_chain(&chain, &queried_node, &ctx, now_secs);
        CheckTrace {
            result,
            queried_node,
            matched_node,
            source,
            via_group,
            contexts: ctx.into_owned(),
            duration_us: start.elapsed().as_micros() as u64,
        }
    }

    /// Returns all effective group names for a user (primary group first when present).
    pub fn user_groups(&self, uuid: &str, query_ctx: &ContextSet, now_secs: i64) -> Vec<String> {
        let uuid_lower = uuid.trim().to_ascii_lowercase();
        let ctx = self.effective_contexts(query_ctx);
        let user = self.users.get(&uuid_lower);
        let initial_parents = user.map_or(&[][..], |u| u.holder.parents.as_slice());
        let mut groups =
            self.resolve_inheritance_for_holder(initial_parents, &ctx, now_secs, true);
        if groups.is_empty() {
            groups.push("default".to_owned());
        }
        let primary = self.user_primary_group(&uuid_lower, query_ctx, now_secs);
        if let Some(pos) = groups.iter().position(|g| g == &primary)
            && pos > 0
        {
            groups.remove(pos);
            groups.insert(0, primary);
        }
        groups
    }

    /// Returns the direct parent groups of a user (active in `query_ctx`).
    pub fn user_direct_groups(
        &self,
        uuid: &str,
        query_ctx: &ContextSet,
        now_secs: i64,
    ) -> Vec<String> {
        let uuid_lower = uuid.trim().to_ascii_lowercase();
        let ctx = self.effective_contexts(query_ctx);
        let Some(user) = self.users.get(&uuid_lower) else {
            return vec!["default".to_owned()];
        };
        let mut list: Vec<String> = user
            .holder
            .parents
            .iter()
            .filter(|p| p.active(&ctx, now_secs))
            .map(|p| p.group.clone())
            .collect();
        if list.is_empty() {
            list.push("default".to_owned());
        }
        list
    }

    /// Resolves a user's primary group according to `primary-group-calculation`.
    pub fn user_primary_group(
        &self,
        uuid: &str,
        query_ctx: &ContextSet,
        now_secs: i64,
    ) -> String {
        let uuid_lower = uuid.trim().to_ascii_lowercase();
        let ctx = self.effective_contexts(query_ctx);
        let user = self.users.get(&uuid_lower);
        let stored = user
            .map(|u| u.primary_group.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("default");

        match self.primary_group_calc {
            PrimaryGroupCalc::Stored => stored.to_owned(),
            PrimaryGroupCalc::ParentsByWeight | PrimaryGroupCalc::ParentsByWeightNotAllOfThem => {
                let Some(u) = user else {
                    return stored.to_owned();
                };
                let direct: Vec<(i32, &str)> = u
                    .holder
                    .parents
                    .iter()
                    .filter(|p| p.active(&ctx, now_secs))
                    .map(|p| {
                        let w = self
                            .groups
                            .get(&p.group)
                            .map_or(0, |g| g.holder.weight(&ctx, now_secs));
                        (w, p.group.as_str())
                    })
                    .collect();
                direct
                    .into_iter()
                    .max_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(a.1)))
                    .map_or_else(|| stored.to_owned(), |(_, name)| name.to_owned())
            }
        }
    }

    /// Returns the highest-weight effective group name for a user.
    pub fn user_highest_group(
        &self,
        uuid: &str,
        query_ctx: &ContextSet,
        now_secs: i64,
    ) -> String {
        let uuid_lower = uuid.trim().to_ascii_lowercase();
        let ctx = self.effective_contexts(query_ctx);
        let initial_parents = self
            .users
            .get(&uuid_lower)
            .map_or(&[][..], |u| u.holder.parents.as_slice());
        self.resolve_inheritance_for_holder(initial_parents, &ctx, now_secs, true)
            .into_iter()
            .next()
            .unwrap_or_else(|| "default".to_owned())
    }

    /// Resolves the highest-priority prefix for a user.
    pub fn user_prefix(&self, uuid: &str, query_ctx: &ContextSet, now_secs: i64) -> Option<String> {
        self.resolve_user_affix(uuid, query_ctx, now_secs, true)
    }

    /// Resolves the highest-priority suffix for a user.
    pub fn user_suffix(&self, uuid: &str, query_ctx: &ContextSet, now_secs: i64) -> Option<String> {
        self.resolve_user_affix(uuid, query_ctx, now_secs, false)
    }

    fn resolve_user_affix(
        &self,
        uuid: &str,
        query_ctx: &ContextSet,
        now_secs: i64,
        is_prefix: bool,
    ) -> Option<String> {
        let uuid_lower = uuid.trim().to_ascii_lowercase();
        let ctx = self.effective_contexts(query_ctx);
        let user = self.users.get(&uuid_lower);
        let initial_parents = user.map_or(&[][..], |u| u.holder.parents.as_slice());
        let inherited = self.resolve_inheritance_for_holder(initial_parents, &ctx, now_secs, true);

        let mut best: Option<(i32, usize, String)> = None;
        let mut consider = |list: &[CompiledMeta], holder_rank: usize| {
            for m in list {
                if !m.active(&ctx, now_secs) {
                    continue;
                }
                let better = match best {
                    None => true,
                    Some((b_prio, b_rank, _)) => {
                        m.priority > b_prio || (m.priority == b_prio && holder_rank < b_rank)
                    }
                };
                if better {
                    best = Some((m.priority, holder_rank, m.value.clone()));
                }
            }
        };

        if let Some(u) = user {
            let list = if is_prefix {
                &u.holder.prefixes
            } else {
                &u.holder.suffixes
            };
            consider(list, 0);
        }
        for (idx, gname) in inherited.iter().enumerate() {
            if let Some(g) = self.groups.get(gname) {
                let list = if is_prefix {
                    &g.holder.prefixes
                } else {
                    &g.holder.suffixes
                };
                consider(list, idx + 1);
            }
        }
        best.map(|(_, _, v)| v)
    }

    /// Resolves a meta value for a user (own meta first, then inherited groups by weight).
    pub fn user_meta(
        &self,
        uuid: &str,
        meta_key: &str,
        query_ctx: &ContextSet,
        now_secs: i64,
    ) -> Option<String> {
        let uuid_lower = uuid.trim().to_ascii_lowercase();
        let key_lower = meta_key.trim().to_ascii_lowercase();
        let ctx = self.effective_contexts(query_ctx);
        let user = self.users.get(&uuid_lower);
        if let Some(u) = user
            && let Some(entries) = u.holder.metas.get(&key_lower)
            && let Some(m) = entries.iter().rev().find(|m| m.active(&ctx, now_secs))
        {
            return Some(m.value.clone());
        }
        let initial_parents = user.map_or(&[][..], |u| u.holder.parents.as_slice());
        for gname in self.resolve_inheritance_for_holder(initial_parents, &ctx, now_secs, true) {
            if let Some(g) = self.groups.get(&gname)
                && let Some(entries) = g.holder.metas.get(&key_lower)
                && let Some(m) = entries.iter().rev().find(|m| m.active(&ctx, now_secs))
            {
                return Some(m.value.clone());
            }
        }
        None
    }

    /// Resolves prefix/suffix/meta for a group (including inheritance).
    pub fn group_prefix(
        &self,
        group: &str,
        query_ctx: &ContextSet,
        now_secs: i64,
    ) -> Option<String> {
        self.resolve_group_affix(group, query_ctx, now_secs, true)
    }

    /// Resolves suffix for a group (including inheritance).
    pub fn group_suffix(
        &self,
        group: &str,
        query_ctx: &ContextSet,
        now_secs: i64,
    ) -> Option<String> {
        self.resolve_group_affix(group, query_ctx, now_secs, false)
    }

    fn resolve_group_affix(
        &self,
        group: &str,
        query_ctx: &ContextSet,
        now_secs: i64,
        is_prefix: bool,
    ) -> Option<String> {
        let g_lower = group.trim().to_ascii_lowercase();
        let ctx = self.effective_contexts(query_ctx);
        let g = self.groups.get(&g_lower)?;
        let inherited =
            self.resolve_inheritance_for_holder(&g.holder.parents, &ctx, now_secs, false);

        let mut best: Option<(i32, usize, String)> = None;
        let mut consider = |list: &[CompiledMeta], rank: usize| {
            for m in list {
                if !m.active(&ctx, now_secs) {
                    continue;
                }
                let better = match best {
                    None => true,
                    Some((bp, br, _)) => m.priority > bp || (m.priority == bp && rank < br),
                };
                if better {
                    best = Some((m.priority, rank, m.value.clone()));
                }
            }
        };
        consider(
            if is_prefix {
                &g.holder.prefixes
            } else {
                &g.holder.suffixes
            },
            0,
        );
        for (i, pg_name) in inherited.iter().enumerate() {
            if pg_name != &g_lower
                && let Some(pg) = self.groups.get(pg_name)
            {
                consider(
                    if is_prefix {
                        &pg.holder.prefixes
                    } else {
                        &pg.holder.suffixes
                    },
                    i + 1,
                );
            }
        }
        best.map(|(_, _, v)| v)
    }

    /// Resolves a meta value for a group (including inheritance).
    pub fn group_meta(
        &self,
        group: &str,
        meta_key: &str,
        query_ctx: &ContextSet,
        now_secs: i64,
    ) -> Option<String> {
        let g_lower = group.trim().to_ascii_lowercase();
        let k_lower = meta_key.trim().to_ascii_lowercase();
        let ctx = self.effective_contexts(query_ctx);
        let g = self.groups.get(&g_lower)?;
        if let Some(entries) = g.holder.metas.get(&k_lower)
            && let Some(m) = entries.iter().rev().find(|m| m.active(&ctx, now_secs))
        {
            return Some(m.value.clone());
        }
        for pg_name in self.resolve_inheritance_for_holder(&g.holder.parents, &ctx, now_secs, false)
        {
            if pg_name != g_lower
                && let Some(pg) = self.groups.get(&pg_name)
                && let Some(entries) = pg.holder.metas.get(&k_lower)
                && let Some(m) = entries.iter().rev().find(|m| m.active(&ctx, now_secs))
            {
                return Some(m.value.clone());
            }
        }
        None
    }

    /// Returns the display name of a group, if set.
    pub fn group_display_name(&self, group: &str) -> Option<String> {
        self.groups
            .get(&group.trim().to_ascii_lowercase())
            .and_then(|g| g.holder.display_name.clone())
    }

    /// Returns the expiry epoch seconds of a user's node (own or inherited), if temporary.
    pub fn node_expiry(
        &self,
        uuid: &str,
        node_key: &str,
        query_ctx: &ContextSet,
        now_secs: i64,
    ) -> Option<i64> {
        let uuid_lower = uuid.trim().to_ascii_lowercase();
        let key_lower = node_key.trim().to_ascii_lowercase();
        let ctx = self.effective_contexts(query_ctx);
        if let Some(u) = self.users.get(&uuid_lower)
            && let Some(exp) = u.holder.expiry_for(&key_lower, &ctx, now_secs)
        {
            return Some(exp);
        }
        let initial_parents = self
            .users
            .get(&uuid_lower)
            .map_or(&[][..], |u| u.holder.parents.as_slice());
        for gname in self.resolve_inheritance_for_holder(initial_parents, &ctx, now_secs, true) {
            if let Some(g) = self.groups.get(&gname)
                && let Some(exp) = g.holder.expiry_for(&key_lower, &ctx, now_secs)
            {
                return Some(exp);
            }
        }
        None
    }

    /// Searches all users and groups holding a node matching `pattern` (exact or substring `*`).
    pub fn search_node(&self, pattern: &str) -> Vec<(String, String, Node)> {
        let pat = pattern.trim().to_ascii_lowercase();
        let is_prefix = pat.ends_with('*');
        let needle = pat.trim_end_matches('*');
        let mut hits = Vec::new();
        for group in self.raw.groups.values() {
            for node in &group.nodes {
                let k = node.key.to_ascii_lowercase();
                if (is_prefix && k.starts_with(needle)) || (!is_prefix && k == pat) {
                    hits.push(("group".to_owned(), group.name.clone(), node.clone()));
                }
            }
        }
        for user in self.raw.users.values() {
            for node in &user.nodes {
                let k = node.key.to_ascii_lowercase();
                if (is_prefix && k.starts_with(needle)) || (!is_prefix && k == pat) {
                    let label = if user.username.is_empty() {
                        user.uuid.clone()
                    } else {
                        format!("{} ({})", user.username, user.uuid)
                    };
                    hits.push(("user".to_owned(), label, node.clone()));
                }
            }
        }
        hits
    }

    /// Lists all users that directly belong to `group_name`.
    pub fn group_members(&self, group_name: &str) -> Vec<&UserRecord> {
        let target = format!("group.{}", group_name.trim().to_ascii_lowercase());
        self.raw
            .users
            .values()
            .filter(|u| u.nodes.iter().any(|n| n.value && n.key == target))
            .collect()
    }

    /// Returns a sorted list of all distinct permission keys known in the snapshot (for Web Editor
    /// autocomplete!).
    pub fn known_permission_keys(&self) -> Vec<String> {
        let mut set = std::collections::BTreeSet::new();
        for g in self.raw.groups.values() {
            for n in &g.nodes {
                set.insert(n.key.clone());
            }
        }
        for u in self.raw.users.values() {
            for n in &u.nodes {
                set.insert(n.key.clone());
            }
        }
        set.into_iter().collect()
    }
}

/// Evaluates a permission node against an ordered holder chain:
/// 1. Exact node matches (user first, then weight-desc DFS groups)
/// 2. Longest wildcard match (`a.b.c.*` > `a.b.*` > `a.*` > `*`) — wait:
///    Exact beats wildcard even if on a parent group? In LuckPerms, per-holder evaluation checks
///    exact -> wildcard -> regex inside a single holder, OR explicit user override beats inherited!
///    Checking user's exact/wildcard/regex first? Wait: LuckPerms checks **all** nodes in weight
///    order and takes highest specificity: exact on user > wildcard on user > exact on admin > ...
///    Specifically:
///    - Check exact in holder order (user, then groups by weight desc).
///    - Actually, in LuckPerms `NodeMap` evaluation, a **user's explicit negation (`-a.b`) OR
///      exact grant (`a.b`)** ALWAYS beats an inherited group's `*`. And a group's explicit
///      `a.b = false` beats a lower-weight group's `a.b = true` or `* = true`!
///
///    So per-holder (user first, then groups by weight desc), check:
///    exact -> longest wildcard -> regex! First holder with a matching rule wins!
///    Let's verify that edge case:
///    - User has `foo.bar = false`, group `admin` has `foo.* = true` -> user wins (`false`).
///    - User has `foo.* = false`, group `admin` has `foo.bar = true` -> user wins (`false`).
///    - Group `vip` (weight 10) has `fly = true`, group `default` (weight 0) has `fly = false` -> `vip` wins (`true`).
///    - Group `default` has `essentials.* = true` and `essentials.gamemode = false` -> exact beats wildcard inside `default` (`false`).
#[inline]
fn eval_holder_fast(
    holder: &CompiledHolder,
    queried_node: &str,
    ctx: &ContextSet,
    now_secs: i64,
) -> Option<Tristate> {
    if let Some(p) = holder.lookup_exact(queried_node, ctx, now_secs) {
        return Some(Tristate::from_bool(p.value));
    }
    if let Some((_, p)) = holder.lookup_wildcard(queried_node, ctx, now_secs) {
        return Some(Tristate::from_bool(p.value));
    }
    if let Some(p) = holder.lookup_regex(queried_node, ctx, now_secs) {
        return Some(Tristate::from_bool(p.value));
    }
    None
}

fn eval_chain(
    chain: &[(&CompiledHolder, String, Option<String>)],
    queried_node: &str,
    ctx: &ContextSet,
    now_secs: i64,
) -> (Tristate, Option<String>, String, Option<String>) {
    // Pass 1: per holder in priority order (user -> highest-weight group -> ...).
    for (holder, source, via_group) in chain {
        if let Some(p) = holder.lookup_exact(queried_node, ctx, now_secs) {
            return (
                Tristate::from_bool(p.value),
                Some(p.raw_key.clone()),
                source.clone(),
                via_group.clone(),
            );
        }
        if let Some((_, p)) = holder.lookup_wildcard(queried_node, ctx, now_secs) {
            return (
                Tristate::from_bool(p.value),
                Some(p.raw_key.clone()),
                source.clone(),
                via_group.clone(),
            );
        }
        if let Some(p) = holder.lookup_regex(queried_node, ctx, now_secs) {
            return (
                Tristate::from_bool(p.value),
                Some(p.raw_key.clone()),
                source.clone(),
                via_group.clone(),
            );
        }
    }
    (Tristate::Undefined, None, "none".to_owned(), None)
}

/// Helper to build a [`GroupRecord`] quickly in tests and defaults.
#[allow(dead_code)]
pub fn make_group(name: &str, nodes: Vec<Node>) -> GroupRecord {
    GroupRecord {
        name: name.to_ascii_lowercase(),
        nodes,
        }
}

/// Helper to build a [`UserRecord`] quickly in tests.
#[allow(dead_code)]
pub fn make_user(uuid: &str, username: &str, primary_group: &str, nodes: Vec<Node>) -> UserRecord {
    UserRecord {
        uuid: uuid.to_ascii_lowercase(),
        username: username.to_ascii_lowercase(),
        primary_group: primary_group.to_ascii_lowercase(),
        nodes,
    }
}
