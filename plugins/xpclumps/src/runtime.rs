//! Live Soulshale runtime for `xpclumps`:
//! - Periodic per-world XP orb merging using `WorldMut::entities_near` + `plan_merges`
//! - Instant collection & zero pickup delay via `PickupExperience` (`ActionEvent`)
//! - XP boost multiplier & anti-duplication guard via `PlayerExpChange` (`ExpChangeEvent`)
//! - Merge particle animation emitted to nearby players when enabled

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use abi_support::i18n::I18n;
use abi_support::PlayerKey;
use parking_lot::{Mutex, RwLock};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Load, Player, Uuid, Vec3, World, event, scheduler};

use crate::config::LoadedBundle;
use crate::merge::{
    DuplicationGuard, MergeParams, OrbSnapshot, apply_xp_boost, format_snbt_orb_value,
    parse_snbt_orb_value, plan_merges,
};

/// Admin permission node for `/clumps status` and all admin actions.
pub const PERM_ADMIN: &str = "xpclumps.admin";
/// Permission node for `/clumps reload`.
pub const PERM_RELOAD: &str = "xpclumps.reload";

/// Minecraft entity type key for experience orbs.
pub const ENTITY_XP_ORB: &str = "minecraft:experience_orb";

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

/// Shared concurrent runtime state owned by [`crate::XpClumps`].
#[derive(Debug)]
pub struct RuntimeState {
    /// Plugin data directory (`plugins/xpclumps`).
    pub data_dir: PathBuf,
    /// Multi-language message catalog (`lang/en.yml`, `lang/vi.yml`).
    pub i18n: Arc<I18n>,
    /// Hot-reloadable configuration bundle.
    pub bundle: RwLock<Arc<LoadedBundle>>,
    /// Guard preventing already-merged orbs from being processed or duplicated.
    pub dup_guard: Mutex<DuplicationGuard>,
    /// Recently merged orb IDs eligible for the XP boost multiplier.
    pub merged_orbs: Mutex<HashSet<PlayerKey>>,
    /// Active scheduled repeating task IDs for cleanup on disable/reload.
    pub tasks: Mutex<Vec<scheduler::TaskId>>,
    /// Total number of orbs removed by merging since startup.
    pub merged_count: AtomicU64,
    /// Total XP points granted via the XP boost multiplier.
    pub boosted_xp_total: AtomicU64,
    /// Total instant-collect events accelerated.
    pub instant_collect_count: AtomicU64,
}

impl RuntimeState {
    /// Creates runtime state loading `../Clumps/config.yml` if present, else `data_dir/config.yml`.
    #[must_use]
    pub fn new(data_dir: PathBuf) -> Self {
        let cfg_dir = LoadedBundle::resolve_config_dir(&data_dir);
        let bundle = Arc::new(LoadedBundle::load_from_dir(&cfg_dir));
        let i18n = Arc::new(I18n::load(
            &data_dir,
            "vi",
            &[("en", EN_YML), ("vi", VI_YML)],
        ));
        Self {
            data_dir,
            i18n,
            bundle: RwLock::new(bundle),
            dup_guard: Mutex::new(DuplicationGuard::new()),
            merged_orbs: Mutex::new(HashSet::new()),
            tasks: Mutex::new(Vec::new()),
            merged_count: AtomicU64::new(0),
            boosted_xp_total: AtomicU64::new(0),
            instant_collect_count: AtomicU64::new(0),
        }
    }

    /// Cheap snapshot of the current config bundle.
    #[must_use]
    pub fn bundle(&self) -> Arc<LoadedBundle> {
        Arc::clone(&self.bundle.read())
    }

    /// Hot-reloads `config.yml` and locale files from disk.
    pub fn reload(&self) -> Arc<LoadedBundle> {
        self.i18n.reload();
        let cfg_dir = LoadedBundle::resolve_config_dir(&self.data_dir);
        let fresh = Arc::new(LoadedBundle::load_from_dir(&cfg_dir));
        *self.bundle.write() = Arc::clone(&fresh);
        fresh
    }

    /// Mutates the active config in place (via copy-on-write Arc swap) and sanitizes bounds.
    pub fn update_config(&self, f: impl FnOnce(&mut crate::config::ClumpsConfig)) {
        let mut guard = self.bundle.write();
        let mut next = (**guard).clone();
        f(&mut next.config);
        next.config.sanitize();
        *guard = Arc::new(next);
    }

    /// Cancels all registered periodic merge tasks.
    pub fn cancel_tasks(&self) {
        let mut tasks = self.tasks.lock();
        for task in tasks.drain(..) {
            let _ = task.cancel();
        }
    }
}

/// Returns the world folder name for a loaded world handle.
#[must_use]
pub fn world_folder_name(handle: WorldHandle) -> Option<String> {
    let mut name = None;
    let _ = World(handle).info(|info| {
        // SAFETY: host string pointer is valid for the duration of the `info` callback.
        let s = unsafe {
            if info.folder.len == 0 || info.folder.ptr.is_null() {
                ""
            } else {
                std::str::from_utf8(std::slice::from_raw_parts(info.folder.ptr, info.folder.len))
                    .unwrap_or("")
            }
        };
        if !s.is_empty() {
            name = Some(s.to_owned());
        }
    });
    name
}

/// Registers all event listeners for `xpclumps`.
pub fn register_events(load: &mut Load<crate::XpClumps, Concurrent>) -> Result<()> {
    // Handle instant collection & zero pickup delay when a player picks up an XP orb.
    load.on::<event::action::PickupExperience>()
        .handle(|plugin, ctx, e| {
            let orb_uuid = e.other();
            let orb_key = PlayerKey::from(orb_uuid);
            let bundle = plugin.state.bundle();
            let player = e.entity();
            let world_name = Player::new(player)
                .info()
                .ok()
                .and_then(|info| world_folder_name(info.world))
                .unwrap_or_else(|| "world".to_owned());
            let eff = bundle.config.effective_for(&world_name);

            if eff.prevent_orb_duplication && plugin.state.dup_guard.lock().is_consumed(orb_key) {
                e.cancel();
                return Ok(());
            }

            if eff.enable_instant_collect {
                let _ = ctx.player(player).set_exp_cooldown(eff.pickup_delay_ticks);
                plugin
                    .state
                    .instant_collect_count
                    .fetch_add(1, Ordering::Relaxed);
            }
            Ok(())
        })?;

    // Apply anti-duplication guard & XP boost multiplier when a player actually receives XP.
    load.on::<event::PlayerExpChange>().handle(|plugin, _ctx, e| {
        let orb_key = PlayerKey::from(e.orb());
        let bundle = plugin.state.bundle();
        let world_name = Player::new(e.player())
            .info()
            .ok()
            .and_then(|info| world_folder_name(info.world))
            .unwrap_or_else(|| "world".to_owned());
        let eff = bundle.config.effective_for(&world_name);

        if eff.prevent_orb_duplication && !plugin.state.dup_guard.lock().mark_consumed(orb_key) {
            e.set_amount(0);
            return Ok(());
        }

        let was_merged = plugin.state.merged_orbs.lock().remove(&orb_key);
        if was_merged && eff.enable_xp_boost {
            let base = e.amount();
            let boosted = apply_xp_boost(base, eff.xp_boost_multiplier, true);
            if boosted > base {
                plugin
                    .state
                    .boosted_xp_total
                    .fetch_add((boosted - base) as u64, Ordering::Relaxed);
            }
            e.set_amount(boosted);
        }
        Ok(())
    })?;

    Ok(())
}

/// Schedules periodic XP orb merge passes across all loaded worlds.
pub fn schedule_merge_tasks(state: &Arc<RuntimeState>) {
    state.cancel_tasks();
    let Ok(worlds) = World::all() else {
        return;
    };
    let bundle = state.bundle();
    let Ok(orb_kind) = Key::of(ENTITY_XP_ORB) else {
        return;
    };

    for world in worlds {
        let world_name = world_folder_name(world.0).unwrap_or_else(|| "world".to_owned());
        let eff = bundle.config.effective_for(&world_name);
        if !eff.enable_merging || eff.blacklisted {
            continue;
        }
        let period_ticks = eff.merge_interval_seconds.max(1).saturating_mul(20);
        let state_clone = Arc::clone(state);
        let world_handle = world.0;
        let world_label = world_name.clone();
        if let Ok(task_id) = scheduler::every(
            Owner::World(world_handle),
            period_ticks,
            period_ticks,
            move |ctx| {
                merge_world_orbs(&state_clone, ctx, world_handle, &world_label, orb_kind);
                Ok(())
            },
        ) {
            state.tasks.lock().push(task_id);
        }
    }
}

/// Executes a single XP orb merge pass around online players in `world_handle`.
fn merge_world_orbs(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    world_handle: WorldHandle,
    world_name: &str,
    orb_kind: Key,
) {
    let bundle = state.bundle();
    let eff = bundle.config.effective_for(world_name);
    if !eff.enable_merging || eff.blacklisted {
        return;
    }

    let Ok(players) = Player::online() else {
        return;
    };

    let mut seen_ids: HashSet<PlayerKey> = HashSet::new();
    let mut snapshots: Vec<OrbSnapshot> = Vec::new();
    let world_mut = ctx.world(world_handle);

    // Search around each player currently in this world to avoid full-world entity scans.
    let search_radius = eff.merge_radius.max(eff.instant_collect_radius).max(16.0);
    for player in players {
        let Ok(pinfo) = player.info() else {
            continue;
        };
        if pinfo.world.index != world_handle.index
            || pinfo.world.generation != world_handle.generation
        {
            continue;
        }
        let Ok(ploc) = ctx.entity(player.uuid()).location() else {
            continue;
        };
        let Ok(nearby) = world_mut.entities_near(ploc.pos, search_radius, orb_kind) else {
            continue;
        };

        for orb_uuid in nearby {
            let key = PlayerKey::from(orb_uuid);
            if !seen_ids.insert(key) {
                continue;
            }
            if eff.prevent_orb_duplication && state.dup_guard.lock().is_consumed(key) {
                continue;
            }
            let ent = ctx.entity(orb_uuid);
            let Ok(loc) = ent.location() else {
                continue;
            };
            let Ok(snbt) = ent.nbt() else {
                continue;
            };
            let Some(value) = parse_snbt_orb_value(&snbt) else {
                continue;
            };
            snapshots.push(OrbSnapshot {
                id: key,
                x: loc.pos.x,
                y: loc.pos.y,
                z: loc.pos.z,
                value,
            });
        }
    }

    if snapshots.len() < 2 {
        return;
    }

    let actions = plan_merges(
        &snapshots,
        MergeParams {
            radius: eff.merge_radius,
            min_xp: eff.min_xp_to_merge,
            max_orb_value: eff.max_orb_value,
        },
    );

    if actions.is_empty() {
        return;
    }

    let mut total_absorbed: u64 = 0;
    for action in actions {
        let target_uuid = key_to_uuid(action.target);
        let patch = format_snbt_orb_value(action.new_value);
        if ctx.entity(target_uuid).merge_nbt(&patch).is_err() {
            continue;
        }
        {
            let mut merged = state.merged_orbs.lock();
            if merged.len() > 4_096 {
                merged.clear();
            }
            merged.insert(action.target);
        }

        for absorbed_key in &action.absorbed {
            if eff.prevent_orb_duplication {
                state.dup_guard.lock().mark_consumed(*absorbed_key);
            }
            state.merged_orbs.lock().remove(absorbed_key);
            let _ = ctx.entity(key_to_uuid(*absorbed_key)).remove();
            total_absorbed += 1;
        }

        if eff.enable_merge_animations {
            emit_merge_particles(
                world_handle,
                Vec3 {
                    x: action.x,
                    y: action.y + 0.25,
                    z: action.z,
                },
            );
        }
    }

    if total_absorbed > 0 {
        state
            .merged_count
            .fetch_add(total_absorbed, Ordering::Relaxed);
    }
}

/// Converts a [`PlayerKey`] back to a Soulshale [`Uuid`].
#[must_use]
pub fn key_to_uuid(key: PlayerKey) -> Uuid {
    Uuid {
        hi: key.hi,
        lo: key.lo,
    }
}

/// Emits happy villager / enchantment glint particles to players in `world_handle`.
fn emit_merge_particles(world_handle: WorldHandle, pos: Vec3) {
    let Ok(players) = Player::online() else {
        return;
    };
    let delta = Vec3 {
        x: 0.2,
        y: 0.2,
        z: 0.2,
    };
    for p in players {
        let Ok(info) = p.info() else {
            continue;
        };
        if info.world.index != world_handle.index || info.world.generation != world_handle.generation
        {
            continue;
        }
        let _ = p.particles("minecraft:happy_villager", pos, delta, 0.05, 4);
    }
}
