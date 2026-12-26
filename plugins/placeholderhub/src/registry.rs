//! Expansion trait, registry, and host environment abstraction (enabling offline unit testing).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use dashmap::DashMap;
use uuid::Uuid;

use crate::config::HubConfig;

/// Cached equipment slot snapshot.
#[derive(Clone, Debug, Default)]
pub struct ArmorItemSnapshot {
    pub id: String,
    pub display_name: String,
    pub count: u32,
    pub damage: i32,
    pub max_damage: i32,
}

/// Live cached snapshot of a player's context-requiring state.
#[derive(Clone, Debug, Default)]
pub struct PlayerSnapshot {
    pub name: String,
    pub display_name: String,
    pub list_name: String,
    pub world: String,
    pub biome: String,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub yaw: f32,
    pub pitch: f32,
    pub gamemode: u32,
    pub health: f64,
    pub max_health: f64,
    pub absorption: f64,
    pub food: i64,
    pub saturation: f64,
    pub xp_level: i64,
    pub xp_progress: f64,
    pub xp_total: i64,
    pub air: i64,
    pub flying: bool,
    pub may_fly: bool,
    pub sneaking: bool,
    pub sprinting: bool,
    pub on_ground: bool,
    pub swimming: bool,
    pub gliding: bool,
    pub sleeping: bool,
    pub walk_speed: f64,
    pub fly_speed: f64,
    pub selected_slot: i64,
    pub empty_slots: u32,
    pub light_block: i32,
    pub light_sky: i32,
    pub player_time: i64,
    pub player_time_fixed: bool,
    pub player_weather: i64,
    pub ping: i32,
    pub op_level: u32,
    pub ip: String,
    pub brand: String,
    pub client_version: String,
    pub protocol: i32,
    pub edition: u32,
    pub first_played_ms: i64,
    pub last_played_ms: i64,
    pub played_before: bool,
    pub main_hand: ArmorItemSnapshot,
    pub off_hand: ArmorItemSnapshot,
    /// `[helmet, chestplate, leggings, boots]`
    pub armor: [ArmorItemSnapshot; 4],
    pub stats: HashMap<String, i32>,
    pub advancements_done: HashSet<String>,
    pub total_advancements: usize,
}

/// Snapshot of a loaded world's properties.
#[derive(Clone, Debug, Default)]
pub struct WorldSnapshot {
    pub name: String,
    pub dimension: String,
    pub environment: u32,
    pub seed: i64,
    pub min_y: i32,
    pub height: u32,
    pub time: i64,
    pub weather: u32,
    pub raining: bool,
    pub thundering: bool,
    pub difficulty: String,
    pub players: u32,
}

/// Snapshot of server-wide metrics.
#[derive(Clone, Debug, Default)]
pub struct ServerMetrics {
    pub online: u32,
    pub max_players: u32,
    pub tick: u64,
    pub tps: f64,
    pub tps_1: f64,
    pub tps_5: f64,
    pub tps_15: f64,
    pub mspt: f64,
    pub mspt_min: f64,
    pub mspt_max: f64,
    pub mspt_median: f64,
    pub mspt_p95: f64,
    pub tick_rate: f64,
    pub ram_used_bytes: u64,
    pub ram_free_bytes: u64,
    pub ram_total_bytes: u64,
    pub ram_max_bytes: u64,
    pub uptime_secs: u64,
    pub version: String,
    pub protocol: i32,
    pub software: String,
    pub software_version: String,
    pub motd: String,
    pub unique_joins: usize,
    pub whitelist_on: bool,
    pub paused: bool,
}

/// Team info snapshot.
#[derive(Clone, Debug, Default)]
pub struct TeamSnapshot {
    pub name: String,
    pub display_name: String,
    pub prefix: String,
    pub suffix: String,
    pub color: String,
    pub friendly_fire: bool,
    pub collision_rule: String,
    pub nametag_visibility: String,
    pub member_count: usize,
}

/// Host abstraction so all 25 expansions work both live inside Soulshale and in unit tests.
pub trait ResolveEnv: Send + Sync {
    fn player_snapshot(&self, uuid: Uuid) -> Option<PlayerSnapshot>;
    fn online_players(&self) -> Vec<(Uuid, String, String)>;
    fn is_online(&self, uuid: Uuid) -> bool;
    fn has_permission(&self, uuid: Uuid, node: &str) -> Option<bool>;
    fn world_info(&self, name: &str) -> Option<WorldSnapshot>;
    fn all_worlds(&self) -> Vec<WorldSnapshot>;
    fn server_metrics(&self) -> ServerMetrics;
    fn team_of(&self, holder: &str) -> Option<TeamSnapshot>;
    fn current_tick(&self) -> u64;
    fn unix_timestamp_ms(&self) -> i64;
    fn external_placeholder(&self, namespace: &str, params: &str, player: Option<Uuid>) -> Option<String>;
    fn groups_of(&self, player: Uuid) -> Vec<String>;
    fn group_value(&self, player: Uuid, kind: GroupField<'_>) -> Option<String>;
    fn economy_balance(&self, player: Uuid, currency: &str) -> Option<f64>;
    fn economy_format(&self, currency: &str, amount: f64) -> Option<String>;
    fn economy_currency_name(&self, currency: &str, plural: bool) -> Option<String>;
    fn economy_has_account(&self, player: Uuid) -> Option<bool>;
    fn pointledger_value(&self, player: Option<Uuid>, params: &str) -> Option<String>;
    fn protection_may(&self, player: Uuid, action: ProtectionKind) -> Option<bool>;
}

/// Group metadata query field.
#[derive(Clone, Copy, Debug)]
pub enum GroupField<'a> {
    PrimaryGroup,
    Prefix,
    Suffix,
    Meta(&'a str),
}

/// Protection check kind for the `worldguard` expansion.
#[derive(Clone, Copy, Debug)]
pub enum ProtectionKind {
    Place,
    Break,
    Interact,
    Enter,
}

/// A single placeholder expansion (built-in or dynamically registered via `placeholderhub.v1`).
pub trait Expansion: Send + Sync + 'static {
    /// Lowercase expansion identifier (e.g. `"player"`, `"math"`).
    fn id(&self) -> &'static str;
    /// Expansion author.
    fn author(&self) -> &'static str {
        "PlaceholderHub"
    }
    /// Expansion version string.
    fn version(&self) -> &'static str {
        "1.0.0"
    }
    /// Short human-readable description.
    fn description(&self) -> &'static str {
        ""
    }
    /// Resolves `%<id>_<params>%` for optional `player`.
    fn resolve(
        &self,
        env: &dyn ResolveEnv,
        cfg: &HubConfig,
        player: Option<Uuid>,
        params: &str,
    ) -> Option<String>;
    /// Resolves `%rel_<id>_<params>%` for two players.
    fn resolve_relational(
        &self,
        _env: &dyn ResolveEnv,
        _cfg: &HubConfig,
        _one: Option<Uuid>,
        _two: Option<Uuid>,
        _params: &str,
    ) -> Option<String> {
        None
    }
}

/// Public metadata for `/papi list` and `/papi info`.
#[derive(Clone, Debug)]
pub struct ExpansionInfo {
    pub id: String,
    pub author: String,
    pub version: String,
    pub description: String,
    pub builtin: bool,
    pub enabled: bool,
}

struct RegisteredEntry {
    expansion: Arc<dyn Expansion>,
    author: String,
    version: String,
    description: String,
    builtin: bool,
    enabled: AtomicBool,
}

/// Thread-safe registry of built-in and dynamically registered native expansions.
#[derive(Default)]
pub struct ExpansionRegistry {
    entries: DashMap<String, Arc<RegisteredEntry>>,
}

impl std::fmt::Debug for ExpansionRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExpansionRegistry")
            .field("count", &self.entries.len())
            .finish()
    }
}

impl ExpansionRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a static Rust expansion.
    pub fn register(&self, expansion: Box<dyn Expansion>, builtin: bool) {
        let id = expansion.id().to_ascii_lowercase();
        let author = expansion.author().to_owned();
        let version = expansion.version().to_owned();
        let description = expansion.description().to_owned();
        self.entries.insert(
            id,
            Arc::new(RegisteredEntry {
                expansion: Arc::from(expansion),
                author,
                version,
                description,
                builtin,
                enabled: AtomicBool::new(true),
            }),
        );
    }

    /// Registers a dynamic expansion with explicit string metadata (e.g. from C-ABI).
    pub fn register_dynamic(
        &self,
        id: String,
        author: String,
        version: String,
        description: String,
        expansion: Arc<dyn Expansion>,
    ) {
        let key = id.to_ascii_lowercase();
        self.entries.insert(
            key,
            Arc::new(RegisteredEntry {
                expansion,
                author,
                version,
                description,
                builtin: false,
                enabled: AtomicBool::new(true),
            }),
        );
    }

    /// Enables or disables a registered expansion by id.
    pub fn set_enabled(&self, id: &str, enabled: bool) -> bool {
        if let Some(entry) = self.entries.get(&id.to_ascii_lowercase()) {
            entry.enabled.store(enabled, Ordering::Relaxed);
            true
        } else {
            false
        }
    }

    /// Removes an expansion entirely from the registry.
    pub fn unregister(&self, id: &str) -> bool {
        self.entries.remove(&id.to_ascii_lowercase()).is_some()
    }

    /// Returns true if an expansion is registered (and enabled).
    pub fn has_enabled(&self, id: &str) -> bool {
        self.entries
            .get(&id.to_ascii_lowercase())
            .is_some_and(|e| e.enabled.load(Ordering::Relaxed))
    }

    /// Number of currently enabled expansions.
    pub fn enabled_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.enabled.load(Ordering::Relaxed))
            .count()
    }

    /// Total number of registered expansions (enabled + disabled).
    pub fn total_count(&self) -> usize {
        self.entries.len()
    }

    /// Lists all expansions sorted alphabetically by id.
    pub fn list_info(&self) -> Vec<ExpansionInfo> {
        let mut out: Vec<ExpansionInfo> = self
            .entries
            .iter()
            .map(|item| {
                let e = item.value();
                ExpansionInfo {
                    id: item.key().clone(),
                    author: e.author.clone(),
                    version: e.version.clone(),
                    description: e.description.clone(),
                    builtin: e.builtin,
                    enabled: e.enabled.load(Ordering::Relaxed),
                }
            })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// Metadata lookup for a single expansion.
    pub fn info(&self, id: &str) -> Option<ExpansionInfo> {
        let key = id.to_ascii_lowercase();
        let entry = self.entries.get(&key)?;
        Some(ExpansionInfo {
            id: key,
            author: entry.author.clone(),
            version: entry.version.clone(),
            description: entry.description.clone(),
            builtin: entry.builtin,
            enabled: entry.enabled.load(Ordering::Relaxed),
        })
    }

    /// Resolves `%<id>_<params>%` via the matching enabled expansion.
    pub fn resolve_one(
        &self,
        id: &str,
        env: &dyn ResolveEnv,
        cfg: &HubConfig,
        player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        let entry = self.entries.get(id)?.clone();
        if !entry.enabled.load(Ordering::Relaxed) {
            return None;
        }
        entry.expansion.resolve(env, cfg, player, params)
    }

    /// Resolves `%rel_<id>_<params>%` via the matching enabled expansion.
    pub fn resolve_relational_one(
        &self,
        id: &str,
        env: &dyn ResolveEnv,
        cfg: &HubConfig,
        one: Option<Uuid>,
        two: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        let entry = self.entries.get(id)?.clone();
        if !entry.enabled.load(Ordering::Relaxed) {
            return None;
        }
        entry.expansion.resolve_relational(env, cfg, one, two, params)
    }
}

/// Offline mock environment for unit tests.
#[cfg(test)]
#[derive(Default, Debug)]
pub struct MockEnv {
    pub players: HashMap<Uuid, PlayerSnapshot>,
    pub permissions: HashMap<(Uuid, String), bool>,
    pub worlds: HashMap<String, WorldSnapshot>,
    pub server: ServerMetrics,
    pub teams: HashMap<String, TeamSnapshot>,
    pub externals: HashMap<(String, String), String>,
    pub groups: HashMap<Uuid, Vec<String>>,
    pub group_meta: HashMap<(Uuid, String), String>,
    pub balances: HashMap<(Uuid, String), f64>,
    pub points: HashMap<String, String>,
    pub tick: u64,
    pub unix_ms: i64,
    pub allow_protect: Option<bool>,
}

#[cfg(test)]
impl ResolveEnv for MockEnv {
    fn player_snapshot(&self, uuid: Uuid) -> Option<PlayerSnapshot> {
        self.players.get(&uuid).cloned()
    }
    fn online_players(&self) -> Vec<(Uuid, String, String)> {
        self.players
            .iter()
            .map(|(u, p)| (*u, p.name.clone(), p.world.clone()))
            .collect()
    }
    fn is_online(&self, uuid: Uuid) -> bool {
        self.players.contains_key(&uuid)
    }
    fn has_permission(&self, uuid: Uuid, node: &str) -> Option<bool> {
        self.permissions.get(&(uuid, node.to_owned())).copied()
    }
    fn world_info(&self, name: &str) -> Option<WorldSnapshot> {
        self.worlds.get(name).cloned()
    }
    fn all_worlds(&self) -> Vec<WorldSnapshot> {
        self.worlds.values().cloned().collect()
    }
    fn server_metrics(&self) -> ServerMetrics {
        self.server.clone()
    }
    fn team_of(&self, holder: &str) -> Option<TeamSnapshot> {
        self.teams.get(holder).cloned()
    }
    fn current_tick(&self) -> u64 {
        self.tick
    }
    fn unix_timestamp_ms(&self) -> i64 {
        if self.unix_ms > 0 {
            self.unix_ms
        } else {
            chrono::Utc::now().timestamp_millis()
        }
    }
    fn external_placeholder(
        &self,
        namespace: &str,
        params: &str,
        _player: Option<Uuid>,
    ) -> Option<String> {
        self.externals
            .get(&(namespace.to_ascii_lowercase(), params.to_owned()))
            .cloned()
    }
    fn groups_of(&self, player: Uuid) -> Vec<String> {
        self.groups.get(&player).cloned().unwrap_or_default()
    }
    fn group_value(&self, player: Uuid, kind: GroupField<'_>) -> Option<String> {
        let key = match kind {
            GroupField::PrimaryGroup => "__primary__".to_owned(),
            GroupField::Prefix => "__prefix__".to_owned(),
            GroupField::Suffix => "__suffix__".to_owned(),
            GroupField::Meta(k) => k.to_owned(),
        };
        self.group_meta.get(&(player, key)).cloned()
    }
    fn economy_balance(&self, player: Uuid, currency: &str) -> Option<f64> {
        self.balances.get(&(player, currency.to_owned())).copied()
    }
    fn economy_format(&self, _currency: &str, amount: f64) -> Option<String> {
        Some(format!("${amount:.2}"))
    }
    fn economy_currency_name(&self, _currency: &str, plural: bool) -> Option<String> {
        Some(if plural { "coins" } else { "coin" }.to_owned())
    }
    fn economy_has_account(&self, player: Uuid) -> Option<bool> {
        Some(self.balances.keys().any(|(u, _)| *u == player))
    }
    fn pointledger_value(&self, _player: Option<Uuid>, params: &str) -> Option<String> {
        self.points.get(params).cloned()
    }
    fn protection_may(&self, _player: Uuid, _action: ProtectionKind) -> Option<bool> {
        self.allow_protect
    }
}
