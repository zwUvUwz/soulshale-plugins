//! `fastleaf` — 1:1 native Rust Soulshale replacement for `RHLeafDecay-Paper-1.21_R3.jar`.
//!
//! Features:
//! - Direct `config.yml` compatibility with sibling `../RHLeafDecay/config.yml`
//!   (`settings.decay.mode`, `settings.decay.ticks.{break,check}`,
//!   `settings.features.{drops,particles,sounds}`, `settings.filters.{whitelist,blacklist}`).
//! - Triggers accelerated BFS decay checks when logs break (`BlockBreak`) or leaves decay
//!   (`LeavesDecay`).
//! - Strictly ignores persistent player-placed leaves (`persistent=true`).
//! - Executes in tick-budgeted `Owner::World` tasks keeping TPS at 20.0.
//! - Spawns vanilla sapling/propagule, stick, and apple drops plus optional particles/sounds.
//! - Exposes `/rhleafdecay` and `/fastleaf` (`reload`, `status`, `version`) with
//!   `rhleafdecay.admin` and `rhleafdecay.reload`.

pub mod commands;
pub mod config;
pub mod decay;
pub mod queue;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use abi_support::i18n::I18n;
use dashmap::DashMap;
use parking_lot::{Mutex, RwLock};
use soulshale_plugin::WorldMut;
use soulshale_plugin::abi::players::sound_source;
use soulshale_plugin::abi::{BlockPos, Vec3, WorldHandle};
use soulshale_plugin::prelude::*;

use crate::config::{FastLeafConfig, load_config, resolve_config_dir};
use crate::decay::{
    LeafBlockKind, MAX_LEAF_DISTANCE, classify_block, is_leaf_block, is_log_block,
    roll_vanilla_leaf_drops, should_decay_bfs,
};
use crate::queue::{DecayQueue, WorldKey};

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "fastleaf";

/// Radius (in blocks) around a decaying leaf to notify players of sound/particle effects.
const EFFECT_RADIUS: f64 = 24.0;

/// Shared thread-safe state for `fastleaf`.
#[derive(Debug)]
pub struct FastLeafState {
    config_dir: PathBuf,
    config: RwLock<FastLeafConfig>,
    queue: Mutex<DecayQueue>,
    check_active_worlds: DashMap<WorldKey, Arc<AtomicBool>>,
    break_active_worlds: DashMap<WorldKey, Arc<AtomicBool>>,
    decayed_total: AtomicU64,
    last_warning: RwLock<Option<String>>,
}

impl FastLeafState {
    /// Creates a new state loading `config.yml` from `data_dir` (or sibling `../RHLeafDecay`).
    pub fn new(data_dir: PathBuf) -> Self {
        let config_dir = resolve_config_dir(&data_dir);
        let (cfg, warning) = load_config(&config_dir);
        Self {
            config_dir,
            config: RwLock::new(cfg),
            queue: Mutex::new(DecayQueue::new()),
            check_active_worlds: DashMap::new(),
            break_active_worlds: DashMap::new(),
            decayed_total: AtomicU64::new(0),
            last_warning: RwLock::new(warning),
        }
    }

    /// Returns a cloned snapshot of the active configuration.
    pub fn config(&self) -> FastLeafConfig {
        self.config.read().clone()
    }

    /// Reloads `config.yml` from disk and returns any warning message.
    pub fn reload_config(&self) -> Option<String> {
        let (cfg, warning) = load_config(&self.config_dir);
        *self.config.write() = cfg;
        *self.last_warning.write() = warning.clone();
        warning
    }

    /// Returns `(pending_checks, pending_breaks)`.
    pub fn queue_lengths(&self) -> (usize, usize) {
        let q = self.queue.lock();
        (q.pending_checks_len(), q.pending_breaks_len())
    }

    /// Returns the total number of leaves decayed by `fastleaf` since load.
    pub fn decayed_total(&self) -> u64 {
        self.decayed_total.load(Ordering::Relaxed)
    }

    /// Enqueues the 6 cardinal neighbors of `pos` for BFS decay checks.
    pub fn trigger_around(&self, world: WorldHandle, pos: BlockPos) -> usize {
        self.queue.lock().enqueue_neighbors(world, pos)
    }

    /// Marks `world` as having an active check pump; returns `Some(flag)` if a new task should start.
    pub fn mark_check_active(&self, world: WorldHandle) -> Option<Arc<AtomicBool>> {
        let key = WorldKey::from_handle(world);
        if self.check_active_worlds.contains_key(&key) {
            return None;
        }
        let flag = Arc::new(AtomicBool::new(true));
        self.check_active_worlds.insert(key, Arc::clone(&flag));
        Some(flag)
    }

    /// Marks `world` as having an active break pump; returns `Some(flag)` if a new task should start.
    pub fn mark_break_active(&self, world: WorldHandle) -> Option<Arc<AtomicBool>> {
        let key = WorldKey::from_handle(world);
        if self.break_active_worlds.contains_key(&key) {
            return None;
        }
        let flag = Arc::new(AtomicBool::new(true));
        self.break_active_worlds.insert(key, Arc::clone(&flag));
        Some(flag)
    }

    /// Stops all active pumps and clears queued items.
    pub fn shutdown(&self) {
        for entry in self.check_active_worlds.iter() {
            entry.value().store(false, Ordering::Release);
        }
        for entry in self.break_active_worlds.iter() {
            entry.value().store(false, Ordering::Release);
        }
        self.check_active_worlds.clear();
        self.break_active_worlds.clear();
        self.queue.lock().clear();
    }
}

/// Main concurrent plugin handle for `fastleaf`.
#[derive(Debug)]
pub struct FastLeaf {
    /// Shared plugin state.
    pub state: Arc<FastLeafState>,
    /// Multi-language message catalog.
    pub i18n: Arc<I18n>,
}

impl FastLeaf {
    /// Returns a cloned snapshot of the active configuration.
    pub fn config(&self) -> FastLeafConfig {
        self.state.config()
    }

    /// Reloads `config.yml` and language files from disk.
    pub fn reload_config(&self) -> Option<String> {
        let warning = self.state.reload_config();
        let locale = self.state.config().locale;
        self.i18n.set_locale(&locale);
        self.i18n.reload();
        warning
    }

    /// Returns `(pending_checks, pending_breaks)`.
    pub fn queue_lengths(&self) -> (usize, usize) {
        self.state.queue_lengths()
    }

    /// Returns total leaves decayed since load.
    pub fn decayed_total(&self) -> u64 {
        self.state.decayed_total()
    }
}

impl ConcurrentPlugin for FastLeaf {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/fastleaf"));
        let state = Arc::new(FastLeafState::new(data_dir.clone()));
        let locale = state.config().locale;
        let i18n = Arc::new(I18n::load(
            &data_dir,
            &locale,
            &[("en", EN_YML), ("vi", VI_YML)],
        ));

        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        register_events(load)?;

        Ok(Self { state, i18n })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        commands::register_perm_meta();
        if let Some(warn) = self.state.last_warning.read().clone() {
            soulshale_plugin::warn!("{PLUGIN_ID}: {warn}");
        }
        let cfg = self.config();
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, mode={} [{}], break={}t, check={}t, drops={}, particles={}, sounds={}, whitelist={}, blacklist={})",
            env!("CARGO_PKG_VERSION"),
            self.state.config_dir.display(),
            cfg.mode.as_raw(),
            cfg.mode.as_str(),
            cfg.ticks.break_ticks,
            cfg.ticks.check_ticks,
            cfg.features.drops,
            cfg.features.particles,
            cfg.features.sounds,
            cfg.filters.whitelist.len(),
            cfg.filters.blacklist.len(),
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        self.state.shutdown();
        Ok(())
    }
}

fn world_name(world: WorldHandle) -> Option<String> {
    let mut name = None;
    let _ = World(world).info(|info| {
        // SAFETY: host lends `info.folder` for the duration of this closure.
        let folder = unsafe { abi_support::ffi::read_str(info.folder) }.unwrap_or("");
        // SAFETY: host lends `info.dimension` for the duration of this closure.
        let dim = unsafe { abi_support::ffi::read_str(info.dimension) }.unwrap_or("");
        let chosen = if !folder.is_empty() { folder } else { dim };
        if !chosen.is_empty() {
            name = Some(chosen.to_owned());
        }
    });
    name
}

fn world_allowed(cfg: &FastLeafConfig, world: WorldHandle) -> bool {
    match world_name(world) {
        Some(name) => cfg.allows_world(&name),
        None => cfg.filters.whitelist.is_empty(),
    }
}

fn block_key_name(state: soulshale_plugin::BlockState) -> Option<String> {
    state.kind().ok().and_then(|k| k.name().ok())
}

fn classify_world_block(wm: &WorldMut<'_>, pos: BlockPos) -> LeafBlockKind {
    let Ok(state) = wm.block(pos) else {
        return LeafBlockKind::Other;
    };
    let Some(key) = block_key_name(state) else {
        return LeafBlockKind::Other;
    };
    if is_log_block(&key) {
        return LeafBlockKind::Log;
    }
    if is_leaf_block(&key) {
        let persistent = state.property("persistent").ok().flatten();
        return classify_block(&key, persistent.as_deref());
    }
    LeafBlockKind::Other
}

fn register_events(load: &mut Load<FastLeaf, soulshale_plugin::Concurrent>) -> Result<()> {
    load.on::<event::BlockBreak>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, e| {
            if e.is_cancelled() {
                return Ok(());
            }
            let cfg = plugin.config();
            let world = e.world();
            if !world_allowed(&cfg, world) {
                return Ok(());
            }
            let Some(key) = block_key_name(soulshale_plugin::BlockState(e.state())) else {
                return Ok(());
            };
            if is_log_block(&key) || is_leaf_block(&key) {
                let added = plugin.state.trigger_around(world, e.pos());
                if added > 0 {
                    ensure_check_pump(&plugin.state, world);
                }
            }
            Ok(())
        })?;

    load.on::<event::LeavesDecay>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, e| {
            let cfg = plugin.config();
            let world = e.world();
            if !world_allowed(&cfg, world) {
                return Ok(());
            }
            let added = plugin.state.trigger_around(world, e.pos());
            if added > 0 {
                ensure_check_pump(&plugin.state, world);
            }
            Ok(())
        })?;

    Ok(())
}

fn ensure_check_pump(state: &Arc<FastLeafState>, world: WorldHandle) {
    let Some(flag) = state.mark_check_active(world) else {
        return;
    };
    schedule_check_step(state, world, flag);
}

fn schedule_check_step(
    state: &Arc<FastLeafState>,
    world: WorldHandle,
    active_flag: Arc<AtomicBool>,
) {
    let check_delay = state.config().ticks.check_ticks.max(1);
    let state_cl = Arc::clone(state);
    let _ = scheduler::run_on(Owner::World(world), check_delay, move |ctx| {
        if !active_flag.load(Ordering::Acquire) {
            return Ok(());
        }

        let cfg = state_cl.config();
        let candidates = state_cl
            .queue
            .lock()
            .pop_checks_for_world(world, cfg.max_checks_per_step());

        let mut queued_breaks = 0usize;
        if !candidates.is_empty() && world_allowed(&cfg, world) {
            let wm = ctx.world(world);
            for pos in candidates {
                if !wm
                    .is_chunk_loaded(pos.x.div_euclid(16), pos.z.div_euclid(16))
                    .unwrap_or(false)
                {
                    continue;
                }
                if should_decay_bfs(pos, MAX_LEAF_DISTANCE, |p| classify_world_block(&wm, p))
                    && state_cl.queue.lock().enqueue_break(world, pos)
                {
                    queued_breaks = queued_breaks.saturating_add(1);
                }
            }
        }

        if queued_breaks > 0 {
            ensure_break_pump(&state_cl, world);
        }

        let has_more_checks = state_cl.queue.lock().has_checks_for_world(world);
        if has_more_checks && active_flag.load(Ordering::Acquire) {
            schedule_check_step(&state_cl, world, active_flag);
        } else {
            state_cl
                .check_active_worlds
                .remove(&WorldKey::from_handle(world));
        }
        Ok(())
    });
}

fn ensure_break_pump(state: &Arc<FastLeafState>, world: WorldHandle) {
    let Some(flag) = state.mark_break_active(world) else {
        return;
    };
    schedule_break_step(state, world, flag);
}

fn schedule_break_step(
    state: &Arc<FastLeafState>,
    world: WorldHandle,
    active_flag: Arc<AtomicBool>,
) {
    let break_delay = state.config().ticks.break_ticks.max(1);
    let state_cl = Arc::clone(state);
    let _ = scheduler::run_on(Owner::World(world), break_delay, move |ctx| {
        if !active_flag.load(Ordering::Acquire) {
            return Ok(());
        }

        let cfg = state_cl.config();
        let targets = state_cl
            .queue
            .lock()
            .pop_breaks_for_world(world, cfg.max_breaks_per_step());

        if !targets.is_empty() && world_allowed(&cfg, world) {
            let wm = ctx.world(world);
            let air = soulshale_plugin::BlockState::parse("minecraft:air").ok();
            let mut rng = rand::rng();

            for pos in targets {
                if !wm
                    .is_chunk_loaded(pos.x.div_euclid(16), pos.z.div_euclid(16))
                    .unwrap_or(false)
                {
                    continue;
                }
                let Ok(current) = wm.block(pos) else {
                    continue;
                };
                let Some(key) = block_key_name(current) else {
                    continue;
                };
                let persistent = current.property("persistent").ok().flatten();
                if classify_block(&key, persistent.as_deref()) != LeafBlockKind::DecayableLeaf {
                    continue;
                }
                // Re-verify right before removing so newly placed logs prevent decay.
                if !should_decay_bfs(pos, MAX_LEAF_DISTANCE, |p| classify_world_block(&wm, p)) {
                    continue;
                }

                if let Some(air_state) = air
                    && wm.set_block(pos, air_state).is_ok()
                {
                    state_cl.decayed_total.fetch_add(1, Ordering::Relaxed);
                    if cfg.features.drops {
                        spawn_leaf_drops(&wm, pos, &key, &mut rng);
                    }
                    if cfg.features.particles || cfg.features.sounds {
                        play_decay_effects(&wm, &cfg, pos);
                    }
                    let added = state_cl.trigger_around(world, pos);
                    if added > 0 {
                        ensure_check_pump(&state_cl, world);
                    }
                }
            }
        }

        let has_more_breaks = state_cl.queue.lock().has_breaks_for_world(world);
        if has_more_breaks && active_flag.load(Ordering::Acquire) {
            schedule_break_step(&state_cl, world, active_flag);
        } else {
            state_cl
                .break_active_worlds
                .remove(&WorldKey::from_handle(world));
        }
        Ok(())
    });
}

fn spawn_leaf_drops(
    wm: &WorldMut<'_>,
    pos: BlockPos,
    leaf_key: &str,
    rng: &mut impl rand::Rng,
) {
    let Ok(item_entity_key) = Key::of("minecraft:item") else {
        return;
    };
    let center = Vec3 {
        x: f64::from(pos.x) + 0.5,
        y: f64::from(pos.y) + 0.5,
        z: f64::from(pos.z) + 0.5,
    };

    for drop in roll_vanilla_leaf_drops(leaf_key, rng) {
        let snbt = format!(
            "{{Item:{{id:\"{}\",count:{}}},PickupDelay:10s}}",
            drop.item_id, drop.count
        );
        let _ = wm.spawn(item_entity_key, center, 0.0, 0.0, &snbt);
    }
}

fn play_decay_effects(wm: &WorldMut<'_>, cfg: &FastLeafConfig, pos: BlockPos) {
    let center = Vec3 {
        x: f64::from(pos.x) + 0.5,
        y: f64::from(pos.y) + 0.5,
        z: f64::from(pos.z) + 0.5,
    };
    let Ok(player_key) = Key::of("minecraft:player") else {
        return;
    };
    let Ok(players) = wm.entities_near(center, EFFECT_RADIUS, player_key) else {
        return;
    };

    for uuid in players {
        let player = Player::new(uuid);
        if cfg.features.sounds {
            let _ = player.sound(
                "minecraft:block.grass.break",
                sound_source::BLOCK,
                center,
                0.5,
                1.0,
            );
        }
        if cfg.features.particles {
            let _ = player.particles(
                "minecraft:happy_villager",
                center,
                Vec3 {
                    x: 0.25,
                    y: 0.25,
                    z: 0.25,
                },
                0.02,
                3,
            );
        }
    }
}

soulshale_plugin::export_plugin!(concurrent FastLeaf);

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::Path;

    use rand::SeedableRng;
    use rand::rngs::StdRng;

    use super::*;
    use crate::config::{DecayMode, load_config_from_file, parse_config_yaml};

    #[test]
    fn parses_real_lab_rhleafdecay_config() {
        let path = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\RHLeafDecay\config.yml");
        let cfg = load_config_from_file(path).expect("lab RHLeafDecay config.yml must parse");
        assert_eq!(cfg.mode, DecayMode::Cluster);
        assert_eq!(cfg.mode.as_raw(), 1);
        assert_eq!(cfg.ticks.break_ticks, 8);
        assert_eq!(cfg.ticks.check_ticks, 4);
        assert!(cfg.features.drops);
        assert!(cfg.features.particles);
        assert!(cfg.features.sounds);
        assert!(cfg.filters.whitelist.is_empty());
        assert_eq!(
            cfg.filters.blacklist,
            vec!["Excluded_World", "ThisWorldWillBeIgnored"]
        );
        assert!(cfg.allows_world("world"));
        assert!(!cfg.allows_world("Excluded_World"));
        assert!(!cfg.allows_world("excluded_world"));
        assert!(!cfg.allows_world("ThisWorldWillBeIgnored"));
        assert!(cfg.break_tick_warning().is_none());
    }

    #[test]
    fn parses_single_mode_and_whitelist_filters() {
        let yaml = r#"
settings:
  decay:
    mode: 2
    ticks:
      break: 3
      check: 2
  features:
    drops: false
    particles: false
    sounds: true
  filters:
    whitelist:
      - "survival"
    blacklist:
      - "creative"
"#;
        let cfg = parse_config_yaml(yaml).expect("yaml should parse");
        assert_eq!(cfg.mode, DecayMode::Single);
        assert_eq!(cfg.max_breaks_per_step(), 1);
        assert_eq!(cfg.ticks.break_ticks, 3);
        assert_eq!(cfg.ticks.check_ticks, 2);
        assert!(!cfg.features.drops);
        assert!(!cfg.features.particles);
        assert!(cfg.features.sounds);
        assert!(cfg.allows_world("survival"));
        assert!(cfg.allows_world("SURVIVAL"));
        assert!(!cfg.allows_world("world"));
        assert!(!cfg.allows_world("creative"));
        assert!(cfg.break_tick_warning().is_some());
    }

    #[test]
    fn persistent_leaves_are_never_decayed() {
        assert_eq!(
            classify_block("minecraft:oak_leaves", Some("true")),
            LeafBlockKind::PersistentLeaf
        );
        assert_eq!(
            classify_block("minecraft:oak_leaves", Some("false")),
            LeafBlockKind::DecayableLeaf
        );
        assert_eq!(
            classify_block("minecraft:oak_leaves", None),
            LeafBlockKind::DecayableLeaf
        );
        assert_eq!(
            classify_block("minecraft:oak_log", None),
            LeafBlockKind::Log
        );

        let start = BlockPos { x: 0, y: 64, z: 0 };
        let should_decay = should_decay_bfs(start, MAX_LEAF_DISTANCE, |p| {
            if (p.x, p.y, p.z) == (0, 64, 0) {
                LeafBlockKind::PersistentLeaf
            } else {
                LeafBlockKind::Other
            }
        });
        assert!(!should_decay);
    }

    #[test]
    fn bfs_distinguishes_supported_and_unsupported_leaves() {
        let mut world: HashMap<(i32, i32, i32), LeafBlockKind> = HashMap::new();
        // Chain of 6 decayable leaves connected to a log at x=6.
        for x in 0..6 {
            world.insert((x, 64, 0), LeafBlockKind::DecayableLeaf);
        }
        world.insert((6, 64, 0), LeafBlockKind::Log);

        let origin = BlockPos { x: 0, y: 64, z: 0 };
        assert!(!should_decay_bfs(origin, MAX_LEAF_DISTANCE, |p| {
            world
                .get(&(p.x, p.y, p.z))
                .copied()
                .unwrap_or(LeafBlockKind::Other)
        }));

        // Remove the log: leaves should now decay.
        world.remove(&(6, 64, 0));
        assert!(should_decay_bfs(origin, MAX_LEAF_DISTANCE, |p| {
            world
                .get(&(p.x, p.y, p.z))
                .copied()
                .unwrap_or(LeafBlockKind::Other)
        }));

        // Log at distance 8 (beyond MAX_LEAF_DISTANCE = 7): should decay.
        world.insert((6, 64, 0), LeafBlockKind::DecayableLeaf);
        world.insert((7, 64, 0), LeafBlockKind::DecayableLeaf);
        world.insert((8, 64, 0), LeafBlockKind::Log);
        assert!(should_decay_bfs(origin, MAX_LEAF_DISTANCE, |p| {
            world
                .get(&(p.x, p.y, p.z))
                .copied()
                .unwrap_or(LeafBlockKind::Other)
        }));
    }

    #[test]
    fn vanilla_drops_produce_expected_items_over_many_rolls() {
        let mut rng = StdRng::seed_from_u64(42);
        let mut saw_sapling = false;
        let mut saw_stick = false;
        let mut saw_apple = false;

        for _ in 0..5000 {
            for drop in roll_vanilla_leaf_drops("minecraft:oak_leaves", &mut rng) {
                match drop.item_id {
                    "minecraft:oak_sapling" => saw_sapling = true,
                    "minecraft:stick" => saw_stick = true,
                    "minecraft:apple" => saw_apple = true,
                    other => panic!("unexpected drop {other}"),
                }
            }
        }

        assert!(saw_sapling);
        assert!(saw_stick);
        assert!(saw_apple);
    }

    #[test]
    fn decay_queue_deduplicates_and_respects_budget() {
        let mut q = DecayQueue::new();
        let w = WorldHandle {
            index: 1,
            generation: 0,
        };
        let p = BlockPos { x: 10, y: 70, z: 10 };

        assert_eq!(q.enqueue_neighbors(w, p), 6);
        assert_eq!(q.enqueue_neighbors(w, p), 0);
        assert_eq!(q.pending_checks_len(), 6);

        let batch = q.pop_checks_for_world(w, 2);
        assert_eq!(batch.len(), 2);
        assert_eq!(q.pending_checks_len(), 4);

        assert!(q.enqueue_break(w, p));
        assert!(!q.enqueue_break(w, p));
        assert_eq!(q.pop_breaks_for_world(w, 1).len(), 1);
        assert_eq!(q.pending_breaks_len(), 0);
    }
}
