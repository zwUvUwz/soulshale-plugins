//! Live per-player state cache (held item, offhand, armor, sneaking, health, food, gamemode)
//! and script-owned Chest GUI session tracker backed by `abi_support::menu::OpenMenuTracker`.

use std::collections::HashMap;

use abi_support::menu::OpenMenuTracker;
use dashmap::DashMap;
use soulshale_abi::Uuid;

use crate::host::ItemSnapshot;

/// Cached armor equipment snapshot for a player.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArmorSnapshot {
    /// Equipped helmet item, if any.
    pub helmet: Option<ItemSnapshot>,
    /// Equipped chestplate item, if any.
    pub chestplate: Option<ItemSnapshot>,
    /// Equipped leggings item, if any.
    pub leggings: Option<ItemSnapshot>,
    /// Equipped boots item, if any.
    pub boots: Option<ItemSnapshot>,
}

impl ArmorSnapshot {
    /// Converts into a Rhai `Map` with keys `helmet`, `chestplate`, `leggings`, `boots`.
    pub fn to_dynamic(&self) -> rhai::Dynamic {
        let mut map = rhai::Map::new();
        map.insert(
            "helmet".into(),
            self.helmet
                .as_ref()
                .map_or(rhai::Dynamic::UNIT, ItemSnapshot::to_dynamic),
        );
        map.insert(
            "chestplate".into(),
            self.chestplate
                .as_ref()
                .map_or(rhai::Dynamic::UNIT, ItemSnapshot::to_dynamic),
        );
        map.insert(
            "leggings".into(),
            self.leggings
                .as_ref()
                .map_or(rhai::Dynamic::UNIT, ItemSnapshot::to_dynamic),
        );
        map.insert(
            "boots".into(),
            self.boots
                .as_ref()
                .map_or(rhai::Dynamic::UNIT, ItemSnapshot::to_dynamic),
        );
        rhai::Dynamic::from_map(map)
    }
}

/// Cached live player state so synchronous Rhai event handlers can inspect items & stats
/// without violating Soulshale's owner-thread rules.
#[derive(Clone, Debug)]
pub struct PlayerCacheEntry {
    /// Cached mainhand item.
    pub held_item: Option<ItemSnapshot>,
    /// Cached offhand item.
    pub offhand_item: Option<ItemSnapshot>,
    /// Cached armor slots.
    pub armor: ArmorSnapshot,
    /// Whether the player is currently sneaking.
    pub is_sneaking: bool,
    /// Whether the player is currently elytra-gliding (`prop::GLIDING`).
    pub is_gliding: bool,
    /// Whether the player is currently standing on the ground (`prop::ON_GROUND`).
    pub is_on_ground: bool,
    /// Whether the player is currently flying (`prop::PLAYER_FLYING`).
    pub is_flying: bool,
    /// Whether the player is allowed to fly (`prop::PLAYER_MAY_FLY`).
    pub allow_flight: bool,
    /// Active fishing bobber entity UUID string, if any (`prop::PLAYER_FISHING`).
    pub fishing_hook: Option<String>,
    /// Cached current health (defaults to 20.0).
    pub health: f64,
    /// Cached max health (defaults to 20.0).
    pub max_health: f64,
    /// Cached food level 0..=20 (defaults to 20).
    pub food: i64,
    /// Cached gamemode string (e.g. `"survival"`).
    pub gamemode: String,
    /// Cached world name.
    pub world: String,
    /// Cached position `(x, y, z, yaw, pitch)`.
    pub pos: Option<(f64, f64, f64, f64, f64)>,
}

impl Default for PlayerCacheEntry {
    fn default() -> Self {
        Self {
            held_item: None,
            offhand_item: None,
            armor: ArmorSnapshot::default(),
            is_sneaking: false,
            is_gliding: false,
            is_on_ground: false,
            is_flying: false,
            allow_flight: false,
            fishing_hook: None,
            health: 20.0,
            max_health: 20.0,
            food: 20,
            gamemode: "survival".to_owned(),
            world: String::new(),
            pos: None,
        }
    }
}

/// Metadata stored per open script Chest GUI session.
#[derive(Clone, Debug)]
pub struct ScriptGuiSession {
    /// Rhai callback function name invoked on click: `fn(player_uuid, slot, button, is_shift)`.
    pub click_fn: String,
    /// Number of top chest slots (`rows * 9`).
    pub top_size: u32,
}

/// Shared concurrent runtime cache for `scriptcore` (player items/state + open GUIs).
#[derive(Debug, Default)]
pub struct ScriptRuntimeCache {
    /// Per-player live cache keyed by lowercase hyphenated UUID string.
    pub players: DashMap<String, PlayerCacheEntry>,
    /// Active script-opened Chest GUIs tracked via `abi_support::menu::OpenMenuTracker`.
    pub guis: OpenMenuTracker<ScriptGuiSession>,
    /// Optional fallback block cache for synchronous reads when no owner context is active.
    pub block_cache: DashMap<(String, i64, i64, i64), String>,
    /// Fallback GUI session registry keyed by UUID string (for unit tests without host `open_menu`).
    pub gui_by_uuid: DashMap<String, (u32, ScriptGuiSession)>,
    /// Optional fallback entity cache for tests/offline inspection: `uuid -> (world, type, x, y, z)`.
    pub mock_entities: DashMap<String, (String, String, f64, f64, f64)>,
    /// Extra metadata map (reserved for future diagnostics).
    pub stats: DashMap<String, HashMap<String, String>>,
}

impl ScriptRuntimeCache {
    /// Creates an empty runtime cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Removes all cached state and GUI sessions for a disconnecting player.
    pub fn remove_player(&self, uuid: Uuid, uuid_str: &str) {
        self.players.remove(uuid_str);
        self.guis.close(uuid);
        self.gui_by_uuid.remove(uuid_str);
    }

    /// Updates a player's cached sneaking state.
    pub fn set_sneaking(&self, uuid_str: &str, sneaking: bool) {
        self.players
            .entry(uuid_str.to_owned())
            .or_default()
            .is_sneaking = sneaking;
    }

    /// Updates a player's cached mainhand item.
    pub fn set_held_item(&self, uuid_str: &str, item: Option<ItemSnapshot>) {
        self.players
            .entry(uuid_str.to_owned())
            .or_default()
            .held_item = item;
    }

    /// Updates a player's cached offhand item.
    pub fn set_offhand_item(&self, uuid_str: &str, item: Option<ItemSnapshot>) {
        self.players
            .entry(uuid_str.to_owned())
            .or_default()
            .offhand_item = item;
    }

    /// Updates a player's cached armor snapshot.
    pub fn set_armor(&self, uuid_str: &str, armor: ArmorSnapshot) {
        self.players.entry(uuid_str.to_owned()).or_default().armor = armor;
    }

    /// Updates a player's cached health/max_health.
    pub fn set_health(&self, uuid_str: &str, health: f64, max_health: Option<f64>) {
        let mut entry = self.players.entry(uuid_str.to_owned()).or_default();
        entry.health = health;
        if let Some(max) = max_health {
            entry.max_health = max;
        }
    }

    /// Updates a player's cached food level.
    pub fn set_food(&self, uuid_str: &str, food: i64) {
        self.players.entry(uuid_str.to_owned()).or_default().food = food.clamp(0, 20);
    }

    /// Updates a player's cached gamemode string.
    pub fn set_gamemode(&self, uuid_str: &str, gamemode: &str) {
        self.players
            .entry(uuid_str.to_owned())
            .or_default()
            .gamemode = gamemode.to_owned();
    }

    /// Updates a player's cached position.
    #[allow(clippy::too_many_arguments)]
    pub fn set_pos(&self, uuid_str: &str, world: &str, x: f64, y: f64, z: f64, yaw: f64, pitch: f64) {
        let mut entry = self.players.entry(uuid_str.to_owned()).or_default();
        entry.world = world.to_owned();
        entry.pos = Some((x, y, z, yaw, pitch));
    }
}
