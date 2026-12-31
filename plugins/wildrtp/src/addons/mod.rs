//! Integrated WildRtpAddons module (Logger, Portals, Flashback, ExtraCommands, ExtraEffects,
//! MagicStick, FirstJoin, and Party RTP) — running 100% in-process inside `wildrtp`.
//!
//! Zero separate DLL, zero C-ABI listener callbacks, zero dangling function pointers on hot-reload.

pub mod commands;
pub mod config;
pub mod error;
pub mod flashback;
pub mod locale;
pub mod portals;
pub mod storage;

#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use abi_support::ffi::{uuid_from_bytes, uuid_to_bytes};
use dashmap::{DashMap, DashSet};
use parking_lot::RwLock;
use soulshale_plugin::prelude::*;
use soulshale_plugin::services;
use soulshale_plugin::{OfflinePlayer, abi};
use uuid::Uuid as StdUuid;

use crate::WildRtp;
use crate::config::PluginConfig as RootPluginConfig;
use crate::engine::{RtpRequest, start_rtp_detached};
use config::{AddonsConfig, MagicStickConfig, PluginConfig as AddonsPluginConfig, normalize_material_key};
use flashback::{FlashbackManager, FlashbackTickAction, format_actionbar_countdown};
use locale::{LocaleRegistry, render_text};
use portals::{PortalManager, PortalRegion};
use storage::{LoggerStorage, PortalsStorage, StoredLocation, append_text_log};

/// PersistentDataContainer key stamped on generated Magic RTP Sticks (zero ProtocolLib).
pub const MAGIC_STICK_PDC_KEY: &str = "wildrtp-addons:magic_stick";

/// Permission node to use the Magic RTP Stick.
pub const PERM_MAGICSTICK: &str = "wildrtp.addons.magicstick";
/// Wildcard permission node.
pub const PERM_WILDCARD: &str = "wildrtp.addons.*";
/// Admin permission node.
pub const PERM_ADMIN: &str = "wildrtp.addons.admin";

/// Party invitation expiry window (60 seconds).
const PARTY_INVITE_TTL_MS: i64 = 60_000;

/// In-process completed RTP event data passed directly from `engine::complete_teleport`.
#[derive(Clone, Debug, PartialEq)]
pub struct RtpEventData {
    /// Teleported player's UUID.
    pub uuid: StdUuid,
    /// Teleported player's username.
    pub name: String,
    /// Origin world + coordinates before teleporting.
    pub from: StoredLocation,
    /// Destination world + coordinates after teleporting.
    pub to: StoredLocation,
    /// Whether party members should be brought along.
    pub include_party: bool,
}

/// Hot-reloadable configuration & localization snapshot for integrated addons.
#[derive(Clone, Debug)]
pub struct AddonsRuntimeSnapshot {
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

impl AddonsRuntimeSnapshot {
    /// Loads `BetterRTPAddons/config.yml` and `lang/*.yml` cleanly from disk, falling back to `data_dir`.
    pub fn load_from_disk(data_dir: &Path) -> Self {
        let root_cfg = RootPluginConfig::load_from_path(&data_dir.join("config.toml"));
        let mut addon_toml = AddonsPluginConfig::default();
        if let Some(ref explicit) = root_cfg.addons_dir {
            addon_toml.addons_dir = explicit.clone();
        }
        let addons_dir = addon_toml.resolve_addons_dir(data_dir);
        let (mut config, config_source, load_warning) =
            AddonsConfig::load_with_fallback(&addons_dir, data_dir);
        config.apply_overrides(&addon_toml);
        let logger_db_path = addon_toml.resolve_logger_db_path(&addons_dir, data_dir);
        let portals_db_path = addon_toml.resolve_portals_db_path(&addons_dir, data_dir);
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

/// Lightweight party record for synchronized RTP-together support.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RtpParty {
    /// Party leader UUID.
    pub leader: StdUuid,
    /// Ready party members (excluding leader).
    pub members: BTreeSet<StdUuid>,
}

/// Pending party invitation (`invitee_uuid -> (leader_uuid, expires_at_ms)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PartyInvite {
    /// Inviting party leader.
    pub leader: StdUuid,
    /// Expiration timestamp (Unix epoch ms).
    pub expires_at_ms: i64,
}

/// Shared concurrent addon engine coordinating Logger, Portals, Flashback, ExtraCommands,
/// ExtraEffects, MagicStick, FirstJoin, and Parties — directly inside `wildrtp`.
#[derive(Debug)]
pub struct AddonEngine {
    runtime: Arc<RwLock<Arc<AddonsRuntimeSnapshot>>>,
    logger_db: Arc<LoggerStorage>,
    portals: Arc<PortalManager>,
    flashback: Arc<FlashbackManager>,
    /// Keyed by party leader UUID.
    parties: DashMap<StdUuid, RtpParty>,
    /// Reverse lookup `member_uuid -> leader_uuid`.
    member_to_leader: DashMap<StdUuid, StdUuid>,
    /// Pending party invites keyed by invitee UUID.
    pending_invites: DashMap<StdUuid, PartyInvite>,
    seen_players: DashSet<StdUuid>,
}

/// Shared hot-reloadable addon runtime handle.
pub type SharedAddonsRuntime = Arc<RwLock<Arc<AddonsRuntimeSnapshot>>>;

impl AddonEngine {
    /// Builds a new [`AddonEngine`] backed by the given runtime snapshot and SQLite databases.
    pub fn new(
        runtime: Arc<RwLock<Arc<AddonsRuntimeSnapshot>>>,
        logger_db: Arc<LoggerStorage>,
        portals_db: Arc<PortalsStorage>,
    ) -> error::AddonsResult<Self> {
        let portals = Arc::new(PortalManager::new(portals_db)?);
        Ok(Self {
            runtime,
            logger_db,
            portals,
            flashback: Arc::new(FlashbackManager::new()),
            parties: DashMap::new(),
            member_to_leader: DashMap::new(),
            pending_invites: DashMap::new(),
            seen_players: DashSet::new(),
        })
    }

    /// Opens the addon SQLite stores from `data_dir` (preferring sibling `../BetterRTPAddons/`).
    pub fn open_from_disk(data_dir: &Path) -> Result<(SharedAddonsRuntime, Arc<Self>)> {
        let snapshot = Arc::new(AddonsRuntimeSnapshot::load_from_disk(data_dir));
        let logger_db = Arc::new(LoggerStorage::open(&snapshot.logger_db_path).map_err(|e| {
            Error::msg(format!(
                "failed to open {}: {e}",
                snapshot.logger_db_path.display()
            ))
        })?);
        let portals_db = Arc::new(PortalsStorage::open(&snapshot.portals_db_path).map_err(|e| {
            Error::msg(format!(
                "failed to open {}: {e}",
                snapshot.portals_db_path.display()
            ))
        })?);
        let runtime = Arc::new(RwLock::new(snapshot));
        let engine = Arc::new(
            Self::new(Arc::clone(&runtime), logger_db, portals_db)
                .map_err(|e| Error::msg(format!("failed to initialize addon engine: {e}")))?,
        );
        Ok((runtime, engine))
    }

    /// Returns a cheap snapshot of active addon config & localization.
    pub fn runtime(&self) -> Arc<AddonsRuntimeSnapshot> {
        Arc::clone(&*self.runtime.read())
    }

    /// Atomically reloads addon YAML config and localization from disk.
    pub fn reload(&self, data_dir: &Path) -> Arc<AddonsRuntimeSnapshot> {
        let fresh = Arc::new(AddonsRuntimeSnapshot::load_from_disk(data_dir));
        *self.runtime.write() = Arc::clone(&fresh);
        let _ = self.portals.reload();
        fresh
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

    // ========================================================================
    // Party Management (Upgrade #6)
    // ========================================================================

    /// Creates a new party led by `leader` (fails if already in a party).
    pub fn create_party(&self, leader: StdUuid) -> std::result::Result<RtpParty, &'static str> {
        if self.member_to_leader.contains_key(&leader) || self.parties.contains_key(&leader) {
            return Err("already_in_party");
        }
        let party = RtpParty {
            leader,
            members: BTreeSet::new(),
        };
        self.parties.insert(leader, party.clone());
        Ok(party)
    }

    /// Sends a 60-second party invite from `leader` to `invitee`.
    pub fn invite_to_party(
        &self,
        leader: StdUuid,
        invitee: StdUuid,
        now_ms: i64,
    ) -> std::result::Result<(), &'static str> {
        if leader == invitee {
            return Err("cannot_invite_self");
        }
        if !self.parties.contains_key(&leader) {
            // Auto-create party for convenience when leader invites directly.
            if self.member_to_leader.contains_key(&leader) {
                return Err("not_leader");
            }
            self.parties.insert(
                leader,
                RtpParty {
                    leader,
                    members: BTreeSet::new(),
                },
            );
        }
        if self.member_to_leader.contains_key(&invitee) || self.parties.contains_key(&invitee) {
            return Err("target_in_party");
        }
        self.pending_invites.insert(
            invitee,
            PartyInvite {
                leader,
                expires_at_ms: now_ms.saturating_add(PARTY_INVITE_TTL_MS),
            },
        );
        Ok(())
    }

    /// Accepts a pending party invite for `invitee`.
    pub fn accept_party_invite(
        &self,
        invitee: StdUuid,
        now_ms: i64,
    ) -> std::result::Result<RtpParty, &'static str> {
        let Some((_, invite)) = self.pending_invites.remove(&invitee) else {
            return Err("no_invite");
        };
        if now_ms > invite.expires_at_ms {
            return Err("invite_expired");
        }
        if self.member_to_leader.contains_key(&invitee) || self.parties.contains_key(&invitee) {
            return Err("already_in_party");
        }
        let Some(mut party) = self.parties.get_mut(&invite.leader) else {
            return Err("party_disbanded");
        };
        party.members.insert(invitee);
        self.member_to_leader.insert(invitee, invite.leader);
        Ok(party.clone())
    }

    /// Removes `player` from their party (disbands if they are the leader).
    pub fn leave_party(&self, player: StdUuid) -> Option<(bool, Vec<StdUuid>)> {
        if let Some((_, party)) = self.parties.remove(&player) {
            let members: Vec<StdUuid> = party.members.into_iter().collect();
            for m in &members {
                self.member_to_leader.remove(m);
            }
            return Some((true, members));
        }
        if let Some((_, leader)) = self.member_to_leader.remove(&player) {
            if let Some(mut party) = self.parties.get_mut(&leader) {
                party.members.remove(&player);
            }
            return Some((false, vec![leader]));
        }
        None
    }

    /// Returns the party containing `player` (whether leader or member).
    pub fn get_party_for_player(&self, player: StdUuid) -> Option<RtpParty> {
        if let Some(p) = self.parties.get(&player) {
            return Some(p.clone());
        }
        let leader = *self.member_to_leader.get(&player)?;
        self.parties.get(&leader).map(|p| p.clone())
    }

    /// Returns `true` if `player` is the leader of an active party.
    pub fn is_party_leader(&self, player: StdUuid) -> bool {
        self.parties.contains_key(&player)
    }

    /// Prunes expired party invitations.
    pub fn prune_expired_invites(&self, now_ms: i64) {
        self.pending_invites
            .retain(|_, inv| now_ms <= inv.expires_at_ms);
    }

    /// Registers a player party directly (used in unit tests).
    pub fn set_party(&self, leader: StdUuid, members: BTreeSet<StdUuid>) {
        for m in &members {
            self.member_to_leader.insert(*m, leader);
        }
        self.parties.insert(leader, RtpParty { leader, members });
    }

    // ========================================================================
    // Direct In-Process RTP Event Handling
    // ========================================================================

    /// Processes a completed RTP event directly across all enabled addons:
    /// Logger -> Flashback -> ExtraCommands -> ExtraEffects -> Parties (±5 block scatter).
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
                    "wildrtp: failed to write addon RTP log for {}: {e}",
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
                soulshale_plugin::info!("wildrtp: {summary}");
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
                        "wildrtp: failed to run post-RTP command '{cmd}': {e}"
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

        // 5. Parties addon (scatter members neatly around leader within ±5 blocks)
        if dispatch_host_effects
            && event.include_party
            && rt.config.parties.enabled
            && let Some(party) = self.parties.get(&event.uuid).map(|p| p.clone())
            && !party.members.is_empty()
            && let Ok(dest_world) = crate::engine::find_world_by_name(&event.to.world)
        {
            let offsets: [(f64, f64); 8] = [
                (2.0, 0.0),
                (-2.0, 0.0),
                (0.0, 2.0),
                (0.0, -2.0),
                (3.0, 3.0),
                (-3.0, 3.0),
                (3.0, -3.0),
                (-3.0, -3.0),
            ];
            for (idx, member) in party.members.into_iter().enumerate() {
                if member == event.uuid {
                    continue;
                }
                let (ox, oz) = offsets[idx % offsets.len()];
                let base_loc = Location {
                    world: dest_world.0,
                    pos: Vec3 {
                        x: event.to.x + ox,
                        y: event.to.y,
                        z: event.to.z + oz,
                    },
                    yaw: event.to.yaw,
                    pitch: event.to.pitch,
                };
                let fallback_loc = Location {
                    world: dest_world.0,
                    pos: Vec3 {
                        x: event.to.x,
                        y: event.to.y,
                        z: event.to.z,
                    },
                    yaw: event.to.yaw,
                    pitch: event.to.pitch,
                };
                let mp = Player::new(abi_uuid(member));
                let target_x = (event.to.x + ox).floor() as i32;
                let target_z = (event.to.z + oz).floor() as i32;
                let target_y = event.to.y.floor() as i32;
                let msg = rt.locale.text("Party.Teleport", &[]);
                let _ = dest_world.request_chunk(
                    target_x.div_euclid(16),
                    target_z.div_euclid(16),
                    true,
                    move |ctx| {
                        let wm = ctx.world(dest_world.0);
                        let safe = find_nearby_safe_y(&wm, target_x, target_y, target_z);
                        let loc = if let Some(sy) = safe {
                            Location {
                                world: dest_world.0,
                                pos: Vec3 {
                                    x: f64::from(target_x) + 0.5,
                                    y: f64::from(sy),
                                    z: f64::from(target_z) + 0.5,
                                },
                                yaw: base_loc.yaw,
                                pitch: base_loc.pitch,
                            }
                        } else {
                            fallback_loc
                        };
                        if mp.move_to(&loc).is_ok() {
                            let _ = mp.send(msg);
                        }
                        Ok(())
                    },
                );
            }
        }
    }

    /// Removes a player from transient caches when they disconnect.
    pub fn on_player_leave(&self, uuid: StdUuid) {
        self.portals.remove_player_state(uuid);
        self.flashback.take(uuid);
        self.pending_invites.remove(&uuid);
        self.leave_party(uuid);
        self.seen_players.remove(&uuid);
    }

    /// Clears all transient in-memory state (called on plugin disable).
    pub fn clear_all(&self) {
        self.parties.clear();
        self.member_to_leader.clear();
        self.pending_invites.clear();
        self.seen_players.clear();
    }

    /// Marks `uuid` as seen during this session and returns `true` if first time.
    pub fn mark_seen(&self, uuid: StdUuid) -> bool {
        self.seen_players.insert(uuid)
    }
}

/// Checks a small ±4 vertical window for a safe landing block near the party leader.
fn find_nearby_safe_y(wm: &soulshale_plugin::WorldMut<'_>, x: i32, base_y: i32, z: i32) -> Option<i32> {
    let blacklist = crate::sampler::BlacklistMatcher::new(&[]);
    for dy in [0, 1, -1, 2, -2, 3, -3, 4, -4] {
        let ground_y = base_y + dy - 1;
        let g = wm
            .block(BlockPos { x, y: ground_y, z })
            .ok()
            .and_then(|b| b.kind().ok())
            .and_then(|k| k.name().ok())?;
        if !blacklist.is_safe_ground(&g) {
            continue;
        }
        let feet = wm
            .block(BlockPos { x, y: ground_y + 1, z })
            .ok()
            .and_then(|b| b.kind().ok())
            .and_then(|k| k.name().ok())?;
        let head = wm
            .block(BlockPos { x, y: ground_y + 2, z })
            .ok()
            .and_then(|b| b.kind().ok())
            .and_then(|k| k.name().ok())?;
        if crate::sampler::is_air_block(&feet) && crate::sampler::is_air_block(&head) {
            return Some(ground_y + 1);
        }
    }
    None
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

/// Checks whether a player is currently tagged in PvP combat (optional soft check via placeholders).
pub fn is_player_in_pvp_combat(raw_uuid: Uuid) -> bool {
    for ph in ["%pvpcontrol_in_combat%", "%pvpmanager_in_combat%"] {
        if let Ok(val) = services::resolve_placeholders(Some(raw_uuid), ph) {
            let norm = val.trim().to_ascii_lowercase();
            if norm == "true" || norm == "yes" || norm == "1" {
                return true;
            }
        }
    }
    false
}

/// Sends lightweight wireframe particles along a portal region's AABB edges to `viewer`.
pub fn spawn_portal_preview(viewer: Uuid, region: &PortalRegion) {
    let p = Player::new(viewer);
    for (x, y, z) in region.sample_border_points(48) {
        let _ = p.particles(
            "minecraft:end_rod",
            Vec3 { x, y, z },
            Vec3 { x: 0.0, y: 0.0, z: 0.0 },
            0.0,
            1,
        );
    }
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
    let world = crate::engine::find_world_by_name(&loc.world)?;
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

/// Consumes 1 Magic RTP Stick from the player's specified hand slot (called ONLY after RTP succeeds).
pub fn consume_magic_stick_in_hand(player: Uuid, hand: u32) {
    let _ = scheduler::run_on(Owner::of_entity(player), 0, move |ctx| {
        let slot_names: &[&str] = if hand == abi::hand::OFF {
            &["weapon.offhand", "offhand"]
        } else {
            &["weapon.mainhand", "mainhand"]
        };
        let entity = ctx.entity(player);
        for slot in slot_names {
            if let Ok(stack) = ctx.player(player).slot(slot)
                && is_magic_stick(&stack)
            {
                let count = stack.count().unwrap_or(1);
                let replacement = if count > 1 {
                    match stack.try_clone() {
                        Ok(next) => {
                            let _ = next.set_count(count - 1);
                            next
                        }
                        Err(_) => return Ok(()),
                    }
                } else {
                    ItemStack::from_handle(abi::item_stack::EMPTY)
                };
                if entity.set_slot(slot, &replacement).is_ok() {
                    break;
                }
            }
        }
        Ok(())
    });
}

/// Registers Soulshale event handlers for Portals, MagicStick, FirstJoin, and Leave cleanup.
pub fn register_handlers(load: &mut Load<WildRtp, soulshale_plugin::Concurrent>) -> Result<()> {
    // 1. FirstJoin auto-RTP & FirstJoin MagicStick grant
    load.on::<event::PlayerJoin>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            let raw_uuid = ev.player();
            let uuid = std_uuid(raw_uuid);
            let first_seen_now = plugin.addons().mark_seen(uuid);
            let played_before = OfflinePlayer::of(raw_uuid)
                .play_times()
                .ok()
                .flatten()
                .is_some_and(|t| t.played_before);
            if played_before || !first_seen_now {
                return Ok(());
            }

            let rt = plugin.addons().runtime();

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

            // Trigger FirstJoin auto-RTP directly in-process if enabled
            if rt.config.first_join.enabled {
                let target_world = rt.config.first_join.world.clone();
                let bypass_cooldown = rt.config.first_join.bypass_cooldown;
                let bypass_cost = rt.config.first_join.bypass_cost;
                let delay = rt.config.first_join.delay_ticks.max(1);
                let rt_h = plugin.runtime_handle();
                let st_h = Arc::clone(plugin.storage());
                let act_h = Arc::clone(plugin.active());
                let svc_h = Arc::clone(plugin.service_state());
                let add_h = Arc::clone(plugin.addons());
                let _ = scheduler::run_on(Owner::Global, delay, move |_task_ctx| {
                    let req = RtpRequest {
                        player: uuid,
                        target_world: (!target_world.is_empty()).then_some(target_world),
                        biomes: Vec::new(),
                        location_name: None,
                        bypass_cooldown,
                        bypass_delay: true,
                        bypass_cost,
                        initiator: None,
                        consume_stick_hand: None,
                        include_party: false,
                    };
                    start_rtp_detached(rt_h, st_h, act_h, svc_h, add_h, req);
                    Ok(())
                });
            }
            Ok(())
        })?;

    // 2. PlayerLeave cleanup (Portals, Flashback, Parties, Invites, Seen)
    load.on::<event::PlayerLeave>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            plugin.addons().on_player_leave(std_uuid(ev.player()));
            Ok(())
        })?;

    // 3. Portals movement detection (with PvP combat-tag guard!)
    load.on::<event::PlayerMove>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let rt = plugin.addons().runtime();
            if !rt.config.portals.enabled || plugin.addons().portals().is_empty() {
                return Ok(());
            }
            let from = ev.from();
            let to = ev.to();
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
                .addons()
                .portals()
                .find_at(&world_name, to.pos.x, to.pos.y, to.pos.z)
            else {
                return Ok(());
            };
            let raw_uuid = ev.player();
            let uuid = std_uuid(raw_uuid);
            let now_ms = now_epoch_ms();
            if !plugin.addons().portals().try_acquire_trigger(
                uuid,
                rt.config.portals.trigger_cooldown_ms,
                now_ms,
            ) {
                return Ok(());
            }
            if is_player_in_pvp_combat(raw_uuid) {
                let _ = Player::new(raw_uuid)
                    .send(render_text("&cKhông thể dùng cổng RTP khi đang trong giao tranh PvP!"));
                return Ok(());
            }
            let target_world = if portal.target_world.is_empty() {
                world_name
            } else {
                portal.target_world
            };
            let req = RtpRequest {
                player: uuid,
                target_world: Some(target_world),
                biomes: Vec::new(),
                location_name: None,
                bypass_cooldown: rt.config.portals.ignore_cooldown,
                bypass_delay: rt.config.portals.ignore_delay,
                bypass_cost: false,
                initiator: None,
                consume_stick_hand: None,
                include_party: true,
            };
            start_rtp_detached(
                plugin.runtime_handle(),
                Arc::clone(plugin.storage()),
                Arc::clone(plugin.active()),
                Arc::clone(plugin.service_state()),
                Arc::clone(plugin.addons()),
                req,
            );
            Ok(())
        })?;

    // 4. MagicStick right-click handler (deferred consume ONLY after RTP succeeds!)
    load.on::<event::PlayerInteract>()
        .priority(Priority::NORMAL)
        .handle(|plugin, _ctx, ev| {
            let action = ev.action();
            if action != abi::events::interact::USE_ITEM
                && action != abi::events::interact::USE_ON_BLOCK
            {
                return Ok(());
            }
            let rt = plugin.addons().runtime();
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
            let consume_hand = rt.config.magic_stick.take.then_some(ev.hand());
            let req = RtpRequest {
                player: uuid,
                target_world: (!world_name.is_empty()).then_some(world_name),
                biomes: Vec::new(),
                location_name: None,
                bypass_cooldown: false,
                bypass_delay: false,
                bypass_cost: false,
                initiator: None,
                consume_stick_hand: consume_hand,
                include_party: true,
            };
            start_rtp_detached(
                plugin.runtime_handle(),
                Arc::clone(plugin.storage()),
                Arc::clone(plugin.active()),
                Arc::clone(plugin.service_state()),
                Arc::clone(plugin.addons()),
                req,
            );
            Ok(())
        })?;

    Ok(())
}

/// Starts the 1-second periodic task that drives Flashback ActionBar countdowns, threshold
/// warnings, expirations, and expired party invite cleanup.
pub fn start_addon_ticker(plugin: &WildRtp) -> Result<scheduler::TaskId> {
    let engine = Arc::clone(plugin.addons());
    scheduler::every(Owner::Global, 20, 20, move |_ctx| {
        let now_ms = now_epoch_ms();
        engine.prune_expired_invites(now_ms);
        let rt = engine.runtime();
        if !rt.config.flashback.enabled || engine.flashback().active_count() == 0 {
            return Ok(());
        }
        // Live ActionBar countdown for every active flashback player.
        for uuid in engine.flashback().active_uuids() {
            if let Some(rem) = engine.flashback().remaining_secs(uuid, now_ms) {
                let _ = Player::new(abi_uuid(uuid))
                    .action_bar(render_text(&format_actionbar_countdown(rem)));
            }
        }
        let actions = engine
            .flashback()
            .poll_tick(&rt.config.flashback.warnings, now_ms);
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
