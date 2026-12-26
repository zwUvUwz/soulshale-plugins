//! Core addon engines (Logger, Portals, Flashback, ExtraCommands, ExtraEffects, MagicStick,
//! FirstJoin, Parties) plus Soulshale event handlers and periodic watchdog.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use abi_support::ffi::{uuid_from_bytes, uuid_to_bytes};
use dashmap::{DashMap, DashSet};
use parking_lot::RwLock;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{OfflinePlayer, abi};
use uuid::Uuid as StdUuid;

use crate::WildRtpAddons;
use crate::config::{AddonsConfig, MagicStickConfig, PluginConfig, normalize_material_key};
use crate::flashback::{FlashbackManager, FlashbackTickAction};
use crate::locale::{LocaleRegistry, render_text};
use crate::portals::PortalManager;
use crate::storage::{LoggerStorage, PortalsStorage, StoredLocation, append_text_log};
use crate::wildrtp_client::{RtpEventData, WildRtpClient, on_wildrtp_event};

/// PersistentDataContainer key stamped on generated Magic RTP Sticks (zero ProtocolLib).
pub const MAGIC_STICK_PDC_KEY: &str = "wildrtp-addons:magic_stick";

/// Permission node to use the Magic RTP Stick.
pub const PERM_MAGICSTICK: &str = "betterrtp.addons.magicstick";
/// Wildcard permission node.
pub const PERM_WILDCARD: &str = "betterrtp.addons.*";
/// Admin permission node.
pub const PERM_ADMIN: &str = "betterrtp.addons.admin";

/// Hot-reloadable configuration & localization snapshot.
#[derive(Clone, Debug)]
pub struct RuntimeSnapshot {
    /// Resolved `BetterRTPAddons` directory (sibling `../BetterRTPAddons` if present, else `data_dir`).
    pub addons_dir: PathBuf,
    /// Active `data/addon_logger.db` path.
    pub logger_db_path: PathBuf,
    /// Active `data/addon_portals.db` path.
    pub portals_db_path: PathBuf,
    /// Active `log.txt` path.
    pub log_txt_path: PathBuf,
    /// Parsed `config.yml`.
    pub config: AddonsConfig,
    /// Active `lang/*.yml` registry.
    pub locale: Arc<LocaleRegistry>,
    /// Path loaded for `config.yml`, if any.
    pub config_source: Option<PathBuf>,
    /// Non-fatal config load warning, if any.
    pub load_warning: Option<String>,
}

impl RuntimeSnapshot {
    /// Loads `config.toml`, `config.yml`, and `lang/*.yml` cleanly from disk.
    pub fn load_from_disk(data_dir: &Path) -> Self {
        let plugin_cfg = PluginConfig::load_from_path(&data_dir.join("config.toml"));
        let addons_dir = plugin_cfg.resolve_addons_dir(data_dir);
        let (mut config, config_source, load_warning) =
            AddonsConfig::load_with_fallback(&addons_dir, data_dir);
        config.apply_overrides(&plugin_cfg);
        let logger_db_path = plugin_cfg.resolve_logger_db_path(&addons_dir, data_dir);
        let portals_db_path = plugin_cfg.resolve_portals_db_path(&addons_dir, data_dir);
        let log_txt_path = addons_dir.join("log.txt");
        let locale = Arc::new(LocaleRegistry::load(
            &addons_dir,
            data_dir,
            &config.language_file,
        ));
        Self {
            addons_dir,
            logger_db_path,
            portals_db_path,
            log_txt_path,
            config,
            locale,
            config_source,
            load_warning,
        }
    }
}

/// Lightweight party record for RTP-together support.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RtpParty {
    /// Party leader UUID.
    pub leader: StdUuid,
    /// Ready party members (excluding leader).
    pub members: BTreeSet<StdUuid>,
}

/// Shared concurrent addon engine coordinating Logger, Portals, Flashback, ExtraCommands,
/// ExtraEffects, MagicStick, FirstJoin, and Parties.
#[derive(Debug)]
pub struct AddonEngine {
    runtime: Arc<RwLock<Arc<RuntimeSnapshot>>>,
    logger_db: Arc<LoggerStorage>,
    portals: Arc<PortalManager>,
    flashback: Arc<FlashbackManager>,
    parties: DashMap<StdUuid, RtpParty>,
    seen_players: DashSet<StdUuid>,
    listener_registered: AtomicBool,
}

impl AddonEngine {
    /// Builds a new [`AddonEngine`] backed by the given runtime snapshot and SQLite databases.
    pub fn new(
        runtime: Arc<RwLock<Arc<RuntimeSnapshot>>>,
        logger_db: Arc<LoggerStorage>,
        portals_db: Arc<PortalsStorage>,
    ) -> crate::error::AddonsResult<Self> {
        let portals = Arc::new(PortalManager::new(portals_db)?);
        Ok(Self {
            runtime,
            logger_db,
            portals,
            flashback: Arc::new(FlashbackManager::new()),
            parties: DashMap::new(),
            seen_players: DashSet::new(),
            listener_registered: AtomicBool::new(false),
        })
    }

    /// Returns a cheap snapshot of active config & localization.
    pub fn runtime(&self) -> Arc<RuntimeSnapshot> {
        Arc::clone(&*self.runtime.read())
    }

    /// Returns the shared logger SQLite storage.
    pub fn logger_db(&self) -> &Arc<LoggerStorage> {
        &self.logger_db
    }

    /// Returns the portal region manager.
    pub fn portals(&self) -> &Arc<PortalManager> {
        &self.portals
    }

    /// Returns the flashback countdown manager.
    pub fn flashback(&self) -> &Arc<FlashbackManager> {
        &self.flashback
    }

    /// Returns `true` if our listener callback has been registered with `wildrtp.v1`.
    pub fn is_listener_registered(&self) -> bool {
        self.listener_registered.load(Ordering::Acquire)
    }

    /// Attempts to consume `wildrtp.v1` and register our RTP event callback (idempotent).
    /// Returns `true` if `wildrtp.v1` is available and the listener is active.
    pub fn try_bind_wildrtp(&self) -> bool {
        if self.listener_registered.load(Ordering::Acquire) {
            return WildRtpClient::consume().is_some();
        }
        let Some(client) = WildRtpClient::consume() else {
            return false;
        };
        if client.register_listener(std::ptr::null(), on_wildrtp_event) {
            self.listener_registered.store(true, Ordering::Release);
            true
        } else {
            false
        }
    }

    /// Marks the listener as unregistered (called on disable).
    pub fn reset_listener_flag(&self) {
        self.listener_registered.store(false, Ordering::Release);
    }

    /// Processes a completed RTP event across all enabled addons:
    /// Logger -> Flashback -> ExtraCommands -> ExtraEffects -> Parties.
    ///
    /// When `dispatch_host_effects` is `false` (unit tests without a live Soulshale host),
    /// database & state updates still execute cleanly while host-only calls (console command
    /// execution, particles, party teleports) are skipped.
    pub fn handle_rtp_event(&self, event: &RtpEventData, dispatch_host_effects: bool) {
        let rt = self.runtime();
        let now_ms = now_epoch_ms();

        // 1. Logger addon
        if rt.config.logger.enabled {
            if let Err(e) =
                self.logger_db
                    .insert_rtp(event.uuid, &event.name, &event.from, &event.to)
                && dispatch_host_effects
            {
                soulshale_plugin::warn!(
                    "wildrtp-addons: failed to write RTP log for {}: {e}",
                    event.name
                );
            }
            let summary = format!(
                "{} ({}) RTP'd from {} to {}",
                event.name,
                event.uuid,
                event.from.display_short(),
                event.to.display_short()
            );
            if rt.config.logger.log_to_file {
                let _ = append_text_log(&rt.log_txt_path, &rt.config.logger.format, &summary);
            }
            if dispatch_host_effects && rt.config.logger.log_to_console {
                soulshale_plugin::info!("wildrtp-addons: {summary}");
            }
        }

        // 2. Flashback addon
        if rt.config.flashback.enabled && rt.config.flashback.delay_seconds > 0 {
            self.flashback.record(
                event.uuid,
                event.name.clone(),
                event.from.clone(),
                rt.config.flashback.delay_seconds,
                now_ms,
            );
        }

        // 3. ExtraCommands / Commands addon
        if dispatch_host_effects
            && rt.config.commands.enabled
            && rt.config.commands.on_teleport_enabled
        {
            for cmd in format_event_commands(&rt.config.commands.on_teleport_commands, event) {
                if let Err(e) = soulshale_plugin::run_console(&cmd) {
                    soulshale_plugin::warn!(
                        "wildrtp-addons: failed to run post-RTP command '{cmd}': {e}"
                    );
                }
            }
        }

        // 4. ExtraEffects addon
        if dispatch_host_effects && rt.config.extra_effects.enabled {
            let player = Player::new(abi_uuid(event.uuid));
            let pos = Vec3 {
                x: event.to.x,
                y: event.to.y + 1.0,
                z: event.to.z,
            };
            let _ = player.particles(
                "minecraft:portal",
                pos,
                Vec3 {
                    x: 0.5,
                    y: 1.0,
                    z: 0.5,
                },
                0.2,
                30,
            );
            let _ = player.sound(
                "minecraft:entity.enderman.teleport",
                abi::players::sound_source::PLAYER,
                pos,
                1.0,
                1.0,
            );
        }

        // 5. Parties addon (bring ready party members along if leader RTP'd)
        if dispatch_host_effects
            && rt.config.parties.enabled
            && let Some(party) = self.parties.get(&event.uuid).map(|p| p.clone())
            && let Ok(dest_world) = World::find(&event.to.world)
        {
            let dest_loc = Location {
                world: dest_world.0,
                pos: Vec3 {
                    x: event.to.x,
                    y: event.to.y,
                    z: event.to.z,
                },
                yaw: event.to.yaw,
                pitch: event.to.pitch,
            };
            for member in party.members {
                if member == event.uuid {
                    continue;
                }
                let mp = Player::new(abi_uuid(member));
                if mp.move_to(&dest_loc).is_ok() {
                    let _ = mp.send(rt.locale.text("Party.Teleport", &[]));
                }
            }
        }
    }

    /// Registers a player party (leader + members) for RTP-together.
    pub fn set_party(&self, leader: StdUuid, members: BTreeSet<StdUuid>) {
        self.parties.insert(leader, RtpParty { leader, members });
    }

    /// Removes a player from transient caches when they disconnect.
    pub fn on_player_leave(&self, uuid: StdUuid) {
        self.portals.remove_player_state(uuid);
        self.flashback.take(uuid);
        self.parties.remove(&uuid);
    }

    /// Marks `uuid` as seen during this server uptime and returns `true` if this is the first time
    /// seen in-memory.
    pub fn mark_seen(&self, uuid: StdUuid) -> bool {
        self.seen_players.insert(uuid)
    }
}

/// Renders placeholder variables inside configured post-RTP console commands.
pub fn format_event_commands(templates: &[String], event: &RtpEventData) -> Vec<String> {
    let (tx, ty, tz) = event.to.block_coords();
    let (fx, fy, fz) = event.from.block_coords();
    let tx_s = tx.to_string();
    let ty_s = ty.to_string();
    let tz_s = tz.to_string();
    let fx_s = fx.to_string();
    let fy_s = fy.to_string();
    let fz_s = fz.to_string();
    let uuid_s = event.uuid.hyphenated().to_string();

    templates
        .iter()
        .map(|tpl| {
            tpl.trim()
                .trim_start_matches('/')
                .replace("%player_name%", &event.name)
                .replace("%player%", &event.name)
                .replace("%uuid%", &uuid_s)
                .replace("%world%", &event.to.world)
                .replace("%to_world%", &event.to.world)
                .replace("%from_world%", &event.from.world)
                .replace("%x%", &tx_s)
                .replace("%y%", &ty_s)
                .replace("%z%", &tz_s)
                .replace("%from_x%", &fx_s)
                .replace("%from_y%", &fy_s)
                .replace("%from_z%", &fz_s)
        })
        .filter(|s| !s.is_empty())
        .collect()
}

/// Builds a forged-proof Magic RTP Stick [`ItemStack`] stamped with [`MAGIC_STICK_PDC_KEY`].
pub fn build_magic_stick_item(cfg: &MagicStickConfig, count: u32) -> Result<ItemStack> {
    let key = normalize_material_key(&cfg.item_material);
    let stack = ItemStack::of(&key, count.max(1))
        .or_else(|_| ItemStack::of("minecraft:stick", count.max(1)))?;
    let lore: Vec<Text> = cfg.item_lore.iter().map(|line| render_text(line)).collect();
    let meta = ItemMeta::new()
        .name(render_text(&cfg.item_name))
        .lore(lore)
        .glint(true);
    let stack = stack.with(&meta)?;
    stack.put_data(MAGIC_STICK_PDC_KEY, true)?;
    Ok(stack)
}

/// Checks whether an [`ItemStack`] carries the Magic RTP Stick persistent data tag.
pub fn is_magic_stick(stack: &ItemStack) -> bool {
    if stack.is_empty() {
        return false;
    }
    matches!(stack.get_data::<bool>(MAGIC_STICK_PDC_KEY), Ok(Some(true)))
}

/// Returns current Unix epoch time in milliseconds.
pub fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// Resolves a world's folder name from its [`WorldHandle`].
pub fn world_name_from_handle(handle: WorldHandle) -> Option<String> {
    let mut name = None;
    let _ = World(handle).info(|info| {
        // SAFETY: `info.folder` is lent by the host for the duration of this closure.
        if let Some(folder) = unsafe { info.folder.to_str() }
            && !folder.is_empty()
        {
            name = Some(folder.to_owned());
        }
    });
    name
}

/// Teleports a player to a [`StoredLocation`] via `Player::move_to`.
pub fn teleport_player_to_stored(uuid: StdUuid, loc: &StoredLocation) -> Result<()> {
    let world = World::find(&loc.world)?;
    let target = Location {
        world: world.0,
        pos: Vec3 {
            x: loc.x,
            y: loc.y,
            z: loc.z,
        },
        yaw: loc.yaw,
        pitch: loc.pitch,
    };
    Player::new(abi_uuid(uuid)).move_to(&target)
}

/// Registers Soulshale event handlers for Portals, MagicStick, FirstJoin, and Leave cleanup.
pub fn register_handlers(
    load: &mut Load<WildRtpAddons, soulshale_plugin::Concurrent>,
) -> Result<()> {
    // 1. FirstJoin auto-RTP & FirstJoin MagicStick grant
    load.on::<event::PlayerJoin>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            let raw_uuid = ev.player();
            let uuid = std_uuid(raw_uuid);
            let first_seen_now = plugin.engine().mark_seen(uuid);
            let played_before = OfflinePlayer::of(raw_uuid)
                .play_times()
                .ok()
                .flatten()
                .is_some_and(|t| t.played_before);
            if played_before || !first_seen_now {
                return Ok(());
            }

            let rt = plugin.runtime();

            // Grant MagicStick on first join if enabled
            if rt.config.magic_stick.enabled && rt.config.magic_stick.give_first_join {
                let ms_cfg = rt.config.magic_stick.clone();
                let locale = Arc::clone(&rt.locale);
                let _ = scheduler::run_on(Owner::of_entity(raw_uuid), 5, move |task_ctx| {
                    if let Ok(stack) = build_magic_stick_item(&ms_cfg, ms_cfg.first_join_amount)
                        && task_ctx.player(raw_uuid).give(&stack).is_ok()
                    {
                        let _ = Player::new(raw_uuid).send(locale.text("MagicStick.Given", &[]));
                    }
                    Ok(())
                });
            }

            // Trigger FirstJoin auto-RTP if enabled
            if rt.config.first_join.enabled {
                let target_world = rt.config.first_join.world.clone();
                let bypass_cooldown = rt.config.first_join.bypass_cooldown;
                let bypass_cost = rt.config.first_join.bypass_cost;
                let delay = rt.config.first_join.delay_ticks.max(1);
                let _ = scheduler::run_on(Owner::Global, delay, move |_task_ctx| {
                    if let Some(client) = WildRtpClient::consume() {
                        let _ =
                            client.trigger_rtp(uuid, &target_world, bypass_cooldown, bypass_cost);
                    }
                    Ok(())
                });
            }

            Ok(())
        })?;

    // 2. PlayerLeave cleanup
    load.on::<event::PlayerLeave>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            plugin.engine().on_player_leave(std_uuid(ev.player()));
            Ok(())
        })?;

    // 3. Portals movement detection
    load.on::<event::PlayerMove>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let rt = plugin.runtime();
            if !rt.config.portals.enabled || plugin.engine().portals().is_empty() {
                return Ok(());
            }
            let from = ev.from();
            let to = ev.to();
            // Skip pure head rotation or sub-block jitter
            if from.pos.x.floor() as i64 == to.pos.x.floor() as i64
                && from.pos.y.floor() as i64 == to.pos.y.floor() as i64
                && from.pos.z.floor() as i64 == to.pos.z.floor() as i64
            {
                return Ok(());
            }
            let Some(world_name) = world_name_from_handle(to.world) else {
                return Ok(());
            };
            let Some(portal) = plugin
                .engine()
                .portals()
                .find_at(&world_name, to.pos.x, to.pos.y, to.pos.z)
            else {
                return Ok(());
            };
            let uuid = std_uuid(ev.player());
            let now_ms = now_epoch_ms();
            if !plugin.engine().portals().try_acquire_trigger(
                uuid,
                rt.config.portals.trigger_cooldown_ms,
                now_ms,
            ) {
                return Ok(());
            }

            let target_world = if portal.target_world.is_empty() {
                world_name
            } else {
                portal.target_world
            };
            if let Some(client) = WildRtpClient::consume() {
                let _ = client.trigger_rtp(
                    uuid,
                    &target_world,
                    rt.config.portals.ignore_cooldown,
                    rt.config.portals.ignore_delay,
                );
            } else {
                let _ = Player::new(ev.player()).send(render_text(
                    "&cWildRtp service is currently unavailable for portal teleportation.",
                ));
            }
            Ok(())
        })?;

    // 4. MagicStick right-click handler
    load.on::<event::PlayerInteract>()
        .priority(Priority::NORMAL)
        .handle(|plugin, ctx, ev| {
            let action = ev.action();
            if action != abi::events::interact::USE_ITEM
                && action != abi::events::interact::USE_ON_BLOCK
            {
                return Ok(());
            }
            let rt = plugin.runtime();
            if !rt.config.magic_stick.enabled || ev.item().is_empty() {
                return Ok(());
            }
            let Ok(stack) = ev.item().to_owned() else {
                return Ok(());
            };
            if !is_magic_stick(&stack) {
                return Ok(());
            }

            ev.cancel();
            let raw_uuid = ev.player();
            let player = Player::new(raw_uuid);
            let allowed = player.has_permission(PERM_WILDCARD).unwrap_or(false)
                || player.has_permission(PERM_ADMIN).unwrap_or(false)
                || player.has_permission(PERM_MAGICSTICK).unwrap_or(false);
            if !allowed {
                let _ = player.send(render_text(
                    "&cYou do not have permission to use a Magic RTP Stick.",
                ));
                return Ok(());
            }

            let uuid = std_uuid(raw_uuid);
            let world_name = world_name_from_handle(ev.world()).unwrap_or_default();
            let Some(client) = WildRtpClient::consume() else {
                let _ = player.send(render_text(
                    "&cWildRtp service is not loaded; Magic Stick cannot teleport right now.",
                ));
                return Ok(());
            };
            let triggered = client.trigger_rtp(uuid, &world_name, false, false);
            if triggered && rt.config.magic_stick.take {
                consume_one_in_hand(ctx, raw_uuid, ev.hand(), &stack);
            }
            Ok(())
        })?;

    Ok(())
}

/// Decrements 1 item from the player's used hand slot cleanly.
fn consume_one_in_hand(ctx: &Ctx<'_>, player: Uuid, hand: u32, current: &ItemStack) {
    let slot_names: &[&str] = if hand == abi::hand::OFF {
        &["weapon.offhand", "offhand"]
    } else {
        &["weapon.mainhand", "mainhand"]
    };
    let count = current.count().unwrap_or(1);
    let replacement = if count > 1 {
        match current.try_clone() {
            Ok(next) => {
                let _ = next.set_count(count - 1);
                next
            }
            Err(_) => return,
        }
    } else {
        ItemStack::from_handle(abi::item_stack::EMPTY)
    };
    let entity = ctx.entity(player);
    for slot in slot_names {
        if entity.set_slot(slot, &replacement).is_ok() {
            break;
        }
    }
}

/// Starts the 1-second periodic task that drives Flashback warnings & expirations and retries
/// `wildrtp.v1` listener binding if `wildrtp` finished enabling after `wildrtp-addons`.
pub fn start_watchdog(plugin: &WildRtpAddons) -> Result<scheduler::TaskId> {
    let engine = Arc::clone(plugin.engine());
    scheduler::every(Owner::Global, 20, 20, move |_ctx| {
        if !engine.is_listener_registered() {
            let _ = engine.try_bind_wildrtp();
        }
        let rt = engine.runtime();
        if !rt.config.flashback.enabled || engine.flashback().active_count() == 0 {
            return Ok(());
        }
        let actions = engine
            .flashback()
            .poll_tick(&rt.config.flashback.warnings, now_epoch_ms());
        for action in actions {
            match action {
                FlashbackTickAction::Warn { uuid, message, .. } => {
                    let _ = Player::new(abi_uuid(uuid)).send(render_text(&message));
                }
                FlashbackTickAction::Return { uuid, origin, .. } => {
                    if teleport_player_to_stored(uuid, &origin).is_ok() {
                        let _ = Player::new(abi_uuid(uuid))
                            .send(rt.locale.text("Flashback.Warning", &[]));
                    }
                }
            }
        }
        Ok(())
    })
}

pub(crate) fn std_uuid(raw: Uuid) -> StdUuid {
    StdUuid::from_bytes(uuid_to_bytes(raw))
}

pub(crate) fn abi_uuid(id: StdUuid) -> Uuid {
    uuid_from_bytes(*id.as_bytes())
}
