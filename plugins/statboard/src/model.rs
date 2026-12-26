//! Core statistics model matching `PlayerStats.jar` 1:1.

use std::collections::HashMap;

use uuid::Uuid;

/// Block action matching `com.yonn2222.stats.BlockAction`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlockAction {
    /// Block destroyed by a player.
    Broken,
    /// Block placed by a player.
    Placed,
}

impl BlockAction {
    /// Exact SQLite string stored in `player_block_stats.action`.
    pub const fn as_sql(self) -> &'static str {
        match self {
            Self::Broken => "BROKEN",
            Self::Placed => "PLACED",
        }
    }

    /// Parses a SQLite string into a [`BlockAction`].
    pub fn from_sql(s: &str) -> Option<Self> {
        match s {
            "BROKEN" => Some(Self::Broken),
            "PLACED" => Some(Self::Placed),
            _ => None,
        }
    }
}

/// Item action matching `com.yonn2222.stats.ItemAction`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ItemAction {
    /// Item crafted by a player.
    Crafted,
    /// Item dropped by a player.
    Dropped,
    /// Item picked up by a player.
    PickedUp,
}

impl ItemAction {
    /// Exact SQLite string stored in `player_item_stats.action`.
    pub const fn as_sql(self) -> &'static str {
        match self {
            Self::Crafted => "CRAFTED",
            Self::Dropped => "DROPPED",
            Self::PickedUp => "PICKED_UP",
        }
    }

    /// Parses a SQLite string into an [`ItemAction`].
    pub fn from_sql(s: &str) -> Option<Self> {
        match s {
            "CRAFTED" => Some(Self::Crafted),
            "DROPPED" => Some(Self::Dropped),
            "PICKED_UP" => Some(Self::PickedUp),
            _ => None,
        }
    }
}

/// Movement mode matching `com.yonn2222.stats.MovementMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MovementMode {
    /// Normal walking or unclassified movement.
    Walk,
    /// Sprinting movement.
    Sprint,
    /// Sneaking movement.
    Sneak,
}

/// Mutable per-player statistics record cached in memory and flushed to SQLite.
#[derive(Clone, Debug)]
pub struct PlayerStatistics {
    /// Player UUID.
    pub uuid: Uuid,
    /// Last known player username.
    pub name: String,
    /// Walk distance in blocks.
    pub walk_distance: f64,
    /// Sprint distance in blocks.
    pub sprint_distance: f64,
    /// Sneak distance in blocks.
    pub sneak_distance: f64,
    /// Total jump count.
    pub jump_count: i64,
    /// Total blocks broken.
    pub blocks_broken: i64,
    /// Total blocks placed.
    pub blocks_placed: i64,
    /// Total playtime in milliseconds (matching `PlayerStats.jar` DB).
    pub play_time_ms: i64,
    /// Total death count.
    pub death_count: i64,
    /// Total join count.
    pub join_count: i64,
    /// Last update Unix epoch seconds.
    pub updated_at: i64,
    /// Per-material broken block counts.
    pub broken_blocks: HashMap<String, i64>,
    /// Per-material placed block counts.
    pub placed_blocks: HashMap<String, i64>,
    /// Per-key interaction counts (e.g. `block:grass_block`).
    pub interactions: HashMap<String, i64>,
    /// Per-entity kill counts (e.g. `ZOMBIE`).
    pub entity_kills: HashMap<String, i64>,
    /// Per-material crafted item counts.
    pub crafted_items: HashMap<String, i64>,
    /// Per-material dropped item counts.
    pub dropped_items: HashMap<String, i64>,
    /// Per-material picked-up item counts.
    pub picked_up_items: HashMap<String, i64>,
    /// Whether this record has unsaved changes.
    pub dirty: bool,
}

impl PlayerStatistics {
    /// Creates an empty record for a player.
    pub fn new(uuid: Uuid, name: impl Into<String>) -> Self {
        Self {
            uuid,
            name: name.into(),
            walk_distance: 0.0,
            sprint_distance: 0.0,
            sneak_distance: 0.0,
            jump_count: 0,
            blocks_broken: 0,
            blocks_placed: 0,
            play_time_ms: 0,
            death_count: 0,
            join_count: 0,
            updated_at: 0,
            broken_blocks: HashMap::new(),
            placed_blocks: HashMap::new(),
            interactions: HashMap::new(),
            entity_kills: HashMap::new(),
            crafted_items: HashMap::new(),
            dropped_items: HashMap::new(),
            picked_up_items: HashMap::new(),
            dirty: false,
        }
    }

    /// Updates player username if changed.
    pub fn update_name(&mut self, name: &str) {
        if !name.is_empty() && self.name != name {
            self.name = name.to_owned();
            self.dirty = true;
        }
    }

    /// Adds distance for the given movement mode.
    pub fn add_distance(&mut self, mode: MovementMode, delta: f64) {
        if !delta.is_finite() || delta <= 0.0 || delta > 64.0 {
            return;
        }
        match mode {
            MovementMode::Walk => self.walk_distance += delta,
            MovementMode::Sprint => self.sprint_distance += delta,
            MovementMode::Sneak => self.sneak_distance += delta,
        }
        self.dirty = true;
    }

    /// Increments jump counter.
    pub fn increment_jump(&mut self) {
        self.jump_count += 1;
        self.dirty = true;
    }

    /// Records a block break or place event.
    pub fn record_block(&mut self, action: BlockAction, material: &str) {
        let key = normalize_material_key(material);
        match action {
            BlockAction::Broken => {
                self.blocks_broken += 1;
                *self.broken_blocks.entry(key).or_insert(0) += 1;
            }
            BlockAction::Placed => {
                self.blocks_placed += 1;
                *self.placed_blocks.entry(key).or_insert(0) += 1;
            }
        }
        self.dirty = true;
    }

    /// Records a block or item interaction key (e.g. `block:grass_block`).
    pub fn record_interaction(&mut self, key: &str) {
        if key.is_empty() {
            return;
        }
        let normalized = key.to_ascii_lowercase();
        *self.interactions.entry(normalized).or_insert(0) += 1;
        self.dirty = true;
    }

    /// Records an entity kill.
    pub fn record_entity_kill(&mut self, entity: &str) {
        let key = normalize_material_key(entity);
        *self.entity_kills.entry(key).or_insert(0) += 1;
        self.dirty = true;
    }

    /// Records an item action (crafted, dropped, picked up) with quantity.
    pub fn record_item(&mut self, action: ItemAction, material: &str, amount: i64) {
        if amount <= 0 {
            return;
        }
        let key = normalize_material_key(material);
        let map = match action {
            ItemAction::Crafted => &mut self.crafted_items,
            ItemAction::Dropped => &mut self.dropped_items,
            ItemAction::PickedUp => &mut self.picked_up_items,
        };
        *map.entry(key).or_insert(0) += amount;
        self.dirty = true;
    }

    /// Increments death counter.
    pub fn increment_death(&mut self) {
        self.death_count += 1;
        self.dirty = true;
    }

    /// Increments join counter.
    pub fn increment_join(&mut self) {
        self.join_count += 1;
        self.dirty = true;
    }

    /// Adds elapsed playtime in milliseconds.
    pub fn add_play_time_ms(&mut self, delta_ms: i64) {
        if delta_ms > 0 {
            self.play_time_ms = self.play_time_ms.saturating_add(delta_ms);
            self.dirty = true;
        }
    }

    /// Produces an immutable snapshot for display, GUI, or database flush.
    pub fn snapshot(&self) -> PlayerStatisticsSnapshot {
        PlayerStatisticsSnapshot {
            uuid: self.uuid,
            name: self.name.clone(),
            walk_distance: self.walk_distance,
            sprint_distance: self.sprint_distance,
            sneak_distance: self.sneak_distance,
            jump_count: self.jump_count,
            blocks_broken: self.blocks_broken,
            blocks_placed: self.blocks_placed,
            play_time_ms: self.play_time_ms,
            death_count: self.death_count,
            join_count: self.join_count,
            updated_at: self.updated_at,
            broken_blocks: self.broken_blocks.clone(),
            placed_blocks: self.placed_blocks.clone(),
            interactions: self.interactions.clone(),
            entity_kills: self.entity_kills.clone(),
            crafted_items: self.crafted_items.clone(),
            dropped_items: self.dropped_items.clone(),
            picked_up_items: self.picked_up_items.clone(),
        }
    }
}

/// Immutable snapshot matching `com.yonn2222.stats.PlayerStatisticsSnapshot`.
#[derive(Clone, Debug)]
pub struct PlayerStatisticsSnapshot {
    /// Player UUID.
    pub uuid: Uuid,
    /// Player username.
    pub name: String,
    /// Walk distance in blocks.
    pub walk_distance: f64,
    /// Sprint distance in blocks.
    pub sprint_distance: f64,
    /// Sneak distance in blocks.
    pub sneak_distance: f64,
    /// Jump count.
    pub jump_count: i64,
    /// Total blocks broken.
    pub blocks_broken: i64,
    /// Total blocks placed.
    pub blocks_placed: i64,
    /// Total playtime in milliseconds.
    pub play_time_ms: i64,
    /// Death count.
    pub death_count: i64,
    /// Join count.
    pub join_count: i64,
    /// Last updated epoch seconds.
    pub updated_at: i64,
    /// Per-material broken blocks.
    pub broken_blocks: HashMap<String, i64>,
    /// Per-material placed blocks.
    pub placed_blocks: HashMap<String, i64>,
    /// Per-key interactions.
    pub interactions: HashMap<String, i64>,
    /// Per-entity kills.
    pub entity_kills: HashMap<String, i64>,
    /// Per-material crafted items.
    pub crafted_items: HashMap<String, i64>,
    /// Per-material dropped items.
    pub dropped_items: HashMap<String, i64>,
    /// Per-material picked up items.
    pub picked_up_items: HashMap<String, i64>,
}

impl PlayerStatisticsSnapshot {
    /// Total distance walked + sprinted + sneaked.
    pub fn total_distance(&self) -> f64 {
        self.walk_distance + self.sprint_distance + self.sneak_distance
    }

    /// Total entity kills across all entity types.
    pub fn total_entity_kills(&self) -> i64 {
        self.entity_kills.values().copied().sum()
    }

    /// Total interactions across all interaction keys.
    pub fn total_interactions(&self) -> i64 {
        self.interactions.values().copied().sum()
    }

    /// Total crafted items across all materials.
    pub fn total_crafted(&self) -> i64 {
        self.crafted_items.values().copied().sum()
    }

    /// Total dropped items across all materials.
    pub fn total_dropped(&self) -> i64 {
        self.dropped_items.values().copied().sum()
    }

    /// Total picked-up items across all materials.
    pub fn total_picked_up(&self) -> i64 {
        self.picked_up_items.values().copied().sum()
    }

    /// Total playtime in whole seconds.
    pub fn play_time_secs(&self) -> i64 {
        self.play_time_ms / 1_000
    }
}

/// Summary leaderboard row for `/ps top`.
#[derive(Clone, Debug)]
pub struct TopEntry {
    /// Player UUID.
    pub uuid: Uuid,
    /// Player name.
    pub name: String,
    /// Numeric value (distance, count, or seconds).
    pub value: f64,
}

/// Normalizes a Minecraft key like `minecraft:grass_block` to `GRASS_BLOCK`.
pub fn normalize_material_key(raw: &str) -> String {
    let stripped = raw.strip_prefix("minecraft:").unwrap_or(raw);
    stripped.to_ascii_uppercase()
}
