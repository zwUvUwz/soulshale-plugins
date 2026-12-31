//! `blastheal` — 1:1 native Rust Soulshale replacement for `CreeperGuard-1.6.jar`.
//!
//! Features:
//! - Direct `config.yml` compatibility with sibling `../CreeperGuard/config.yml`
//!   (`creeperguard-enabled`, `metrics`) plus optional per-source and regeneration settings.
//! - Intercepts `EntityExplode` events for configurable sources (creeper, TNT, wither, ghast).
//! - Schedules bottom-up (ascending Y) block regeneration via `Owner::World` tasks with optional
//!   restore sound and particle effects.
//! - Flushes all pending blocks cleanly on plugin disable so no blast holes remain.
//! - Exposes `/creeperguard <reload|status|version>` and `creeperguard.admin` / `creeperguard.reload`.

pub mod commands;
pub mod config;
pub mod regen;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use abi_support::i18n::I18n;
use dashmap::DashMap;
use parking_lot::RwLock;
use soulshale_plugin::abi::players::sound_source;
use soulshale_plugin::abi::{BlockPos, BlockState, Vec3, WorldHandle};
use soulshale_plugin::prelude::*;
use soulshale_plugin::WorldMut;

use crate::config::{BlastHealConfig, ExplosionSource, load_config, resolve_config_dir};
use crate::regen::{PendingBlock, RegenQueue, WorldKey};

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "blastheal";

/// Shared thread-safe state for `blastheal`.
#[derive(Debug)]
pub struct BlastHealState {
    config_dir: PathBuf,
    config: RwLock<BlastHealConfig>,
    queue: parking_lot::Mutex<RegenQueue>,
    active_worlds: DashMap<WorldKey, Arc<AtomicBool>>,
    tick_counter: AtomicU64,
    restored_total: AtomicU64,
    explosions_healed: AtomicU64,
    last_warning: RwLock<Option<String>>,
}

impl BlastHealState {
    /// Creates a new state loading `config.yml` from `config_dir` (or sibling `../CreeperGuard`).
    pub fn new(data_dir: PathBuf) -> Self {
        let config_dir = resolve_config_dir(&data_dir);
        let (cfg, warning) = load_config(&config_dir);
        Self {
            config_dir,
            config: RwLock::new(cfg),
            queue: parking_lot::Mutex::new(RegenQueue::new()),
            active_worlds: DashMap::new(),
            tick_counter: AtomicU64::new(0),
            restored_total: AtomicU64::new(0),
            explosions_healed: AtomicU64::new(0),
            last_warning: RwLock::new(warning),
        }
    }

    /// Returns a snapshot of the active configuration.
    pub fn config(&self) -> BlastHealConfig {
        self.config.read().clone()
    }

    /// Updates the master `creeperguard-enabled` switch live at runtime.
    pub fn set_enabled(&self, enabled: bool) {
        self.config.write().creeperguard_enabled = enabled;
    }

    /// Toggles the master `creeperguard-enabled` switch and returns the new value.
    pub fn toggle_enabled(&self) -> bool {
        let mut cfg = self.config.write();
        cfg.creeperguard_enabled = !cfg.creeperguard_enabled;
        cfg.creeperguard_enabled
    }

    /// Reloads `config.yml` from disk and returns any warning message.
    pub fn reload_config(&self) -> Option<String> {
        let (cfg, warning) = load_config(&self.config_dir);
        *self.config.write() = cfg;
        *self.last_warning.write() = warning.clone();
        warning
    }

    /// Returns the number of blocks waiting to be restored.
    pub fn pending_count(&self) -> usize {
        self.queue.lock().len()
    }

    /// Returns the total number of blocks restored since load.
    pub fn restored_total(&self) -> u64 {
        self.restored_total.load(Ordering::Relaxed)
    }

    /// Returns the total number of explosions queued for regeneration.
    pub fn explosions_healed(&self) -> u64 {
        self.explosions_healed.load(Ordering::Relaxed)
    }

    /// Enqueues captured explosion blocks and returns the current tick value used.
    pub fn queue_explosion(
        &self,
        world: WorldHandle,
        blocks: Vec<(BlockPos, BlockState)>,
    ) -> usize {
        if blocks.is_empty() {
            return 0;
        }
        let cfg = self.config();
        let now = self.tick_counter.load(Ordering::Relaxed);
        let count = blocks.len();
        self.queue.lock().enqueue_explosion(
            world,
            blocks,
            now,
            cfg.regen_delay_ticks,
            cfg.regen_period_ticks,
            cfg.blocks_per_tick,
        );
        self.explosions_healed.fetch_add(1, Ordering::Relaxed);
        count
    }

    /// Pops ready blocks for a single tick and advances the internal tick counter.
    pub fn step_world(&self, world: WorldHandle) -> Vec<PendingBlock> {
        let cfg = self.config();
        let now = self.tick_counter.fetch_add(1, Ordering::Relaxed).saturating_add(1);
        let mut queue = self.queue.lock();
        let ready = queue.pop_ready(now, cfg.blocks_per_tick.max(1));
        let key = WorldKey::from_handle(world);
        if ready.is_empty()
            && !queue.worlds().contains(&key)
            && let Some((_, flag)) = self.active_worlds.remove(&key)
        {
            flag.store(false, Ordering::Release);
        }
        ready
    }

    /// Drains all queued blocks for `world`.
    pub fn drain_world(&self, world: WorldHandle) -> Vec<PendingBlock> {
        self.queue.lock().drain_world(world)
    }

    /// Drains all queued blocks across all worlds.
    pub fn drain_all(&self) -> Vec<PendingBlock> {
        self.queue.lock().drain_all()
    }

    /// Marks `world` as having an active regeneration pump; returns `true` if a new task should start.
    pub fn mark_world_active(&self, world: WorldHandle) -> Option<Arc<AtomicBool>> {
        let key = WorldKey::from_handle(world);
        if self.active_worlds.contains_key(&key) {
            return None;
        }
        let flag = Arc::new(AtomicBool::new(true));
        self.active_worlds.insert(key, Arc::clone(&flag));
        Some(flag)
    }
}

/// Main concurrent plugin handle for `blastheal`.
#[derive(Debug)]
pub struct BlastHeal {
    /// Shared plugin state.
    pub state: Arc<BlastHealState>,
    /// Multi-language message catalog.
    pub i18n: Arc<I18n>,
}

impl BlastHeal {
    /// Returns a cloned snapshot of the current config.
    pub fn config(&self) -> BlastHealConfig {
        self.state.config()
    }

    /// Sets `creeperguard-enabled` live at runtime.
    pub fn set_enabled(&self, enabled: bool) {
        self.state.set_enabled(enabled);
    }

    /// Toggles `creeperguard-enabled` live at runtime and returns the new state.
    pub fn toggle_enabled(&self) -> bool {
        self.state.toggle_enabled()
    }

    /// Reloads `config.yml` and language files from disk.
    pub fn reload_config(&self) -> Option<String> {
        let warning = self.state.reload_config();
        let locale = self.state.config().locale;
        self.i18n.set_locale(&locale);
        self.i18n.reload();
        warning
    }

    /// Returns the number of queued blocks awaiting restoration.
    pub fn pending_count(&self) -> usize {
        self.state.pending_count()
    }

    /// Returns the total blocks restored so far.
    pub fn restored_total(&self) -> u64 {
        self.state.restored_total()
    }

    /// Returns the total explosions handled so far.
    pub fn explosions_healed(&self) -> u64 {
        self.state.explosions_healed()
    }
}

impl ConcurrentPlugin for BlastHeal {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/blastheal"));
        let state = Arc::new(BlastHealState::new(data_dir.clone()));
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
            "{PLUGIN_ID} v{} enabled (dir={}, enabled={}, creeper={}, tnt={}, wither={}, ghast={})",
            env!("CARGO_PKG_VERSION"),
            self.state.config_dir.display(),
            cfg.creeperguard_enabled,
            cfg.creeper_enabled,
            cfg.tnt_enabled,
            cfg.wither_enabled,
            cfg.ghast_enabled,
        );
        Ok(())
    }

    fn disable(&self, ctx: &Ctx<'_>) -> Result<()> {
        // Flush all remaining blocks synchronously per world first so no blast holes are left
        // behind on shutdown/reload (falls back to run_on if direct world write fails).
        let pending = self.state.drain_all();
        if !pending.is_empty() {
            let mut by_world: std::collections::HashMap<WorldKey, Vec<PendingBlock>> =
                std::collections::HashMap::new();
            for block in pending {
                by_world
                    .entry(WorldKey::from_handle(block.world))
                    .or_default()
                    .push(block);
            }
            for (world_key, blocks) in by_world {
                let world = world_key.to_handle();
                let wm = ctx.world(world);
                let mut deferred = Vec::new();
                for block in blocks {
                    if wm
                        .set_block_quietly(block.pos, soulshale_plugin::BlockState(block.state))
                        .is_ok()
                    {
                        self.state.restored_total.fetch_add(1, Ordering::Relaxed);
                    } else {
                        deferred.push(block);
                    }
                }
                if !deferred.is_empty() {
                    let state = Arc::clone(&self.state);
                    let _ = scheduler::run_on(Owner::World(world), 0, move |tctx| {
                        let wm = tctx.world(world);
                        for block in deferred {
                            if wm
                                .set_block_quietly(
                                    block.pos,
                                    soulshale_plugin::BlockState(block.state),
                                )
                                .is_ok()
                            {
                                state.restored_total.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                        Ok(())
                    });
                }
            }
        }
        for entry in self.state.active_worlds.iter() {
            entry.value().store(false, Ordering::Release);
        }
        self.state.active_worlds.clear();
        Ok(())
    }
}

/// Returns `true` if `block_key` represents a block-entity/container whose NBT contents would be
/// permanently destroyed if replaced with air and restored solely from a numeric `BlockState`.
pub fn is_block_entity_or_protected(block_key: &str) -> bool {
    let bare = block_key
        .strip_prefix("minecraft:")
        .unwrap_or(block_key)
        .to_ascii_lowercase();
    matches!(
        bare.as_str(),
        "chest"
            | "trapped_chest"
            | "ender_chest"
            | "barrel"
            | "furnace"
            | "blast_furnace"
            | "smoker"
            | "hopper"
            | "dispenser"
            | "dropper"
            | "brewing_stand"
            | "lectern"
            | "chiseled_bookshelf"
            | "bookshelf"
            | "jukebox"
            | "beehive"
            | "bee_nest"
            | "spawner"
            | "trial_spawner"
            | "vault"
            | "decorated_pot"
            | "crafter"
            | "beacon"
            | "enchanting_table"
            | "command_block"
            | "repeating_command_block"
            | "chain_command_block"
            | "structure_block"
            | "jigsaw"
            | "camp_fire"
            | "campfire"
            | "soul_campfire"
            | "suspicious_sand"
            | "suspicious_gravel"
    ) || bare.ends_with("_shulker_box")
        || bare.ends_with("_sign")
        || bare.ends_with("_banner")
        || bare.ends_with("_bed")
        || bare.ends_with("_head")
        || bare.ends_with("_skull")
        || bare.ends_with("_shelf")
        || bare == "shulker_box"
}

fn register_events(load: &mut Load<BlastHeal, soulshale_plugin::Concurrent>) -> Result<()> {
    load.on::<event::EntityExplode>()
        .priority(Priority::NORMAL)
        .handle(|plugin, ctx, e| {
            let cfg = plugin.config();
            if !cfg.creeperguard_enabled {
                return Ok(());
            }

            let source_uuid = e.source();
            if source_uuid.to_u128() == 0 {
                return Ok(());
            }

            let entity_key = match ctx.entity(source_uuid).kind().and_then(Key::name) {
                Ok(name) => name,
                Err(_) => return Ok(()),
            };
            let source = ExplosionSource::from_entity_key(&entity_key);
            if !cfg.should_heal(source) {
                return Ok(());
            }

            let world = e.world();
            let wm = ctx.world(world);
        let blocks = e.blocks().to_vec();
        let mut captured = Vec::new();
        for (idx, &pos) in blocks.iter().enumerate() {
            let Ok(state) = wm.block(pos) else {
                continue;
            };
            let key_name = state
                .kind()
                .ok()
                .and_then(|k| k.name().ok())
                .unwrap_or_default();
            if let Some(d) = e.destroy().get_mut(idx) {
                *d = 0;
            }
            if is_block_entity_or_protected(&key_name) {
                // Protect containers & block-entities completely: cancel their destruction so
                // neither items nor NBT are lost or duped.
                continue;
            }
            captured.push((pos, state.0));
        }

            if captured.is_empty() {
                return Ok(());
            }

            // Remove the non-container blocks right now without dropping items so the explosion
            // still looks real, then let the bottom-up regeneration queue rebuild them tick-by-tick.
            if let Ok(air) = soulshale_plugin::BlockState::parse("minecraft:air") {
                for &(pos, _) in &captured {
                    let _ = wm.set_block_quietly(pos, air);
                }
            }

            let count = plugin.state.queue_explosion(world, captured);
            if count > 0 {
                ensure_regen_task(&plugin.state, world);
            }

            Ok(())
        })?;
    Ok(())
}

fn ensure_regen_task(state: &Arc<BlastHealState>, world: WorldHandle) {
    let Some(active_flag) = state.mark_world_active(world) else {
        return;
    };

    let cfg = state.config();
    let period = cfg.regen_period_ticks.max(1);
    let state_cl = Arc::clone(state);

    let _ = scheduler::run_on(Owner::World(world), period, move |ctx| {
        if !active_flag.load(Ordering::Acquire) {
            return Ok(());
        }

        let ready = state_cl.step_world(world);
        if !ready.is_empty() {
            let wm = ctx.world(world);
            let cfg = state_cl.config();
            for block in ready {
                if wm
                    .set_block(block.pos, soulshale_plugin::BlockState(block.state))
                    .is_ok()
                {
                    state_cl.restored_total.fetch_add(1, Ordering::Relaxed);
                    play_restore_effects(&wm, &cfg, block.pos);
                }
            }
        }

        let key = WorldKey::from_handle(world);
        if state_cl.queue.lock().worlds().contains(&key) && active_flag.load(Ordering::Acquire) {
            schedule_next_tick(&state_cl, world, active_flag);
        } else {
            state_cl.active_worlds.remove(&key);
        }
        Ok(())
    });
}

fn schedule_next_tick(
    state: &Arc<BlastHealState>,
    world: WorldHandle,
    active_flag: Arc<AtomicBool>,
) {
    let period = state.config().regen_period_ticks.max(1);
    let state_cl = Arc::clone(state);
    let _ = scheduler::run_on(Owner::World(world), period, move |ctx| {
        if !active_flag.load(Ordering::Acquire) {
            return Ok(());
        }

        let ready = state_cl.step_world(world);
        if !ready.is_empty() {
            let wm = ctx.world(world);
            let cfg = state_cl.config();
            for block in ready {
                if wm
                    .set_block(block.pos, soulshale_plugin::BlockState(block.state))
                    .is_ok()
                {
                    state_cl.restored_total.fetch_add(1, Ordering::Relaxed);
                    play_restore_effects(&wm, &cfg, block.pos);
                }
            }
        }

        let key = WorldKey::from_handle(world);
        if state_cl.queue.lock().worlds().contains(&key) && active_flag.load(Ordering::Acquire) {
            schedule_next_tick(&state_cl, world, active_flag);
        } else {
            state_cl.active_worlds.remove(&key);
        }
        Ok(())
    });
}

fn play_restore_effects(wm: &WorldMut<'_>, cfg: &BlastHealConfig, pos: BlockPos) {
    if cfg.effect_radius <= 0.0
        || (cfg.restore_sound.is_empty() && cfg.restore_particle.is_empty())
    {
        return;
    }

    let center = Vec3 {
        x: f64::from(pos.x) + 0.5,
        y: f64::from(pos.y) + 0.5,
        z: f64::from(pos.z) + 0.5,
    };

    let Ok(player_key) = Key::of("minecraft:player") else {
        return;
    };
    let Ok(players) = wm.entities_near(center, cfg.effect_radius, player_key) else {
        return;
    };

    for uuid in players {
        let player = Player::new(uuid);
        if !cfg.restore_sound.is_empty() {
            let _ = player.sound(
                &cfg.restore_sound,
                sound_source::BLOCK,
                center,
                cfg.sound_volume,
                cfg.sound_pitch,
            );
        }
        if !cfg.restore_particle.is_empty() {
            let _ = player.particles(
                &cfg.restore_particle,
                center,
                Vec3 {
                    x: 0.25,
                    y: 0.25,
                    z: 0.25,
                },
                0.02,
                4,
            );
        }
    }
}

soulshale_plugin::export_plugin!(concurrent BlastHeal);

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::config::{ExplosionSource, load_config_from_file, parse_config_yaml};

    #[test]
    fn parses_real_lab_creeperguard_config() {
        let path = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\CreeperGuard\config.yml");
        let cfg = load_config_from_file(path).expect("lab CreeperGuard config.yml must parse");
        assert!(cfg.creeperguard_enabled);
        assert!(cfg.metrics);
        assert!(cfg.creeper_enabled);
        assert!(!cfg.tnt_enabled);
        assert!(!cfg.wither_enabled);
        assert!(!cfg.ghast_enabled);
    }

    #[test]
    fn parses_extended_config_and_source_toggles() {
        let yaml = r#"
creeperguard-enabled: true
metrics: false
creeper-enabled: true
tnt-enabled: true
wither-enabled: false
ghast-enabled: true
regen-delay-ticks: 40
regen-period-ticks: 3
blocks-per-tick: 2
restore-sound: "minecraft:block.amethyst_block.place"
restore-particle: "minecraft:cloud"
"#;
        let cfg = parse_config_yaml(yaml).expect("extended yaml should parse");
        assert!(cfg.creeperguard_enabled);
        assert!(!cfg.metrics);
        assert!(cfg.should_heal(ExplosionSource::Creeper));
        assert!(cfg.should_heal(ExplosionSource::Tnt));
        assert!(!cfg.should_heal(ExplosionSource::Wither));
        assert!(cfg.should_heal(ExplosionSource::Ghast));
        assert!(!cfg.should_heal(ExplosionSource::Other));
        assert_eq!(cfg.regen_delay_ticks, 40);
        assert_eq!(cfg.regen_period_ticks, 3);
        assert_eq!(cfg.blocks_per_tick, 2);
        assert_eq!(cfg.restore_sound, "minecraft:block.amethyst_block.place");
        assert_eq!(cfg.restore_particle, "minecraft:cloud");
    }

    #[test]
    fn master_toggle_disables_all_sources() {
        let yaml = r#"
creeperguard-enabled: false
creeper-enabled: true
tnt-enabled: true
wither-enabled: true
ghast-enabled: true
"#;
        let cfg = parse_config_yaml(yaml).expect("yaml should parse");
        assert!(!cfg.should_heal(ExplosionSource::Creeper));
        assert!(!cfg.should_heal(ExplosionSource::Tnt));
        assert!(!cfg.should_heal(ExplosionSource::Wither));
        assert!(!cfg.should_heal(ExplosionSource::Ghast));
    }

    #[test]
    fn source_key_mapping_matches_vanilla_ids() {
        assert_eq!(
            ExplosionSource::from_entity_key("minecraft:creeper"),
            ExplosionSource::Creeper
        );
        assert_eq!(
            ExplosionSource::from_entity_key("minecraft:tnt"),
            ExplosionSource::Tnt
        );
        assert_eq!(
            ExplosionSource::from_entity_key("tnt_minecart"),
            ExplosionSource::Tnt
        );
        assert_eq!(
            ExplosionSource::from_entity_key("minecraft:wither"),
            ExplosionSource::Wither
        );
        assert_eq!(
            ExplosionSource::from_entity_key("minecraft:wither_skull"),
            ExplosionSource::Wither
        );
        assert_eq!(
            ExplosionSource::from_entity_key("minecraft:fireball"),
            ExplosionSource::Ghast
        );
        assert_eq!(
            ExplosionSource::from_entity_key("minecraft:ghast"),
            ExplosionSource::Ghast
        );
        assert_eq!(
            ExplosionSource::from_entity_key("minecraft:end_crystal"),
            ExplosionSource::Other
        );
    }

    #[test]
    fn regen_queue_sorts_bottom_up_and_respects_timing() {
        let mut queue = RegenQueue::new();
        let world = WorldHandle {
            index: 1,
            generation: 0,
        };
        let blocks = vec![
            (BlockPos { x: 2, y: 70, z: 0 }, 1u32),
            (BlockPos { x: 1, y: 64, z: 3 }, 2u32),
            (BlockPos { x: 0, y: 64, z: 1 }, 3u32),
            (BlockPos { x: 0, y: 65, z: 0 }, 4u32),
        ];

        queue.enqueue_explosion(world, blocks, 100, 20, 5, 1);
        assert_eq!(queue.len(), 4);

        // Before delay expires (tick 119): nothing ready.
        assert!(queue.pop_ready(119, 10).is_empty());

        // Tick 120: lowest Y, lowest X (0, 64, 1)
        let r1 = queue.pop_ready(120, 10);
        assert_eq!(r1.len(), 1);
        assert_eq!((r1[0].pos.x, r1[0].pos.y, r1[0].pos.z), (0, 64, 1));
        assert_eq!(r1[0].state, 3);

        // Tick 124: still waiting for next wave (125).
        assert!(queue.pop_ready(124, 10).is_empty());

        // Tick 125: second lowest (1, 64, 3)
        let r2 = queue.pop_ready(125, 10);
        assert_eq!(r2.len(), 1);
        assert_eq!((r2[0].pos.x, r2[0].pos.y, r2[0].pos.z), (1, 64, 3));

        // Verify blastheal protects container/block-entity blocks from NBT loss.
        assert!(is_block_entity_or_protected("minecraft:chest"));
        assert!(is_block_entity_or_protected("minecraft:shulker_box"));
        assert!(is_block_entity_or_protected("minecraft:light_blue_shulker_box"));
        assert!(is_block_entity_or_protected("minecraft:oak_sign"));
        assert!(is_block_entity_or_protected("minecraft:barrel"));
        assert!(is_block_entity_or_protected("minecraft:hopper"));
        assert!(!is_block_entity_or_protected("minecraft:stone"));
        assert!(!is_block_entity_or_protected("minecraft:dirt"));

        // Drain remaining in bottom-up order: y=65 then y=70.
        let rest = queue.drain_all();
        assert_eq!(rest.len(), 2);
        assert_eq!((rest[0].pos.x, rest[0].pos.y, rest[0].pos.z), (0, 65, 0));
        assert_eq!((rest[1].pos.x, rest[1].pos.y, rest[1].pos.z), (2, 70, 0));
        assert!(queue.is_empty());
    }
}
