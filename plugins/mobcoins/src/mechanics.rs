//! Pure gameplay mechanics, attribution trackers, rate limiters, and coin math for `mobcoins`.
//!
//! Kept free of host runtime globals so every rule can be deterministically unit-tested.

use std::collections::{HashMap, VecDeque};

use rand::Rng;

use crate::config::{RangeF64, normalize_key};

/// Spawn origin flags tracked per living mob entity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MobOrigin {
    /// Spawned by a monster spawner or trial spawner.
    pub spawner: bool,
    /// Created by slime or magma-cube splitting.
    pub split: bool,
}

/// Per-entity damage attribution accumulator.
#[derive(Clone, Debug, Default)]
pub struct EntityDamageRecord {
    /// Total damage recorded on this entity from all sources.
    pub total_damage: f64,
    /// Damage attributed to each player UUID (`u128`).
    pub by_player: HashMap<u128, f64>,
    /// Last update timestamp in epoch seconds (for stale eviction).
    pub last_seen_secs: f64,
}

impl EntityDamageRecord {
    /// Records `amount` damage, optionally attributed to `attacker_player`.
    pub fn record(&mut self, attacker_player: Option<u128>, amount: f64, now_secs: f64) {
        if !amount.is_finite() || amount <= 0.0 {
            return;
        }
        self.total_damage += amount;
        self.last_seen_secs = now_secs;
        if let Some(player) = attacker_player {
            *self.by_player.entry(player).or_insert(0.0) += amount;
        }
    }

    /// Fraction of total recorded damage dealt by `player` (`0.0..=1.0`).
    pub fn player_ratio(&self, player: u128) -> f64 {
        if self.total_damage <= 0.0 {
            return 0.0;
        }
        let dealt = self.by_player.get(&player).copied().unwrap_or(0.0);
        (dealt / self.total_damage).clamp(0.0, 1.0)
    }

    /// Returns `true` if `player` dealt at least `threshold` of the entity's total damage.
    pub fn meets_threshold(&self, player: u128, threshold: f64) -> bool {
        if threshold <= 0.0 {
            return true;
        }
        self.player_ratio(player) + 1e-9 >= threshold
    }
}

/// Thread-safe-compatible container tracking mob damage attribution (wrapped in a `Mutex` by
/// plugin state).
#[derive(Clone, Debug, Default)]
pub struct DamageTracker {
    records: HashMap<u128, EntityDamageRecord>,
    last_prune_secs: f64,
}

impl DamageTracker {
    /// Creates an empty tracker.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a hit on `entity`.
    pub fn record_damage(
        &mut self,
        entity: u128,
        attacker_player: Option<u128>,
        amount: f64,
        now_secs: f64,
    ) {
        if now_secs - self.last_prune_secs > 120.0 {
            self.prune(now_secs, 300.0);
        }
        self.records
            .entry(entity)
            .or_default()
            .record(attacker_player, amount, now_secs);
    }

    /// Returns whether `player` meets `threshold` damage share for `entity`.
    pub fn meets_hit_threshold(&self, entity: u128, player: u128, threshold: f64) -> bool {
        if threshold <= 0.0 {
            return true;
        }
        match self.records.get(&entity) {
            Some(rec) => rec.meets_threshold(player, threshold),
            // If no damage was ever recorded (e.g. instant kill command), allow only at 0 threshold.
            None => false,
        }
    }

    /// Removes and returns the damage record for `entity` (call on death).
    pub fn take_entity(&mut self, entity: u128) -> Option<EntityDamageRecord> {
        self.records.remove(&entity)
    }

    /// Evicts entries older than `max_age_secs`.
    pub fn prune(&mut self, now_secs: f64, max_age_secs: f64) {
        self.last_prune_secs = now_secs;
        self.records
            .retain(|_, rec| now_secs - rec.last_seen_secs <= max_age_secs);
    }

    /// Number of tracked entities.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Whether empty.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}

/// Tracks mob spawn/transform origins (`spawner`, `split`).
#[derive(Clone, Debug, Default)]
pub struct OriginTracker {
    entries: HashMap<u128, (MobOrigin, f64)>,
    last_prune_secs: f64,
}

impl OriginTracker {
    /// Creates an empty tracker.
    pub fn new() -> Self {
        Self::default()
    }

    /// Marks `entity` as spawned from a spawner.
    pub fn mark_spawner(&mut self, entity: u128, now_secs: f64) {
        self.maybe_prune(now_secs);
        let entry = self
            .entries
            .entry(entity)
            .or_insert((MobOrigin::default(), now_secs));
        entry.0.spawner = true;
        entry.1 = now_secs;
    }

    /// Marks `entity` as created by a slime/magma-cube split.
    pub fn mark_split(&mut self, entity: u128, now_secs: f64) {
        self.maybe_prune(now_secs);
        let entry = self
            .entries
            .entry(entity)
            .or_insert((MobOrigin::default(), now_secs));
        entry.0.split = true;
        entry.1 = now_secs;
    }

    /// Gets the recorded origin without removing it.
    pub fn get(&self, entity: u128) -> MobOrigin {
        self.entries
            .get(&entity)
            .map(|(o, _)| *o)
            .unwrap_or_default()
    }

    /// Removes and returns the recorded origin on death.
    pub fn take(&mut self, entity: u128) -> MobOrigin {
        self.entries
            .remove(&entity)
            .map(|(o, _)| o)
            .unwrap_or_default()
    }

    fn maybe_prune(&mut self, now_secs: f64) {
        if now_secs - self.last_prune_secs > 300.0 && self.entries.len() > 2_048 {
            self.last_prune_secs = now_secs;
            self.entries.retain(|_, (_, ts)| now_secs - *ts <= 1_800.0);
        }
    }
}

/// Block coordinate key for `limit-for-location`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LocationKey {
    /// World dimension/folder identifier.
    pub world: String,
    /// Block X.
    pub x: i32,
    /// Block Y.
    pub y: i32,
    /// Block Z.
    pub z: i32,
}

impl LocationKey {
    /// Constructs a [`LocationKey`] by flooring floating-point coordinates.
    pub fn from_pos(world: impl Into<String>, x: f64, y: f64, z: f64) -> Self {
        Self {
            world: world.into(),
            x: x.floor() as i32,
            y: y.floor() as i32,
            z: z.floor() as i32,
        }
    }
}

/// Rolling-window per-block-location kill coin limiter.
#[derive(Clone, Debug, Default)]
pub struct LocationLimiter {
    buckets: HashMap<LocationKey, VecDeque<f64>>,
    last_prune_secs: f64,
}

impl LocationLimiter {
    /// Creates an empty limiter.
    pub fn new() -> Self {
        Self::default()
    }

    /// Checks whether a drop is allowed at `loc` and records it when allowed.
    ///
    /// Returns `true` if `limit == 0` (feature disabled) or if fewer than `limit` drops occurred
    /// within the last `window_secs`.
    pub fn allow_and_record(
        &mut self,
        loc: LocationKey,
        limit: u32,
        window_secs: f64,
        now_secs: f64,
    ) -> bool {
        if limit == 0 || window_secs <= 0.0 {
            return true;
        }
        if now_secs - self.last_prune_secs > 300.0 {
            self.prune(window_secs, now_secs);
        }
        let queue = self.buckets.entry(loc).or_default();
        while let Some(&front) = queue.front() {
            if now_secs - front >= window_secs {
                queue.pop_front();
            } else {
                break;
            }
        }
        if queue.len() >= limit as usize {
            return false;
        }
        queue.push_back(now_secs);
        true
    }

    /// Removes expired buckets to keep memory bounded.
    pub fn prune(&mut self, window_secs: f64, now_secs: f64) {
        self.last_prune_secs = now_secs;
        self.buckets.retain(|_, queue| {
            while let Some(&front) = queue.front() {
                if now_secs - front >= window_secs {
                    queue.pop_front();
                } else {
                    break;
                }
            }
            !queue.is_empty()
        });
    }

    /// Clears all recorded locations.
    pub fn clear(&mut self) {
        self.buckets.clear();
    }
}

/// Result of validating a `/withdraw <worth> [amount]` request.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WithdrawPlan {
    /// Rounded worth per single coin item.
    pub worth_each: f64,
    /// Number of coin items to mint.
    pub count: u32,
    /// Total money deducted from economy (`worth_each * count`).
    pub total: f64,
}

/// Validation failure for `/withdraw`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WithdrawError {
    /// Non-finite or non-positive worth.
    InvalidWorth,
    /// Count < 1 or > max stack count (e.g. 64).
    InvalidAmount,
    /// Total exceeds `max-withdraw-amount`.
    ExceedsMax {
        /// Configured max withdraw limit.
        max: f64,
    },
    /// Player balance is below total.
    InsufficientFunds {
        /// Current player balance.
        balance: f64,
        /// Requested total.
        total: f64,
    },
}

/// Rounds `value` to `decimals` decimal places.
pub fn round_to_decimals(value: f64, decimals: u32) -> f64 {
    if !value.is_finite() {
        return 0.0;
    }
    let scale = 10_f64.powi(decimals.min(6) as i32);
    (value * scale).round() / scale
}

/// Rolls a uniform value inside `range` using `rng`.
pub fn roll_range(range: RangeF64, rng: &mut impl Rng) -> f64 {
    if (range.to - range.from).abs() < 1e-12 {
        return range.from;
    }
    rng.random_range(range.from..=range.to)
}

/// Computes `(worth_per_coin, coin_count)` for a mob or block coin drop.
pub fn compute_drop_coin(
    base_roll: f64,
    source_multiplier: f64,
    perm_multiplier: f64,
    enchant_level: u32,
    enchant_increment: f64,
    decimals: u32,
    drop_each_coin: bool,
) -> (f64, u32) {
    let enchant_factor = 1.0 + f64::from(enchant_level) * enchant_increment.max(0.0);
    let raw_total = base_roll.max(0.0)
        * source_multiplier.max(0.0)
        * perm_multiplier.max(0.0)
        * enchant_factor;

    if drop_each_coin {
        let count = raw_total.round().clamp(0.0, 64.0) as u32;
        if count == 0 {
            (0.0, 0)
        } else {
            (1.0, count)
        }
    } else {
        let rounded = round_to_decimals(raw_total, decimals);
        if rounded <= 0.0 {
            (0.0, 0)
        } else {
            (rounded, 1)
        }
    }
}

/// Computes how much money a player loses on death.
pub fn compute_death_loss(
    balance: f64,
    range: RangeF64,
    take_percentage: bool,
    decimals: u32,
    rng: &mut impl Rng,
) -> f64 {
    if !balance.is_finite() || balance <= 0.0 {
        return 0.0;
    }
    let roll = roll_range(range, rng).max(0.0);
    let raw_loss = if take_percentage {
        balance * (roll.clamp(0.0, 100.0) / 100.0)
    } else {
        roll
    };
    round_to_decimals(raw_loss.min(balance), decimals).max(0.0)
}

/// Validates and computes a `/withdraw <worth> [count]` plan.
pub fn compute_withdraw_plan(
    raw_worth: f64,
    count: u32,
    balance: f64,
    max_withdraw: f64,
    decimals: u32,
) -> Result<WithdrawPlan, WithdrawError> {
    if !raw_worth.is_finite() || raw_worth <= 0.0 {
        return Err(WithdrawError::InvalidWorth);
    }
    if count == 0 || count > 64 {
        return Err(WithdrawError::InvalidAmount);
    }
    let worth_each = round_to_decimals(raw_worth, decimals);
    if worth_each <= 0.0 {
        return Err(WithdrawError::InvalidWorth);
    }
    let total = round_to_decimals(worth_each * f64::from(count), decimals);
    if !total.is_finite() || total <= 0.0 {
        return Err(WithdrawError::InvalidWorth);
    }
    if max_withdraw > 0.0 && total > max_withdraw + 1e-9 {
        return Err(WithdrawError::ExceedsMax { max: max_withdraw });
    }
    if !balance.is_finite() || balance + 1e-9 < total {
        return Err(WithdrawError::InsufficientFunds { balance, total });
    }
    Ok(WithdrawPlan {
        worth_each,
        count,
        total,
    })
}

/// Strips port suffix from an IPv4 or bracketed IPv6 address (`"1.2.3.4:25565"` -> `"1.2.3.4"`,
/// `"[::1]:25565"` -> `"::1"`).
pub fn strip_port(addr: &str) -> &str {
    let trimmed = addr.trim();
    if let Some(rest) = trimmed.strip_prefix('[') {
        if let Some((ipv6, _)) = rest.split_once(']') {
            return ipv6;
        }
        return rest;
    }
    // Plain IPv4:port has exactly one colon; bare IPv6 has multiple colons.
    if trimmed.matches(':').count() == 1
        && let Some((host, _port)) = trimmed.split_once(':')
    {
        return host;
    }
    trimmed
}

/// Returns `true` when both socket addresses share the same non-empty host IP.
pub fn same_ip(addr_a: &str, addr_b: &str) -> bool {
    let a = strip_port(addr_a);
    let b = strip_port(addr_b);
    !a.is_empty() && !b.is_empty() && a.eq_ignore_ascii_case(b)
}

/// Extracts an enchantment level from `minecraft:enchantments` component SNBT.
///
/// Supports both modern flat maps (`{"minecraft:silk_touch":1}` / `{silk_touch:1s}`) and legacy
/// wrapped maps (`{levels:{"minecraft:fortune":3}}`).
pub fn extract_enchant_level(snbt: &str, enchantment_id: &str) -> u32 {
    let target = normalize_key(enchantment_id);
    let short = target.strip_prefix("minecraft:").unwrap_or(&target);
    let lower = snbt.to_ascii_lowercase();

    for candidate in [target.as_str(), short] {
        // Match quoted (`"minecraft:silk_touch":1`) or unquoted (`silk_touch:1`).
        for needle in [format!("\"{candidate}\""), format!("'{candidate}'"), candidate.to_owned()] {
            let mut search_from = 0;
            while let Some(rel) = lower[search_from..].find(&needle) {
                let start = search_from + rel;
                let after = start + needle.len();
                // Ensure we matched a whole identifier/key boundary before `start`.
                let boundary_ok = start == 0
                    || matches!(
                        lower.as_bytes()[start - 1],
                        b'{' | b',' | b' ' | b'\t' | b'\n'
                    );
                if boundary_ok {
                    let rest = lower[after..].trim_start();
                    if let Some(val_part) = rest.strip_prefix(':') {
                        let digits: String = val_part
                            .trim_start()
                            .chars()
                            .take_while(|c| c.is_ascii_digit())
                            .collect();
                        if let Ok(lvl) = digits.parse::<u32>() {
                            return lvl;
                        }
                    }
                }
                search_from = after;
            }
        }
    }
    0
}

/// Candidate integer permission multipliers checked in descending order (`mobcoins.multiplier.<n>`).
pub const MULTIPLIER_LEVELS: &[u32] = &[
    100, 75, 50, 25, 20, 15, 12, 10, 9, 8, 7, 6, 5, 4, 3, 2,
];

/// Resolves the highest `mobcoins.multiplier.<n>` permission held by a player (defaults to `1.0`).
pub fn resolve_permission_multiplier(has_perm: impl Fn(&str) -> bool) -> f64 {
    for &lvl in MULTIPLIER_LEVELS {
        let node = format!("mobcoins.multiplier.{lvl}");
        if has_perm(&node) {
            return f64::from(lvl);
        }
    }
    1.0
}

/// Returns `true` for Minecraft hostile / monster entities that drop coins under `hostile-drop`.
pub fn is_hostile_mob(entity_key: &str) -> bool {
    let key = normalize_key(entity_key);
    let short = key.strip_prefix("minecraft:").unwrap_or(&key);
    matches!(
        short,
        "blaze"
            | "bogged"
            | "breeze"
            | "cave_spider"
            | "creaking"
            | "creeper"
            | "drowned"
            | "elder_guardian"
            | "ender_dragon"
            | "enderman"
            | "endermite"
            | "evoker"
            | "ghast"
            | "giant"
            | "guardian"
            | "hoglin"
            | "husk"
            | "illusioner"
            | "magma_cube"
            | "phantom"
            | "piglin"
            | "piglin_brute"
            | "pillager"
            | "ravager"
            | "shulker"
            | "silverfish"
            | "skeleton"
            | "slime"
            | "spider"
            | "stray"
            | "vex"
            | "vindicator"
            | "warden"
            | "witch"
            | "wither"
            | "wither_skeleton"
            | "zoglin"
            | "zombie"
            | "zombie_villager"
            | "zombified_piglin"
    )
}

/// Returns `true` for Minecraft passive / neutral / friendly mobs controlled by `passive-drop`.
pub fn is_passive_mob(entity_key: &str) -> bool {
    let key = normalize_key(entity_key);
    let short = key.strip_prefix("minecraft:").unwrap_or(&key);
    matches!(
        short,
        "allay"
            | "armadillo"
            | "axolotl"
            | "bat"
            | "bee"
            | "camel"
            | "cat"
            | "chicken"
            | "cod"
            | "cow"
            | "dolphin"
            | "donkey"
            | "fox"
            | "frog"
            | "glow_squid"
            | "goat"
            | "horse"
            | "iron_golem"
            | "llama"
            | "mooshroom"
            | "mule"
            | "ocelot"
            | "panda"
            | "parrot"
            | "pig"
            | "polar_bear"
            | "pufferfish"
            | "rabbit"
            | "salmon"
            | "sheep"
            | "sniffer"
            | "snow_golem"
            | "squid"
            | "strider"
            | "tadpole"
            | "trader_llama"
            | "tropical_fish"
            | "turtle"
            | "villager"
            | "wandering_trader"
            | "wolf"
    )
}

/// Evaluates whether a mob kill is allowed to drop coins given config, origin flags, and
/// permission checks.
#[allow(clippy::too_many_arguments)]
pub fn should_mob_drop_coins(
    entity_key: &str,
    origin: MobOrigin,
    hostile_drop_cfg: bool,
    passive_drop_cfg: bool,
    spawner_drop_cfg: bool,
    prevent_splits_cfg: bool,
    mob_multiplier_override: Option<f64>,
    has_spawner_perm: bool,
    has_split_perm: bool,
    has_hostile_perm: bool,
    has_passive_perm: bool,
    has_disable_perm: bool,
) -> Option<f64> {
    if has_disable_perm {
        return None;
    }

    // Explicit multiplier of 0 always disables drops for this mob.
    if let Some(m) = mob_multiplier_override
        && m <= 0.0
    {
        return None;
    }

    // Spawner check (overridden by `mobcoins.drop.spawner_mobs`).
    if origin.spawner && !spawner_drop_cfg && !has_spawner_perm {
        return None;
    }

    // Slime/magma-cube split check (overridden by `mobcoins.drop.split_mobs`).
    if origin.split && prevent_splits_cfg && !has_split_perm {
        return None;
    }

    // Explicit positive mob-multiplier bypasses hostile/passive defaults (per Coins docs).
    if let Some(m) = mob_multiplier_override {
        return Some(m);
    }

    if is_hostile_mob(entity_key) {
        if hostile_drop_cfg || has_hostile_perm {
            return Some(1.0);
        }
        return None;
    }

    if is_passive_mob(entity_key) {
        if passive_drop_cfg || has_passive_perm {
            return Some(1.0);
        }
        return None;
    }

    None
}
