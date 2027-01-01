//! Trap safety & grief mitigation engine (implementation inspired by StealthGuard's `ITrapSafetyManager`)
//! plus anti-leak / trap-trigger guards for hidden players.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use dashmap::{DashMap, DashSet};
use soulshale_plugin::abi::{BlockPos, Uuid, Vec3, WorldHandle};

use crate::config::{TrapSafetyConfig, TrapSafetyData};
use crate::matrix::{StealthMatrix, normalize_name};

/// World-qualified integer block position used as key for tracked griefer hazards.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WorldBlockPos {
    /// Soulshale world handle index.
    pub world_index: u32,
    /// Soulshale world handle generation.
    pub world_generation: u32,
    /// Block X.
    pub x: i32,
    /// Block Y.
    pub y: i32,
    /// Block Z.
    pub z: i32,
}

impl WorldBlockPos {
    /// Constructs a key from a world handle and [`BlockPos`].
    #[inline]
    pub const fn new(world: WorldHandle, pos: BlockPos) -> Self {
        Self {
            world_index: world.index,
            world_generation: world.generation,
            x: pos.x,
            y: pos.y,
            z: pos.z,
        }
    }

    /// Returns whether this block belongs to `world`.
    #[inline]
    pub const fn in_world(self, world: WorldHandle) -> bool {
        self.world_index == world.index && self.world_generation == world.generation
    }

    /// Returns the block center as [`Vec3`].
    #[inline]
    pub fn center(self) -> Vec3 {
        Vec3 {
            x: f64::from(self.x) + 0.5,
            y: f64::from(self.y) + 0.5,
            z: f64::from(self.z) + 0.5,
        }
    }
}

/// Hazard categories matching StealthGuard's `ITrapSafetyManager$HazardType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HazardType {
    Tnt,
    RespawnAnchor,
    EndCrystal,
    Lava,
    PowderSnow,
    Fire,
    Dispenser,
    Tripwire,
}

impl HazardType {
    /// Classifies a Minecraft block/item key (e.g. `"minecraft:tnt"`) into a [`HazardType`].
    pub fn from_block_key(key: &str) -> Option<Self> {
        let name = key.strip_prefix("minecraft:").unwrap_or(key);
        match name {
            "tnt" => Some(Self::Tnt),
            "respawn_anchor" => Some(Self::RespawnAnchor),
            "end_crystal" => Some(Self::EndCrystal),
            "lava" | "lava_bucket" => Some(Self::Lava),
            "powder_snow" | "powder_snow_bucket" => Some(Self::PowderSnow),
            "fire" | "soul_fire" | "flint_and_steel" | "fire_charge" => Some(Self::Fire),
            "dispenser" => Some(Self::Dispenser),
            "tripwire" | "tripwire_hook" => Some(Self::Tripwire),
            _ => None,
        }
    }
}

/// Tracked hazard placement entry.
#[derive(Clone, Debug)]
pub struct HazardRecord {
    /// UUID of the griefer who placed the hazard.
    pub placer: Uuid,
    /// Classification of the hazard block/entity.
    pub kind: HazardType,
    /// Placement timestamp (for ghost cleanup TTL).
    pub recorded_at: Instant,
}

/// Lock-free trap safety & grief mitigation engine.
#[derive(Debug)]
pub struct TrapSafetyEngine {
    enabled: AtomicBool,
    no_block_damage: AtomicBool,
    no_player_damage: AtomicBool,
    protect_all: AtomicBool,
    suppress_hidden_triggers: AtomicBool,

    /// Case-preserving display names (`lower -> display`).
    display_names: DashMap<String, String>,
    /// Designated griefer roster (`lower_name`).
    griefers: DashSet<String>,
    /// Protected player roster (`lower_name`).
    protected: DashSet<String>,
    /// Active placed hazards by `(world, x, y, z)`.
    hazards: DashMap<WorldBlockPos, HazardRecord>,
}

impl Default for TrapSafetyEngine {
    fn default() -> Self {
        Self::from_config(&TrapSafetyConfig::default())
    }
}

impl TrapSafetyEngine {
    /// Builds a new engine configured from [`TrapSafetyConfig`].
    pub fn from_config(cfg: &TrapSafetyConfig) -> Self {
        Self {
            enabled: AtomicBool::new(cfg.enabled),
            no_block_damage: AtomicBool::new(cfg.no_block_damage),
            no_player_damage: AtomicBool::new(cfg.no_player_damage),
            protect_all: AtomicBool::new(cfg.protect_all),
            suppress_hidden_triggers: AtomicBool::new(cfg.suppress_hidden_triggers),
            display_names: DashMap::new(),
            griefers: DashSet::new(),
            protected: DashSet::new(),
            hazards: DashMap::new(),
        }
    }

    /// Applies updated config flags on reload.
    pub fn apply_config(&self, cfg: &TrapSafetyConfig) {
        self.enabled.store(cfg.enabled, Ordering::Relaxed);
        self.no_block_damage
            .store(cfg.no_block_damage, Ordering::Relaxed);
        self.no_player_damage
            .store(cfg.no_player_damage, Ordering::Relaxed);
        self.protect_all.store(cfg.protect_all, Ordering::Relaxed);
        self.suppress_hidden_triggers
            .store(cfg.suppress_hidden_triggers, Ordering::Relaxed);
    }

    /// Loads `griefers` and `protected` rosters from `data.yml`.
    pub fn load_data(&self, data: &TrapSafetyData) {
        self.griefers.clear();
        self.protected.clear();
        for g in &data.griefers {
            let norm = normalize_name(g);
            if !norm.is_empty() {
                self.display_names.insert(norm.clone(), g.trim().to_owned());
                self.griefers.insert(norm);
            }
        }
        for p in &data.protected {
            let norm = normalize_name(p);
            if !norm.is_empty() {
                self.display_names.insert(norm.clone(), p.trim().to_owned());
                self.protected.insert(norm);
            }
        }
    }

    /// Exports rosters back to [`TrapSafetyData`] for `data.yml` persistence.
    pub fn export_data(&self) -> TrapSafetyData {
        let mut griefers: Vec<String> = self
            .griefers
            .iter()
            .map(|e| self.display_name(e.key()))
            .collect();
        griefers.sort();
        griefers.dedup();

        let mut protected: Vec<String> = self
            .protected
            .iter()
            .map(|e| self.display_name(e.key()))
            .collect();
        protected.sort();
        protected.dedup();

        TrapSafetyData {
            griefers,
            protected,
        }
    }

    fn display_name(&self, norm: &str) -> String {
        self.display_names
            .get(norm)
            .map(|v| v.value().clone())
            .unwrap_or_else(|| norm.to_owned())
    }

    /// Master switch.
    #[inline]
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// Sets master switch.
    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
    }

    /// Whether explosion block damage near griefer hazards is cancelled.
    #[inline]
    pub fn no_block_damage(&self) -> bool {
        self.no_block_damage.load(Ordering::Relaxed)
    }

    /// Whether damage to protected players from griefer hazards/PvP is cancelled.
    #[inline]
    pub fn no_player_damage(&self) -> bool {
        self.no_player_damage.load(Ordering::Relaxed)
    }

    /// Whether all players are protected from griefers.
    #[inline]
    pub fn is_protect_all(&self) -> bool {
        self.protect_all.load(Ordering::Relaxed)
    }

    /// Sets `protect_all`.
    pub fn set_protect_all(&self, on: bool) {
        self.protect_all.store(on, Ordering::Relaxed);
    }

    /// Whether hidden players are prevented from tripping proximity traps/picking up items.
    #[inline]
    pub fn suppress_hidden_triggers(&self) -> bool {
        self.suppress_hidden_triggers.load(Ordering::Relaxed)
    }

    /// Checks whether `name` is in the griefer roster.
    pub fn is_griefer(&self, name: &str) -> bool {
        self.griefers.contains(&normalize_name(name))
    }

    /// Checks whether `name` is protected (either `protect-all` or in `protected` roster).
    pub fn is_protected(&self, name: &str) -> bool {
        if self.is_protect_all() {
            return true;
        }
        self.protected.contains(&normalize_name(name))
    }

    /// Adds a player to the griefer roster.
    pub fn add_griefer(&self, name: &str) -> bool {
        let norm = normalize_name(name);
        if norm.is_empty() {
            return false;
        }
        self.display_names
            .insert(norm.clone(), name.trim().to_owned());
        self.griefers.insert(norm)
    }

    /// Removes a player from the griefer roster.
    pub fn remove_griefer(&self, name: &str) -> bool {
        self.griefers.remove(&normalize_name(name)).is_some()
    }

    /// Adds a player to the protected roster.
    pub fn add_protected(&self, name: &str) -> bool {
        let norm = normalize_name(name);
        if norm.is_empty() {
            return false;
        }
        self.display_names
            .insert(norm.clone(), name.trim().to_owned());
        self.protected.insert(norm)
    }

    /// Removes a player from the protected roster.
    pub fn remove_protected(&self, name: &str) -> bool {
        self.protected.remove(&normalize_name(name)).is_some()
    }

    /// Records a hazard placed by a tracked griefer.
    pub fn record_hazard(&self, world: WorldHandle, pos: BlockPos, placer: Uuid, kind: HazardType) {
        self.hazards.insert(
            WorldBlockPos::new(world, pos),
            HazardRecord {
                placer,
                kind,
                recorded_at: Instant::now(),
            },
        );
    }

    /// Removes a tracked hazard when its block is broken.
    pub fn remove_hazard(&self, world: WorldHandle, pos: BlockPos) {
        self.hazards.remove(&WorldBlockPos::new(world, pos));
    }

    /// Returns `true` if any tracked hazard of `kinds` (empty slice = any kind) lies within
    /// `radius` blocks of `(world, origin)`.
    pub fn is_hazard_near(
        &self,
        world: WorldHandle,
        origin: Vec3,
        radius: f64,
        kinds: &[HazardType],
    ) -> bool {
        if !self.is_enabled() || radius <= 0.0 || self.hazards.is_empty() {
            return false;
        }
        let r_sq = radius * radius;
        for entry in &self.hazards {
            let pos = *entry.key();
            if !pos.in_world(world) {
                continue;
            }
            if !kinds.is_empty() && !kinds.contains(&entry.value().kind) {
                continue;
            }
            let c = pos.center();
            let dx = c.x - origin.x;
            let dy = c.y - origin.y;
            let dz = c.z - origin.z;
            if dx * dx + dy * dy + dz * dz <= r_sq {
                return true;
            }
        }
        false
    }

    /// Number of currently tracked hazards.
    pub fn hazard_count(&self) -> usize {
        self.hazards.len()
    }

    /// Removes stale ghost hazards older than `max_age`. Returns count removed.
    pub fn clean_stale_hazards(&self, max_age: Duration) -> usize {
        let now = Instant::now();
        let before = self.hazards.len();
        self.hazards
            .retain(|_, rec| now.saturating_duration_since(rec.recorded_at) <= max_age);
        before.saturating_sub(self.hazards.len())
    }

    /// Clears all tracked hazard records (keeps griefer & protected rosters intact).
    pub fn clear_hazards(&self) -> usize {
        let count = self.hazards.len();
        self.hazards.clear();
        count
    }

    /// Decides whether damage of `damage_type_key` to a protected victim at `(world, victim_pos)`
    /// (optionally dealt by `attacker_name`) should be cancelled.
    pub fn should_cancel_player_damage(
        &self,
        victim_name: &str,
        attacker_name: Option<&str>,
        damage_type_key: &str,
        world: WorldHandle,
        victim_pos: Vec3,
        cfg: &TrapSafetyConfig,
    ) -> bool {
        if !self.is_enabled() || !self.no_player_damage() || !self.is_protected(victim_name) {
            return false;
        }
        // Direct PvP from a griefer.
        if let Some(att) = attacker_name
            && self.is_griefer(att)
        {
            return true;
        }
        let dmg = damage_type_key
            .strip_prefix("minecraft:")
            .unwrap_or(damage_type_key);
        if dmg.contains("explosion") || dmg.contains("bad_respawn_point") {
            return self.is_hazard_near(
                world,
                victim_pos,
                cfg.radius.explosion_player,
                &[
                    HazardType::Tnt,
                    HazardType::RespawnAnchor,
                    HazardType::EndCrystal,
                ],
            );
        }
        if dmg.contains("lava") || dmg.contains("fire") || dmg.contains("hot_floor") {
            return self.is_hazard_near(
                world,
                victim_pos,
                cfg.radius.lava_damage,
                &[HazardType::Lava, HazardType::Fire, HazardType::Dispenser],
            );
        }
        if dmg.contains("fall")
            || dmg.contains("in_wall")
            || dmg.contains("cramming")
            || dmg.contains("freeze")
        {
            return self.is_hazard_near(
                world,
                victim_pos,
                cfg.radius.fall_suffocation,
                &[],
            );
        }
        false
    }

    /// Decides whether a hidden player's physical trigger (pressure plate, tripwire, item pickup)
    /// should be suppressed so stealth isn't leaked or traps aren't accidentally sprung.
    pub fn should_suppress_hidden_trigger(&self, matrix: &StealthMatrix, player: Uuid) -> bool {
        self.suppress_hidden_triggers() && matrix.is_enabled() && matrix.is_hidden_uuid(player)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uid(n: u64) -> Uuid {
        Uuid { hi: 2, lo: n }
    }

    #[test]
    fn griefer_hazard_mitigates_explosions_lava_and_pvp_for_protected_victim() {
        let cfg = TrapSafetyConfig::default();
        let engine = TrapSafetyEngine::from_config(&cfg);
        engine.add_griefer("+Betu_Sama");
        engine.add_protected("NTTQUIEEN");

        assert!(engine.is_griefer("+betu_sama"));
        assert!(engine.is_protected("nttquieen"));
        assert!(!engine.is_protected("RandomGuy"));

        let world = WorldHandle {
            index: 1,
            generation: 1,
        };
        engine.record_hazard(
            world,
            BlockPos { x: 10, y: 64, z: 10 },
            uid(2),
            HazardType::Tnt,
        );
        engine.record_hazard(
            world,
            BlockPos { x: 20, y: 64, z: 20 },
            uid(2),
            HazardType::Lava,
        );

        // Explosion damage within 6 blocks of TNT is cancelled for protected victim.
        assert!(engine.should_cancel_player_damage(
            "NTTQUIEEN",
            None,
            "minecraft:explosion",
            world,
            Vec3 {
                x: 12.0,
                y: 64.0,
                z: 10.0,
            },
            &cfg,
        ));
        // Unprotected victim is NOT shielded unless protect-all is on.
        assert!(!engine.should_cancel_player_damage(
            "RandomGuy",
            None,
            "minecraft:explosion",
            world,
            Vec3 {
                x: 12.0,
                y: 64.0,
                z: 10.0,
            },
            &cfg,
        ));
        // Lava damage near griefer lava cancelled.
        assert!(engine.should_cancel_player_damage(
            "NTTQUIEEN",
            None,
            "minecraft:lava",
            world,
            Vec3 {
                x: 21.0,
                y: 64.0,
                z: 20.0,
            },
            &cfg,
        ));
        // Direct PvP from griefer cancelled.
        assert!(engine.should_cancel_player_damage(
            "NTTQUIEEN",
            Some("+Betu_Sama"),
            "minecraft:player_attack",
            world,
            Vec3 {
                x: 100.0,
                y: 64.0,
                z: 100.0,
            },
            &cfg,
        ));
    }

    #[test]
    fn hidden_player_trigger_suppression_guard_works() {
        let matrix = StealthMatrix::new(true);
        let engine = TrapSafetyEngine::default();
        let ghost = uid(10);
        let viewer = uid(11);
        matrix.register_online_player(ghost, "Ghost", Some(1), false);
        matrix.register_online_player(viewer, "Viewer", Some(2), false);

        assert!(!engine.should_suppress_hidden_trigger(&matrix, ghost));
        matrix.hide_pair("Ghost", "Viewer");
        assert!(engine.should_suppress_hidden_trigger(&matrix, ghost));
        assert!(!engine.should_suppress_hidden_trigger(&matrix, viewer));
    }
}
