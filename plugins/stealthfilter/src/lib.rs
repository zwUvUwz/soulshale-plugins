//! `stealthfilter` — 1:1 production native Rust replacement for `StealthGuard 1.5.0`
//! with ZERO `ProtocolLib` and ZERO Netty JVM tax.
//!
//! Subsystems:
//! - Direct YAML reader/writer for `../StealthGuard/config.yml` & `data.yml` (fallback `data_dir()`).
//! - Lock-free `DashMap` asymmetric visibility matrix (`hide`, `all-hidden`, `blind`, `bypass`).
//! - Native Soulshale player hiding (`PlayerView::hide_entity` / `list_player`) + native network
//!   packet filters (`soulshale_plugin::network::listen`) suppressing sounds, particles, entity
//!   updates, and tablist entries emitted by hidden players ONLY for viewers who cannot see them.
//! - Trap-safety & grief mitigation engine (`ITrapSafetyManager` 1:1) + hidden-player trigger guards.
//! - Full StealthGuard command & alias suite + 54-slot Chest GUI via `abi_support::OpenMenuTracker`.
//! - Exported `stealthfilter.v1` C-ABI service via `abi_support::service::provide`.

pub mod commands;
pub mod config;
pub mod gui;
pub mod matrix;
pub mod packet_filter;
pub mod service;
pub mod trap_safety;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use abi_support::i18n::I18n;
use abi_support::menu::OpenMenuTracker;
use parking_lot::RwLock;
use soulshale_plugin::abi::events::interact;
use soulshale_plugin::prelude::*;

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

use crate::commands::{PERM_BYPASS, PERM_SEE};
use crate::config::{StealthConfig, legacy_to_minimessage};
use crate::gui::GuiSession;
use crate::matrix::{CommandInterception, StealthMatrix};
use crate::packet_filter::{ProtocolFlags, SpatialRegistry};
use crate::service::StealthServiceState;
use crate::trap_safety::{HazardType, TrapSafetyEngine};

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "stealthfilter";

/// Main concurrent plugin state for `stealthfilter`.
#[derive(Debug)]
pub struct StealthFilter {
    data_dir: PathBuf,
    storage_dir: RwLock<PathBuf>,
    data_path: RwLock<PathBuf>,
    config: Arc<RwLock<StealthConfig>>,
    proto_flags: Arc<ProtocolFlags>,
    /// Multi-language catalog (`lang/en.yml`, `lang/vi.yml`).
    pub i18n: Arc<I18n>,
    /// Lock-free asymmetric visibility matrix.
    pub matrix: Arc<StealthMatrix>,
    /// Lock-free spatial position & action registry for network-thread packet attribution.
    pub spatial: Arc<SpatialRegistry>,
    /// Trap-safety & grief mitigation engine.
    pub trap_safety: Arc<TrapSafetyEngine>,
    /// Per-player open Chest GUI session tracker.
    pub gui_menus: Arc<OpenMenuTracker<GuiSession>>,
    /// Handle to the periodic ghost-trap cleanup task (cancelled on `disable()`).
    cleanup_task: parking_lot::Mutex<Option<scheduler::TaskId>>,
    /// Number of hooked native packet channels.
    hooked_packets: usize,
    /// Load warnings captured during startup.
    load_warnings: Vec<String>,
}

impl StealthFilter {
    /// Returns a cheap cloned snapshot of the active [`StealthConfig`].
    pub fn config(&self) -> StealthConfig {
        self.config.read().clone()
    }

    /// Hot-reloads `config.yml` and `data.yml` from disk and re-syncs all online players.
    pub fn reload_from_disk(&self) -> Vec<String> {
        let loaded = config::load_from_disk(&self.data_dir);
        *self.storage_dir.write() = loaded.storage_dir;
        *self.data_path.write() = loaded.data_path;
        self.matrix.set_enabled(loaded.config.visibility.enabled);
        self.matrix.load_from_data(&loaded.data.visibility);
        self.trap_safety.apply_config(&loaded.config.trap_safety);
        self.trap_safety.load_data(&loaded.data.trap_safety);
        self.proto_flags.update(loaded.config.visibility.protocol);
        *self.config.write() = loaded.config;
        self.i18n.reload();
        self.matrix.schedule_sync_all(0);
        loaded.warnings
    }

    /// Persists current visibility rules and trap-safety rosters atomically to `data.yml`.
    pub fn persist_data(&self) {
        let path = self.data_path.read().clone();
        let data = self
            .matrix
            .export_full_data(self.trap_safety.export_data());
        if let Err(err) = config::save_data_atomic(&path, &data) {
            soulshale_plugin::warn!(
                "{PLUGIN_ID}: failed to save {}: {err}",
                path.display()
            );
        }
    }

    /// Persists `data.yml` and schedules full online player visibility re-synchronization.
    pub fn persist_and_sync_all(&self) {
        self.persist_data();
        self.matrix.schedule_sync_all(0);
    }

    /// Persists `data.yml` and schedules visibility sync for one player.
    pub fn persist_and_sync_player(&self, player: Uuid) {
        self.persist_data();
        self.matrix.schedule_sync_player(player, 0);
    }

    fn resolve_network_id(ctx: &Ctx<'_>, player: Uuid) -> Option<i32> {
        ctx.entity(player)
            .get(prop::NETWORK_ID)
            .ok()
            .and_then(|v| match v {
                Value::Int(id) => i32::try_from(id).ok(),
                _ => None,
            })
    }

    fn player_has_bypass(player: Uuid) -> bool {
        let p = Player::new(player);
        p.has_permission(PERM_BYPASS).unwrap_or(false)
            || p.has_permission(PERM_SEE).unwrap_or(false)
    }
}

impl ConcurrentPlugin for StealthFilter {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/stealthfilter"));
        let loaded = config::load_from_disk(&data_dir);
        let i18n = Arc::new(I18n::load(&data_dir, "vi", &[("en", EN_YML), ("vi", VI_YML)]));

        let matrix = Arc::new(StealthMatrix::new(loaded.config.visibility.enabled));
        matrix.load_from_data(&loaded.data.visibility);

        let trap_safety = Arc::new(TrapSafetyEngine::from_config(&loaded.config.trap_safety));
        trap_safety.load_data(&loaded.data.trap_safety);

        let spatial = Arc::new(SpatialRegistry::new());
        let proto_flags = Arc::new(ProtocolFlags::from_config(loaded.config.visibility.protocol));
        let config_arc = Arc::new(RwLock::new(loaded.config));

        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        gui::register_events(load)?;
        register_lifecycle_and_safety_events(load)?;

        let hooked_packets = packet_filter::register_packet_listeners(
            Arc::clone(&matrix),
            Arc::clone(&spatial),
            Arc::clone(&config_arc),
            Arc::clone(&proto_flags),
        )?;

        let data_path_arc = Arc::new(RwLock::new(loaded.data_path.clone()));
        let persist_matrix = Arc::clone(&matrix);
        let persist_ts = Arc::clone(&trap_safety);
        let persist_path = Arc::clone(&data_path_arc);
        let sync_matrix = Arc::clone(&matrix);

        service::set_global_state(Arc::new(StealthServiceState {
            matrix: Arc::clone(&matrix),
            on_mutate: Some(Arc::new(move || {
                let p = persist_path.read().clone();
                let snapshot = persist_matrix.export_full_data(persist_ts.export_data());
                let _ = config::save_data_atomic(&p, &snapshot);
                sync_matrix.schedule_sync_all(0);
            })),
        }));
        service::provide()?;

        Ok(Self {
            data_dir,
            storage_dir: RwLock::new(loaded.storage_dir),
            data_path: RwLock::new(loaded.data_path),
            config: config_arc,
            proto_flags,
            i18n,
            matrix,
            spatial,
            trap_safety,
            gui_menus: Arc::new(OpenMenuTracker::new()),
            cleanup_task: parking_lot::Mutex::new(None),
            hooked_packets,
            load_warnings: loaded.warnings,
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        register_permission_meta();
        for warn in &self.load_warnings {
            soulshale_plugin::warn!("{PLUGIN_ID}: {warn}");
        }

        // Schedule periodic ghost-trap cleanup task.
        let interval = self
            .config()
            .trap_safety
            .ghost_cleanup_interval_ticks
            .max(200);
        let ts = Arc::clone(&self.trap_safety);
        if let Ok(task_id) = scheduler::every(Owner::Background, interval, interval, move |_| {
            let _ = ts.clean_stale_hazards(Duration::from_secs(300));
            Ok(())
        }) {
            *self.cleanup_task.lock() = Some(task_id);
        }

        let dir = self.storage_dir.read().clone();
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, pairs={}, all_hidden={}, blind={}, packet_hooks={}, service={})",
            env!("CARGO_PKG_VERSION"),
            dir.display(),
            self.matrix.list_pairs().len(),
            self.matrix.list_all_hidden().len(),
            self.matrix.list_blinded().len(),
            self.hooked_packets,
            service::SERVICE_STEALTHFILTER_V1,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        if let Some(task) = self.cleanup_task.lock().take() {
            let _ = task.cancel();
        }
        self.persist_data();
        let _ = service::withdraw();
        service::clear_global_state();
        self.gui_menus.clear();
        Ok(())
    }
}

fn register_lifecycle_and_safety_events(
    load: &mut Load<StealthFilter, soulshale_plugin::Concurrent>,
) -> Result<()> {
    // 1. PlayerJoin: register identity, entity ID, spatial pos, suppress join msg if globally hidden, delayed sync.
    load.on::<event::PlayerJoin>()
        .priority(Priority::HIGH)
        .handle(|plugin, ctx, e| {
            let uuid = e.player();
            let name = e.name();
            let net_id = StealthFilter::resolve_network_id(ctx, uuid);
            let has_bypass = StealthFilter::player_has_bypass(uuid);
            plugin
                .matrix
                .register_online_player(uuid, name, net_id, has_bypass);

            if let Ok(loc) = ctx.entity(uuid).location() {
                plugin.spatial.update_position(uuid, e.world(), loc.pos);
            }
            if plugin.matrix.is_enabled() && plugin.matrix.is_hidden_from_all_uuid(uuid) {
                e.set_message(&Text::plain(""));
            }

            let delay = plugin.config().visibility.lifecycle.join_sync_delay_ticks;
            plugin.matrix.schedule_sync_player(uuid, delay);
            Ok(())
        })?;

    // 2. PlayerLeave: suppress quit message if globally hidden, clean up transient session state.
    load.on::<event::PlayerLeave>()
        .priority(Priority::HIGH)
        .handle(|plugin, _ctx, e| {
            let uuid = e.player();
            if plugin.matrix.is_enabled() && plugin.matrix.is_hidden_from_all_uuid(uuid) {
                e.set_message(&Text::plain(""));
            }
            plugin.gui_menus.close(uuid);
            plugin.spatial.remove(uuid);
            plugin.matrix.unregister_online_player(uuid);
            Ok(())
        })?;

    // 3. PlayerRespawn: refresh entity ID and re-apply visibility rules after configured delay.
    load.on::<event::PlayerRespawn>().handle(|plugin, ctx, e| {
        let uuid = e.player();
        if let Some(net_id) = StealthFilter::resolve_network_id(ctx, uuid) {
            plugin.matrix.update_entity_id(uuid, net_id);
        }
        let delay = plugin.config().visibility.lifecycle.respawn_sync_delay_ticks;
        plugin.matrix.schedule_sync_player(uuid, delay);
        Ok(())
    })?;

    // 4. PlayerChangeWorld: update spatial world and re-apply visibility rules after configured delay.
    load.on::<event::PlayerChangeWorld>()
        .handle(|plugin, ctx, e| {
            let uuid = e.player();
            if let Some(net_id) = StealthFilter::resolve_network_id(ctx, uuid) {
                plugin.matrix.update_entity_id(uuid, net_id);
            }
            if let Ok(loc) = ctx.entity(uuid).location() {
                plugin.spatial.update_position(uuid, loc.world, loc.pos);
            }
            let delay = plugin
                .config()
                .visibility
                .lifecycle
                .world_change_sync_delay_ticks;
            plugin.matrix.schedule_sync_player(uuid, delay);
            Ok(())
        })?;

    // 5. PlayerMove: keep spatial registry fresh for zero-latency sound/particle attribution.
    load.on::<event::PlayerMove>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, e| {
            let from = e.from();
            let to = e.to();
            if from.world.index == to.world.index
                && from.world.generation == to.world.generation
                && (from.pos.x - to.pos.x).abs() < 0.05
                && (from.pos.y - to.pos.y).abs() < 0.05
                && (from.pos.z - to.pos.z).abs() < 0.05
            {
                return Ok(());
            }
            plugin.spatial.update_position(e.player(), to.world, to.pos);
            Ok(())
        })?;

    // 6. PlayerCommand: config-driven command stealth interception (`/msg`, `/tpa`, `/cmi ...`, `/r`).
    load.on::<event::PlayerCommand>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, e| {
            let cfg = plugin.config();
            let executor = e.player();
            let has_bypass = StealthFilter::player_has_bypass(executor);
            if let CommandInterception::Block { .. } = plugin.matrix.evaluate_command_interception(
                executor,
                e.name(),
                has_bypass,
                e.text(),
                &cfg.intercepted_commands,
            ) {
                e.cancel();
                let spoof = legacy_to_minimessage(&cfg.messages.player_not_found);
                let _ = Player::new(executor).send(Text::mini(&spoof));
            }
            Ok(())
        })?;

    // 7. TabComplete: strip hidden player names from tab-completion suggestions.
    load.on::<event::TabComplete>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, e| {
            if !plugin.matrix.is_enabled() {
                return Ok(());
            }
            let viewer = e.player();
            if StealthFilter::player_has_bypass(viewer) || plugin.matrix.is_bypassing(viewer) {
                return Ok(());
            }
            let Some(viewer_name) = plugin.matrix.name_for_uuid(viewer) else {
                return Ok(());
            };
            let suggestions = e.suggestions();
            if suggestions.is_empty() {
                return Ok(());
            }
            let mut filtered = Vec::with_capacity(suggestions.len());
            let mut removed = false;
            for s in suggestions {
                if !plugin.matrix.can_see_name(&viewer_name, s, false) {
                    removed = true;
                    continue;
                }
                filtered.push(s);
            }
            if removed && let Ok(json) = serde_json::to_string(&filtered) {
                e.set_suggestions(&Text::plain(&json));
            }
            Ok(())
        })?;

    // 8. PlayerInteract: record spatial action + prevent hidden players from tripping physical traps
    //    (pressure plates, tripwires, farmland) when `suppress-hidden-triggers` is enabled.
    load.on::<event::PlayerInteract>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, ctx, e| {
            let player = e.player();
            if e.action() == interact::PHYSICAL
                && plugin
                    .trap_safety
                    .should_suppress_hidden_trigger(&plugin.matrix, player)
            {
                e.cancel();
                return Ok(());
            }
            if let Ok(loc) = ctx.entity(player).location() {
                let p = e.pos();
                let action_pos = Vec3 {
                    x: f64::from(p.x) + 0.5,
                    y: f64::from(p.y) + 0.5,
                    z: f64::from(p.z) + 0.5,
                };
                plugin
                    .spatial
                    .record_action(player, e.world(), loc.pos, Some(action_pos));
            }
            Ok(())
        })?;

    // 9. EntityPickupItem: prevent hidden players from leaking position via disappearing items.
    load.on::<event::EntityPickupItem>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, e| {
            if plugin
                .trap_safety
                .should_suppress_hidden_trigger(&plugin.matrix, e.entity())
            {
                e.cancel();
            }
            Ok(())
        })?;

    // 10. EntityTarget: prevent mobs from targeting globally hidden players.
    load.on::<event::EntityTarget>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, e| {
            let target = e.target();
            if !target.is_nil()
                && plugin.matrix.is_enabled()
                && plugin.matrix.is_hidden_from_all_uuid(target)
            {
                e.cancel();
            }
            Ok(())
        })?;

    // 11. BlockPlace / BlockBreak / BlockIgnite: track griefer hazards & spatial action attribution.
    load.on::<event::BlockPlace>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, ctx, e| {
            let player = e.player();
            let pos = e.pos();
            if let Ok(loc) = ctx.entity(player).location() {
                plugin.spatial.record_action(
                    player,
                    e.world(),
                    loc.pos,
                    Some(Vec3 {
                        x: f64::from(pos.x) + 0.5,
                        y: f64::from(pos.y) + 0.5,
                        z: f64::from(pos.z) + 0.5,
                    }),
                );
            }
            if plugin.trap_safety.is_enabled()
                && let Some(name) = plugin.matrix.name_for_uuid(player)
                && plugin.trap_safety.is_griefer(&name)
                && let Ok(block_state) = ctx.world(e.world()).block(pos)
                && let Ok(key) = block_state.kind()
                && let Ok(key_name) = key.name()
                && let Some(kind) = HazardType::from_block_key(&key_name)
            {
                plugin.trap_safety.record_hazard(e.world(), pos, player, kind);
            }
            Ok(())
        })?;

    load.on::<event::BlockBreak>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, ctx, e| {
            let pos = e.pos();
            plugin.trap_safety.remove_hazard(e.world(), pos);
            let player = e.player();
            if let Ok(loc) = ctx.entity(player).location() {
                plugin.spatial.record_action(
                    player,
                    e.world(),
                    loc.pos,
                    Some(Vec3 {
                        x: f64::from(pos.x) + 0.5,
                        y: f64::from(pos.y) + 0.5,
                        z: f64::from(pos.z) + 0.5,
                    }),
                );
            }
            Ok(())
        })?;

    load.on::<event::BlockIgnite>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, e| {
            let player = e.player();
            if !player.is_nil()
                && plugin.trap_safety.is_enabled()
                && let Some(name) = plugin.matrix.name_for_uuid(player)
                && plugin.trap_safety.is_griefer(&name)
            {
                plugin
                    .trap_safety
                    .record_hazard(e.world(), e.pos(), player, HazardType::Fire);
            }
            Ok(())
        })?;

    // 12. EntityExplode / BlockBurn / BlockSpread: trap-safety block destruction mitigation.
    load.on::<event::EntityExplode>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, e| {
            let cfg = plugin.config().trap_safety;
            if !plugin.trap_safety.is_enabled() || !plugin.trap_safety.no_block_damage() {
                return Ok(());
            }
            if plugin.trap_safety.is_hazard_near(
                e.world(),
                e.center(),
                cfg.radius.explosion_block,
                &[
                    HazardType::Tnt,
                    HazardType::RespawnAnchor,
                    HazardType::EndCrystal,
                ],
            ) {
                e.destroy().fill(0);
            }
            Ok(())
        })?;

    load.on::<event::BlockBurn>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, e| {
            let cfg = plugin.config().trap_safety;
            let p = e.pos();
            let center = Vec3 {
                x: f64::from(p.x) + 0.5,
                y: f64::from(p.y) + 0.5,
                z: f64::from(p.z) + 0.5,
            };
            if plugin.trap_safety.is_hazard_near(
                e.world(),
                center,
                cfg.radius.fire_burn,
                &[HazardType::Fire, HazardType::Lava],
            ) {
                e.cancel();
            }
            Ok(())
        })?;

    load.on::<event::BlockSpread>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, e| {
            let cfg = plugin.config().trap_safety;
            let p = e.pos();
            let center = Vec3 {
                x: f64::from(p.x) + 0.5,
                y: f64::from(p.y) + 0.5,
                z: f64::from(p.z) + 0.5,
            };
            if plugin.trap_safety.is_hazard_near(
                e.world(),
                center,
                cfg.radius.fire_spread,
                &[HazardType::Fire, HazardType::Lava],
            ) {
                e.cancel();
            }
            Ok(())
        })?;

    // 13. EntityDamage: PvP combat tag tracking + trap-safety victim protection.
    load.on::<event::EntityDamage>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, ctx, e| {
            let victim = e.entity();
            let Some(victim_name) = plugin.matrix.name_for_uuid(victim) else {
                return Ok(());
            };
            let attacker = e.attacker();
            let attacker_name = if attacker.is_nil() {
                None
            } else {
                plugin.matrix.name_for_uuid(attacker)
            };

            // Check trap-safety protection before tagging combat.
            let cfg = plugin.config().trap_safety;
            let dmg_key = Key::from_raw(e.damage_type())
                .name()
                .unwrap_or_default();
            if let Ok(loc) = ctx.entity(victim).location()
                && plugin.trap_safety.should_cancel_player_damage(
                    &victim_name,
                    attacker_name.as_deref(),
                    &dmg_key,
                    e.world(),
                    loc.pos,
                    &cfg,
                )
            {
                e.cancel();
                return Ok(());
            }

            // Record PvP combat tag for both players.
            if attacker_name.is_some() {
                plugin.matrix.tag_combat(victim);
                plugin.matrix.tag_combat(attacker);
            }
            Ok(())
        })?;

    Ok(())
}

soulshale_plugin::export_plugin!(concurrent StealthFilter);


/// Submits permission metadata to `permcore.meta.v1` when available.
pub(crate) fn register_permission_meta() {
    const META: &[(&str, &str, &str, &str, u32)] = &[
        ("stealthguard.user", "Quyền người chơi cơ bản dùng StealthFilter", "Basic player access to StealthFilter", "/hide", 1),
        ("stealthguard.user.all", "Ẩn/hiện toàn bộ người chơi (tùy chọn nâng cao)", "Hide/show all players (advanced)", "/hide", 0),
        ("stealthguard.admin", "Quản trị toàn bộ StealthFilter", "Administer StealthFilter", "/sf", 2),
        ("stealthguard.bypass", "Bỏ qua hiệu ứng ẩn/mù của StealthFilter", "Bypass StealthFilter hide/blind effects", "/sf", 2),
        ("stealthguard.see", "Nhìn thấy người chơi đang bị ẩn", "See hidden players", "/sf", 2),
        ("stealthguard.command.hide", "Sử dụng lệnh ẩn người chơi", "Use the hide command", "/hide", 2),
        ("stealthguard.command.blind", "Sử dụng lệnh làm mù người chơi", "Use the blind command", "/blind", 2),
        ("stealthguard.command.show", "Sử dụng lệnh hiện lại người chơi", "Use the show command", "/show", 2),
        ("stealthguard.command.unblind", "Sử dụng lệnh bỏ mù người chơi", "Use the unblind command", "/unblind", 2),
        ("stealthguard.command.hidelist", "Xem danh sách đang ẩn", "View hidden players list", "/hidelist", 2),
        ("stealthguard.command.hidemenu", "Mở menu quản lý ẩn người chơi", "Open hide management menu", "/hidemenu", 2),
        ("stealthguard.command.trapsafety", "Bật/tắt chế độ an toàn bẫy", "Toggle trap safety mode", "/trapsafety", 2),
        ("stealthguard.command.reload", "Tải lại cấu hình StealthFilter", "Reload StealthFilter configuration", "/sf reload", 2),
    ];
    for &(node, desc_vi, desc_en, command, default_val) in META {
        abi_support::perms::register_perm_meta(node, desc_vi, desc_en, command, default_val);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_id_and_service_constants_match() {
        assert_eq!(PLUGIN_ID, "stealthfilter");
        assert_eq!(service::SERVICE_STEALTHFILTER_V1, "stealthfilter.v1");
        assert_eq!(commands::PERM_BYPASS, "stealthguard.bypass");
        assert_eq!(commands::PERM_SEE, "stealthguard.see");
    }
}
