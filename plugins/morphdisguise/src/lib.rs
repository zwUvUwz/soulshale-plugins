//! `morphdisguise` — native Rust plugin inspired by `LibsDisguises`
//! with ZERO `packetevents` dependency.
//!
//! Subsystems:
//! - Direct compatibility reader/writer for sibling `../LibsDisguises/` (fallback `data_dir()`):
//!  `configs/libsdisguises.yml`, `configs/disguises.yml`, `configs/self_disguise.yml`,
//!  `configs/sounds.yml`, `configs/commands.yml`, `internal/preferences.json`,
//!  and `Translations/disguises.yml`.
//! - Thread-safe `DisguiseRegistry` covering `MobDisguise`, `PlayerDisguise`, and `MiscDisguise`
//!  with full option/flag parsing, preset expansion, expiry timers, and self-disguise toggles.
//! - Native Soulshale outbound PLAY packet hook (`soulshale_plugin::network::listen`) rewriting
//!  `add_entity`, `set_entity_data`, `set_equipment`, and `sound_entity`.
//! - Complete LibsDisguises command suite & `libsdisguises.*` permission nodes.
//! - Exported `morphdisguise.v1` C-ABI service via `abi_support::service::provide`.

pub mod commands;
pub mod config;
pub mod custom;
pub mod disguise;
pub mod packet_hook;
pub mod service;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use parking_lot::{Mutex, RwLock};
use soulshale_plugin::prelude::*;
use soulshale_plugin::scheduler::TaskId;
use soulshale_plugin::view::TabEntry;
use soulshale_plugin::BlockState;

use crate::commands::{PendingEntityAction, PendingEntityQueue};
use crate::config::{MorphConfig, UserPreferences};
use crate::disguise::{DisguiseCategory, DisguiseRegistry, DisguiseSpec};
use crate::service::MorphServiceState;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "morphdisguise";

/// Main concurrent plugin state for `morphdisguise`.
#[derive(Debug)]
pub struct MorphDisguise {
    data_dir: PathBuf,
    storage_dir: RwLock<PathBuf>,
    preferences_path: RwLock<PathBuf>,
    config: Arc<RwLock<Arc<MorphConfig>>>,
    /// Lock-free disguise registry.
    pub registry: Arc<DisguiseRegistry>,
    /// Per-player pending `/disguiseentity` / `/undisguiseentity` click queue.
    pub pending_entities: Arc<PendingEntityQueue>,
    /// Number of successfully hooked outbound packet channels.
    pub hooked_packets: usize,
    sweep_task: Mutex<Option<TaskId>>,
    load_warnings: Vec<String>,
}

impl MorphDisguise {
    /// Returns a cheap `Arc` snapshot of the active [`MorphConfig`].
    pub fn config(&self) -> Arc<MorphConfig> {
        Arc::clone(&self.config.read())
    }

    /// Returns a printable display path for the active storage directory.
    pub fn storage_dir_display(&self) -> String {
        self.storage_dir.read().display().to_string()
    }

    /// Returns this plugin's own data directory path.
    pub fn data_dir(&self) -> &std::path::Path {
        &self.data_dir
    }

    /// Hot-reloads all LibsDisguises-compatible config files from disk.
    pub fn reload_from_disk(&self) -> Vec<String> {
        let loaded = config::load_from_disk(&self.data_dir);
        *self.storage_dir.write() = loaded.storage_dir;
        *self.preferences_path.write() = loaded.preferences_path;
        self.registry
            .set_default_view_self(loaded.config.self_disguise.view_self_disguises_default);
        self.registry
            .load_presets(loaded.config.presets.clone(), loaded.config.preset_names.clone());
        self.registry.load_preferences(
            &loaded.config.preferences.selfdisguise,
            &loaded.config.preferences.notifybar,
        );
        *self.config.write() = Arc::new(loaded.config);
        loaded.warnings
    }

    /// Persists user self-disguise / notify-bar preferences atomically to `internal/preferences.json`.
    pub fn persist_preferences(&self) {
        let (selfdisguise, notifybar) = self.registry.export_preferences();
        let prefs = UserPreferences {
            selfdisguise,
            notifybar,
        };
        let path = self.preferences_path.read().clone();
        if let Err(err) = config::save_preferences_atomic(&path, &prefs) {
            soulshale_plugin::warn!("{PLUGIN_ID}: failed to save {}: {err}", path.display());
        }
    }

    pub(crate) fn resolve_network_id(ctx: &Ctx<'_>, entity: Uuid) -> Option<i32> {
        ctx.entity(entity)
            .get(prop::NETWORK_ID)
            .ok()
            .and_then(|v| match v {
                Value::Int(id) => i32::try_from(id).ok(),
                _ => None,
            })
    }

    fn player_has_seethrough(cfg: &MorphConfig, player: Uuid) -> bool {
        let perm = cfg.runtime.name_tag.seethrough_permission.trim();
        if perm.is_empty() {
            return false;
        }
        Player::new(player).has_permission(perm).unwrap_or(false)
    }

    /// Optional runtime bridge to `nametagdisplay.v1` (e.g. `tablistpro`).
    /// - When `use_name_tag_display_service` is `true`, calls `set_hidden(target, hidden)`.
    /// - When `refresh_name_tag_service_on_change` is `true`, calls `refresh_player(target)` so
    ///  per-viewer nametag visibility updates immediately instead of waiting for the next tick.
    pub(crate) fn notify_nametag_service(cfg: &MorphConfig, target: Uuid, disguised: bool) {
        if !cfg.runtime.name_tag.use_name_tag_display_service
            && !cfg.runtime.name_tag.refresh_name_tag_service_on_change
        {
            return;
        }
        #[repr(C)]
        struct NameTagDisplayTableV1 {
            header: abi_support::service::ServiceHeader,
            set_hidden: extern "C" fn(player: Uuid, hidden: soulshale_abi::Bool) -> soulshale_abi::Status,
            is_hidden: extern "C" fn(player: Uuid, out_hidden: *mut soulshale_abi::Bool) -> soulshale_abi::Status,
            refresh_player: extern "C" fn(player: Uuid) -> soulshale_abi::Status,
        }
        // SAFETY: Leading fields match `nametagdisplay.v1` (`ServiceHeader` at offset 0 + `set_hidden`/`is_hidden`/`refresh_player`).
        unsafe impl abi_support::service::ServiceTable for NameTagDisplayTableV1 {
            const NAME: &'static str = "nametagdisplay.v1";
            const VERSION: u32 = 1;
            fn header(&self) -> &abi_support::service::ServiceHeader {
                &self.header
            }
        }
        let Ok(Some(table)) = abi_support::service::find::<NameTagDisplayTableV1>() else {
            return;
        };
        if cfg.runtime.name_tag.use_name_tag_display_service {
            let hide = disguised && cfg.runtime.name_tag.hide_when_disguised;
            let _ = (table.set_hidden)(target, soulshale_abi::Bool::from(hide));
        }
        if cfg.runtime.name_tag.refresh_name_tag_service_on_change {
            let _ = (table.refresh_player)(target);
        }
    }

    /// Cleans up any synthetic player-disguise tab entry from the previous disguise.
    pub(crate) fn cleanup_tab_entry(old: Option<&DisguiseSpec>) {
        if let Some(prev) = old
            && prev.category == DisguiseCategory::Player
        {
            let _ = TabEntry::remove_everywhere(prev.disguise_uuid);
        }
    }

    /// Ensures viewers know about a `PlayerDisguise`'s synthetic UUID so the client does not
    /// silently drop `add_entity(minecraft:player, uuid=disguise_uuid)`.
    pub(crate) fn ensure_player_disguise_tab_entry(cfg: &MorphConfig, spec: &DisguiseSpec) {
        if spec.category != DisguiseCategory::Player || !cfg.main.unique_player_uuid {
            return;
        }
        let Some(name) = spec.player_name.as_deref() else {
            return;
        };
        let short_name: String = name.chars().take(16).collect();
        let entry = TabEntry::new(spec.disguise_uuid, &short_name).listed(false);
        if let Err(err) = entry.show_everyone() {
            soulshale_plugin::debug!("{PLUGIN_ID}: tab_entry failed for {short_name}: {err}");
        }
    }

    /// Forces online viewers (other than `target`) to despawn and respawn `target` so the
    /// `add_entity` / `set_entity_data` / `set_equipment` packet hooks re-run immediately.
    /// Refreshes each viewer's cached `seethrough` permission first so runtime `op`/`deop` applies.
    pub(crate) fn resync_entity_for_viewers(&self, target: Uuid) {
        let cfg = self.config();
        Self::resync_entity_for_viewers_static(&self.registry, &cfg, target);
    }

    pub(crate) fn resync_entity_for_viewers_static(
        registry: &Arc<DisguiseRegistry>,
        cfg: &MorphConfig,
        target: Uuid,
    ) {
        let Ok(online) = Player::online() else {
            return;
        };
        for viewer in online {
            let viewer_uuid = viewer.uuid();
            if viewer_uuid.to_u128() == target.to_u128() {
                continue;
            }
            registry
                .set_seethrough(viewer_uuid, Self::player_has_seethrough(cfg, viewer_uuid));
            if let Err(err) = scheduler::run_on(Owner::of_entity(viewer_uuid), 0, move |ctx| {
                if let Err(e) = PlayerView::of(viewer_uuid).hide_entity(ctx, target) {
                    soulshale_plugin::warn!("{PLUGIN_ID}: hide_entity failed: {e}");
                }
                Ok(())
            }) {
                soulshale_plugin::warn!("{PLUGIN_ID}: schedule hide failed: {err}");
            }
            if let Err(err) = scheduler::run_on(Owner::of_entity(viewer_uuid), 2, move |ctx| {
                if let Err(e) = PlayerView::of(viewer_uuid).show_entity(ctx, target) {
                    soulshale_plugin::warn!("{PLUGIN_ID}: show_entity failed: {e}");
                }
                Ok(())
            }) {
                soulshale_plugin::warn!("{PLUGIN_ID}: schedule show failed: {err}");
            }
        }
    }

    /// Synchronizes any ModelEngine 3D rig attached to `target` with its active disguise spec.
    /// When `defer_apply_after_resync` is `true`, detaches any old rig immediately and attaches
    /// the new rig after `resync_entity_for_viewers_static` (`show_entity` at tick 2) so
    /// `hide_entity`/`show_entity` never detaches the rig's `set_passengers` on viewers.
    pub(crate) fn sync_custom_model_rig_static(
        registry: &Arc<DisguiseRegistry>,
        cfg: &MorphConfig,
        target: Uuid,
        desired_model: Option<&str>,
    ) {
        Self::sync_custom_model_rig_with_delay(registry, cfg, target, desired_model, 0);
    }

    pub(crate) fn sync_custom_model_rig_with_delay(
        registry: &Arc<DisguiseRegistry>,
        cfg: &MorphConfig,
        target: Uuid,
        desired_model: Option<&str>,
        apply_delay_ticks: u64,
    ) {
        if let Some(prev) = registry.take_attached_model(target) {
            if desired_model == Some(prev.as_str()) {
                registry.set_attached_model(target, prev);
                return;
            }
            if !custom::remove_meg_model(target) {
                soulshale_plugin::debug!(
                    "{PLUGIN_ID}: remove_meg_model({prev}) returned false for {target:?}"
                );
            }
        }
        let Some(model_spec) = desired_model else {
            return;
        };
        if apply_delay_ticks == 0 {
            if custom::apply_meg_model(target, model_spec, &cfg.runtime.custom_models) {
                registry.set_attached_model(target, model_spec.to_owned());
            } else {
                soulshale_plugin::warn!(
                    "{PLUGIN_ID}: apply_meg_model({model_spec}) failed for {target:?}"
                );
            }
            return;
        }
        let reg_delayed = Arc::clone(registry);
        let custom_cfg = cfg.runtime.custom_models.clone();
        let wanted = model_spec.to_owned();
        let sched = scheduler::run_on(Owner::Background, apply_delay_ticks, move |_| {
            let still_wanted = reg_delayed
                .get_disguise(target)
                .and_then(|s| s.custom_model)
                .is_some_and(|m| m == wanted);
            if !still_wanted {
                return Ok(());
            }
            if custom::apply_meg_model(target, &wanted, &custom_cfg) {
                reg_delayed.set_attached_model(target, wanted);
            } else {
                soulshale_plugin::warn!(
                    "{PLUGIN_ID}: deferred apply_meg_model failed for {target:?}"
                );
            }
            Ok(())
        });
        if sched.is_err()
            && custom::apply_meg_model(target, model_spec, &cfg.runtime.custom_models)
        {
            registry.set_attached_model(target, model_spec.to_owned());
        }
    }

    /// Applies a disguise with dynamic block-state resolution, custom 3D rig sync, tab-entry lifecycle, and viewer respawn.
    pub(crate) fn apply_disguise_live(
        &self,
        target: Uuid,
        entity_id: Option<i32>,
        mut spec: DisguiseSpec,
    ) {
        let cfg = self.config();
        if spec.short_name == "falling_block"
            && spec.options.block_state_id.is_none()
            && let Some(ref block_key) = spec.options.block_state
            && let Ok(bs) = BlockState::parse(block_key)
            && let Ok(state_id) = i32::try_from(bs.0)
        {
            spec.options.block_state_id = Some(state_id);
        }
        let custom_model = spec.custom_model.clone();
        let old = self.registry.set_disguise(target, entity_id, spec.clone());
        Self::cleanup_tab_entry(old.as_ref());
        Self::ensure_player_disguise_tab_entry(&cfg, &spec);
        Self::notify_nametag_service(&cfg, target, true);
        self.resync_entity_for_viewers(target);
        Self::sync_custom_model_rig_with_delay(
            &self.registry,
            &cfg,
            target,
            custom_model.as_deref(),
            4,
        );
    }

    /// Removes a disguise with custom 3D rig detach, tab-entry cleanup, and immediate viewer respawn.
    pub(crate) fn remove_disguise_live(&self, target: Uuid) -> Option<DisguiseSpec> {
        let cfg = self.config();
        let removed = self.registry.remove_disguise(target);
        Self::sync_custom_model_rig_static(&self.registry, &cfg, target, None);
        if removed.is_some() {
            Self::cleanup_tab_entry(removed.as_ref());
            Self::notify_nametag_service(&cfg, target, false);
            self.resync_entity_for_viewers(target);
        }
        removed
    }
}

impl ConcurrentPlugin for MorphDisguise {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir = soulshale_plugin::data_dir()
            .unwrap_or_else(|_| PathBuf::from("plugins/morphdisguise"));
        let loaded = config::load_from_disk(&data_dir);

        let registry = Arc::new(DisguiseRegistry::new(
            loaded.config.self_disguise.view_self_disguises_default,
        ));
        registry.load_presets(loaded.config.presets.clone(), loaded.config.preset_names.clone());
        registry.load_preferences(
            &loaded.config.preferences.selfdisguise,
            &loaded.config.preferences.notifybar,
        );

        let config_arc = Arc::new(RwLock::new(Arc::new(loaded.config)));
        let pending_entities = Arc::new(PendingEntityQueue::new());

        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        register_lifecycle_events(load)?;

        let hooked_packets =
            packet_hook::register_packet_hooks(Arc::clone(&registry), Arc::clone(&config_arc))?;

        let reg_cb = Arc::clone(&registry);
        let cfg_cb = Arc::clone(&config_arc);
        service::set_global_state(Arc::new(MorphServiceState {
            registry: Arc::clone(&registry),
            config: Arc::clone(&config_arc),
            on_mutate: Some(Arc::new(move |target| {
                let cfg_snap = Arc::clone(&cfg_cb.read());
                let active_spec = reg_cb.get_disguise(target);
                let disguised = active_spec.is_some();
                let desired_model = active_spec
                    .as_ref()
                    .and_then(|s| s.custom_model.as_deref());
                Self::notify_nametag_service(&cfg_snap, target, disguised);
                Self::resync_entity_for_viewers_static(&reg_cb, &cfg_snap, target);
                Self::sync_custom_model_rig_with_delay(
                    &reg_cb,
                    &cfg_snap,
                    target,
                    desired_model,
                    4,
                );
            })),
        }));
        service::provide()?;

        Ok(Self {
            data_dir,
            storage_dir: RwLock::new(loaded.storage_dir),
            preferences_path: RwLock::new(loaded.preferences_path),
            config: config_arc,
            registry,
            pending_entities,
            hooked_packets,
            sweep_task: Mutex::new(None),
            load_warnings: loaded.warnings,
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        abi_support::perms::register_perm_meta("morphdisguise.disguise.*", "Ngụy trang thành mọi loại mob/thực thể", "Disguise as any mob or entity type", "/d", 2);
        abi_support::perms::register_perm_meta("morphdisguise.disguise.player", "Ngụy trang thành người chơi khác", "Disguise as another player", "/d", 2);
        abi_support::perms::register_perm_meta("morphdisguise.disguise.model.*", "Ngụy trang thành mô hình 3D ModelEngine", "Disguise as a 3D ModelEngine blueprint", "/d meg:<id>", 2);
        abi_support::perms::register_perm_meta("morphdisguise.disguise.mythic.*", "Ngụy trang thành quái tùy chỉnh MythicMobs", "Disguise as a custom MythicMobs mob", "/d mythic:<id>", 2);
        abi_support::perms::register_perm_meta("morphdisguise.undisguise", "Hủy trạng thái ngụy trang", "Remove active disguise", "/u", 2);
        abi_support::perms::register_perm_meta("morphdisguise.seethrough", "Nhìn xuyên qua ngụy trang của người khác", "See through other players disguises", "/d", 2);
        abi_support::perms::register_perm_meta("morphdisguise.viewself", "Tự nhìn thấy hình dạng ngụy trang của bản thân", "View your own disguise", "/d", 1);
        abi_support::perms::register_perm_meta("morphdisguise.admin", "Quyền quản trị MorphDisguise", "Administer MorphDisguise", "/d", 2);
        abi_support::perms::register_perm_meta("morphdisguise.reload", "Tải lại cấu hình MorphDisguise", "Reload MorphDisguise configuration", "/d", 2);
        for warn in &self.load_warnings {
            soulshale_plugin::warn!("{PLUGIN_ID}: {warn}");
        }

        // Periodic sweep for `setExpires` disguises every 5 seconds (100 ticks).
        let reg = Arc::clone(&self.registry);
        let cfg_sweep = Arc::clone(&self.config);
        if let Ok(task_id) = scheduler::every(Owner::Background, 100, 100, move |_| {
            let expired = reg.purge_expired(Instant::now());
            if !expired.is_empty() {
                let cfg_snap = Arc::clone(&cfg_sweep.read());
                for expired_uuid in expired {
                    Self::sync_custom_model_rig_static(&reg, &cfg_snap, expired_uuid, None);
                    Self::notify_nametag_service(&cfg_snap, expired_uuid, false);
                    Self::resync_entity_for_viewers_static(&reg, &cfg_snap, expired_uuid);
                }
            }
            Ok(())
        }) {
            *self.sweep_task.lock() = Some(task_id);
        }

        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, presets={}, translations={}, sound_groups={}, packet_hooks={}, hide_nametag={}, service={})",
            env!("CARGO_PKG_VERSION"),
            self.storage_dir_display(),
            self.registry.presets().len(),
            self.config().translations.len(),
            self.config().sounds.groups.len(),
            self.hooked_packets,
            self.config().runtime.name_tag.hide_when_disguised,
            service::SERVICE_MORPHDISGUISE_V1,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        if let Some(task_id) = self.sweep_task.lock().take() {
            let _ = task_id.cancel();
        }
        if self.config().commands.save_user_preferences {
            self.persist_preferences();
        }
        self.registry.set_enabled(false);
        for target in self.registry.take_all_attached_models() {
            let _ = custom::remove_meg_model(target);
        }
        self.registry.clear_all();
        let _ = service::withdraw();
        service::clear_global_state();
        Ok(())
    }
}

fn register_lifecycle_events(
    load: &mut Load<MorphDisguise, soulshale_plugin::Concurrent>,
) -> Result<()> {
    // 1. PlayerJoin: index player identity, network entity id, and `seethrough` permission.
    load.on::<event::PlayerJoin>()
        .priority(Priority::HIGH)
        .handle(|plugin, ctx, e| {
            let uuid = e.player();
            let net_id = MorphDisguise::resolve_network_id(ctx, uuid);
            let cfg = plugin.config();
            let seethrough = MorphDisguise::player_has_seethrough(&cfg, uuid);
            plugin
                .registry
                .register_player(uuid, e.name(), net_id, seethrough);
            Ok(())
        })?;

    // 2. PlayerLeave: remove transient player state and active disguise cleanly.
    load.on::<event::PlayerLeave>()
        .priority(Priority::HIGH)
        .handle(|plugin, _ctx, e| {
            let uuid = e.player();
            plugin.pending_entities.remove(uuid);
            let removed = plugin.registry.unregister_player(uuid);
            let cfg = plugin.config();
            MorphDisguise::sync_custom_model_rig_static(&plugin.registry, &cfg, uuid, None);
            MorphDisguise::cleanup_tab_entry(removed.as_ref());
            Ok(())
        })?;

    // 3. PlayerDeath: clear active disguise on death.
    load.on::<event::PlayerDeath>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, e| {
            let _ = plugin.remove_disguise_live(e.player());
            Ok(())
        })?;

    // 3b. EntityDeath: clear disguise, custom 3D rig & entity_id mapping for dead non-player entities.
    load.on::<event::EntityDeath>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, e| {
            let ent = e.entity();
            let cfg = plugin.config();
            MorphDisguise::sync_custom_model_rig_static(&plugin.registry, &cfg, ent, None);
            plugin.registry.remove_entity(ent);
            Ok(())
        })?;

    // 4. PlayerRespawn: refresh network entity ID.
    load.on::<event::PlayerRespawn>().handle(|plugin, ctx, e| {
        let uuid = e.player();
        if let Some(net_id) = MorphDisguise::resolve_network_id(ctx, uuid) {
            plugin.registry.update_entity_id(uuid, net_id);
        }
        Ok(())
    })?;

    // 5. PlayerInteractEntity: consume pending `/disguiseentity` or `/undisguiseentity` actions.
    load.on::<event::PlayerInteractEntity>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, ctx, e| {
            let player = e.player();
            let Some(action) = plugin.pending_entities.take_valid(player, Instant::now()) else {
                return Ok(());
            };
            let target = e.entity();
            if target.is_nil() {
                return Ok(());
            }
            e.cancel();
            match action {
                PendingEntityAction::Disguise(spec) => {
                    let label = spec.display_label();
                    let net_id = MorphDisguise::resolve_network_id(ctx, target);
                    plugin.apply_disguise_live(target, net_id, *spec);
                    let _ = Player::new(player).send(Text::mini(&format!(
                        "<green>Entity disguised as <gold>{label}</gold>.</green>"
                    )));
                }
                PendingEntityAction::Undisguise => {
                    if plugin.remove_disguise_live(target).is_some() {
                        let _ = Player::new(player)
                            .send(Text::mini("<green>Entity undisguised.</green>"));
                    } else {
                        let _ = Player::new(player)
                            .send(Text::mini("<yellow>That entity is not disguised.</yellow>"));
                    }
                }
            }
            Ok(())
        })?;

    Ok(())
}

soulshale_plugin::export_plugin!(concurrent MorphDisguise);

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::ffi::c_void;
    use std::mem::offset_of;
    use std::ptr;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use abi_support::service::validate_table_header;
    use soulshale_abi::{Bool, Str, StrBuf, status};
    use soulshale_plugin::nbt::{Compound, Nbt};

    use crate::commands::{PERM_ADMIN, PERM_DISGUISE_ALL, can_use_disguise_perm};
    use crate::config::{
        TallSelfDisguiseMode, load_from_disk, parse_disguises_yml, parse_sounds_yml,
        parse_translations_yml,
    };
    use crate::disguise::{
        DisguiseCategory, ParseBounds, ParseError, classify_entity_type, parse_disguise_spec,
        tokenize_disguise_args,
    };
    use crate::packet_hook::{
        PacketAction, map_disguise_sound, peek_leading_entity_id, rewrite_add_entity,
        rewrite_entity_data, rewrite_equipment, rewrite_sound_entity,
    };
    use crate::service::{
        MORPHDISGUISE_SERVICE_V1, MorphDisguiseServiceV1, SERVICE_MORPHDISGUISE_V1,
        set_global_state,
    };

    fn uid(n: u64) -> Uuid {
        Uuid { hi: 42, lo: n }
    }

    #[test]
    fn parse_real_lab_libsdisguises_configs_readonly() {
        let dir = PathBuf::from(r"d:\MC\MC_Soulshale_Test\run\plugins\LibsDisguises");
        if !dir.is_dir() {
            return;
        }
        let sibling_data_dir = dir
            .parent()
            .expect("plugins dir")
            .join("morphdisguise");
        assert_eq!(crate::config::resolve_storage_dir(&sibling_data_dir), sibling_data_dir);
        let loaded = load_from_disk(&dir);
        assert!(
            loaded.warnings.is_empty(),
            "unexpected config warnings: {:?}",
            loaded.warnings
        );
        assert_eq!(loaded.storage_dir, dir);
        assert!(loaded.config.main.contact_mojang_servers);
        assert!(loaded.config.main.random_uuids);
        assert!(loaded.config.main.unique_player_uuid);
        assert!(loaded.config.main.compatibility.voice_chat);
        assert!(loaded.config.self_disguise.view_self_disguises);
        assert!(loaded.config.self_disguise.view_self_disguises_default);
        assert_eq!(
            loaded.config.self_disguise.tall_self_disguises,
            TallSelfDisguiseMode::Scaled
        );
        assert_eq!(loaded.config.commands.disguise_radius_max, 50);
        assert_eq!(loaded.config.commands.permissions.see_commands, "TRUE");
        assert!(loaded.config.sounds.disguise_sounds);
        assert_eq!(loaded.config.sounds.sound_category, "DISGUISE");
        assert!(loaded.config.presets.contains_key("libraryaddict"));
        assert!(loaded.config.translations.contains_key("zombie"));
        assert!(loaded.config.translations.contains_key("copper_golem"));
    }

    #[test]
    fn parse_disguises_sounds_and_translations_snippets() {
        let (presets, names) = parse_disguises_yml(
            "Disguises:\n  Warrior: 'zombie setGlowing setItemInMainHand DIAMOND_SWORD'\n",
        )
        .expect("disguises yml");
        assert!(presets.contains_key("warrior"));
        assert_eq!(names.get("warrior").map(String::as_str), Some("Warrior"));

        let sounds = parse_sounds_yml(
            "DisguiseSounds: true\nSoundCategory: HOSTILE\nCustomGhost:\n  Category: NEUTRAL\n  Hurt:\n    - minecraft:entity.allay.hurt\n",
        )
        .expect("sounds yml");
        assert!(sounds.disguise_sounds);
        assert_eq!(sounds.sound_category, "HOSTILE");
        assert!(sounds.groups.contains_key("CUSTOMGHOST"));

        let trans =
            parse_translations_yml("\"Allay\": \"Allay\"\n\"Armor Stand\": \"Armor Stand\"\n")
                .expect("translations yml");
        assert_eq!(trans.get("allay").map(String::as_str), Some("Allay"));
        assert_eq!(
            trans.get("armor_stand").map(String::as_str),
            Some("Armor Stand")
        );
    }

    #[test]
    fn entity_type_classification_and_tokenizer() {
        assert_eq!(
            classify_entity_type("zombie"),
            Some((DisguiseCategory::Mob, "zombie".to_owned()))
        );
        assert_eq!(
            classify_entity_type("minecraft:copper_golem"),
            Some((DisguiseCategory::Mob, "copper_golem".to_owned()))
        );
        assert_eq!(
            classify_entity_type("player"),
            Some((DisguiseCategory::Player, "player".to_owned()))
        );
        assert_eq!(
            classify_entity_type("falling_block"),
            Some((DisguiseCategory::Misc, "falling_block".to_owned()))
        );
        assert_eq!(
            classify_entity_type("pigman"),
            Some((DisguiseCategory::Mob, "zombified_piglin".to_owned()))
        );
        assert_eq!(classify_entity_type("nonexistent_entity_xyz"), None);

        let toks = tokenize_disguise_args(r#"zombie setCustomName "King Zombie" setBaby"#);
        assert_eq!(toks, vec!["zombie", "setCustomName", "King Zombie", "setBaby"]);
    }

    #[test]
    fn disguise_flag_parser_and_bounds_validation() {
        let mut presets = BTreeMap::new();
        presets.insert(
            "warrior".to_owned(),
            "zombie setArmor GOLDEN_BOOTS,GOLDEN_LEGGINGS,GOLDEN_CHESTPLATE,GOLDEN_HELMET setGlowing"
                .to_owned(),
        );

        let spec = parse_disguise_spec(
            r#"zombie setBaby setColor red setVariant desert setInvisible setGlowing setBurning setSneaking setCustomName "Tiny Tim" setScale 1.5 setExpires 30s"#,
            &presets,
            ParseBounds::default(),
            false,
            uid(1),
        )
        .expect("valid mob disguise");
        assert_eq!(spec.category, DisguiseCategory::Mob);
        assert_eq!(spec.options.baby, Some(true));
        assert_eq!(spec.options.color.as_deref(), Some("red"));
        assert_eq!(spec.options.variant.as_deref(), Some("desert"));
        assert!(spec.options.invisible);
        assert!(spec.options.glowing);
        assert!(spec.options.burning);
        assert!(spec.options.sneaking);
        assert_eq!(spec.options.custom_name.as_deref(), Some("Tiny Tim"));
        assert_eq!(spec.options.scale, Some(1.5));
        assert_eq!(spec.options.expires_after, Some(Duration::from_secs(30)));
        assert_eq!(spec.options.entity_flags_byte(), 0x01 | 0x02 | 0x20 | 0x40);

        let from_preset =
            parse_disguise_spec("warrior setBaby", &presets, ParseBounds::default(), false, uid(2))
                .expect("preset expansion");
        assert_eq!(from_preset.short_name, "zombie");
        assert!(from_preset.options.glowing);
        assert_eq!(from_preset.options.baby, Some(true));
        assert_eq!(
            from_preset.options.armor[0].as_deref(),
            Some("GOLDEN_BOOTS")
        );

        let player_spec = parse_disguise_spec(
            "player Notch setSkin Notch",
            &presets,
            ParseBounds::default(),
            true,
            uid(3),
        )
        .expect("player disguise");
        assert_eq!(player_spec.category, DisguiseCategory::Player);
        assert_eq!(player_spec.display_label(), "player:Notch");
        assert_eq!(player_spec.options.skin.as_deref(), Some("Notch"));
        assert_ne!(player_spec.disguise_uuid.to_u128(), uid(3).to_u128());

        let misc_spec = parse_disguise_spec(
            "falling_block diamond_block",
            &presets,
            ParseBounds::default(),
            false,
            uid(4),
        )
        .expect("misc falling_block");
        assert_eq!(misc_spec.category, DisguiseCategory::Misc);
        assert_eq!(
            misc_spec.options.block_state.as_deref(),
            Some("minecraft:diamond_block")
        );

        assert_eq!(
            parse_disguise_spec(
                "zombie setInvisible",
                &presets,
                ParseBounds {
                    disable_invisibility: true,
                    ..ParseBounds::default()
                },
                false,
                uid(5),
            ),
            Err(ParseError::InvisibilityDisabled)
        );
        assert!(matches!(
            parse_disguise_spec(
                "zombie setScale 100",
                &presets,
                ParseBounds {
                    min_scale: 0.1,
                    max_scale: 10.0,
                    ..ParseBounds::default()
                },
                false,
                uid(6),
            ),
            Err(ParseError::ScaleOutOfRange { .. })
        ));
    }

    #[test]
    fn registry_lifecycle_expiry_and_self_view_toggle() {
        let reg = DisguiseRegistry::new(true);
        let alice = uid(10);
        reg.register_player(alice, "Alice", Some(500), false);
        assert!(reg.is_view_self(alice));
        assert!(!reg.toggle_view_self(alice));
        assert!(!reg.is_view_self(alice));

        let mut spec = parse_disguise_spec(
            "cow setGlowing",
            &BTreeMap::new(),
            ParseBounds::default(),
            false,
            alice,
        )
        .expect("cow");
        spec.options.expires_after = Some(Duration::from_millis(5));
        reg.set_disguise(alice, Some(500), spec);
        assert!(reg.is_disguised(alice));
        assert_eq!(
            reg.get_by_entity_id(500).map(|(u, s)| (u.to_u128(), s.short_name)),
            Some((alice.to_u128(), "cow".to_owned()))
        );

        let purged = reg.purge_expired(Instant::now() + Duration::from_secs(1));
        assert_eq!(purged.iter().map(|u| u.to_u128()).collect::<Vec<_>>(), vec![alice.to_u128()]);
        assert!(!reg.is_disguised(alice));
    }

    #[test]
    fn packet_rewriting_hooks_and_seethrough_bypass() {
        let reg = DisguiseRegistry::new(true);
        let mut cfg = MorphConfig::default();
        cfg.self_disguise.remove_armor = true;
        cfg.self_disguise.remove_held_item = false;

        let target = uid(1);
        let viewer = uid(2);
        let staff = uid(3);
        reg.register_player(target, "Target", Some(77), false);
        reg.register_player(viewer, "Viewer", Some(78), false);
        reg.register_player(staff, "Staff", Some(79), true);

        let spec = parse_disguise_spec(
            "zombie setGlowing setBurning setCustomName \"Boss\"",
            &BTreeMap::new(),
            ParseBounds::default(),
            true,
            target,
        )
        .expect("zombie spec");
        reg.set_disguise(target, Some(77), spec.clone());

        assert_eq!(peek_leading_entity_id(&[0x01, 0x4D]), Some(77));

        let add_pkt = Compound::new()
            .with("entity_id", 77i32)
            .with("entity_type", "minecraft:player")
            .with("uuid", Nbt::uuid(target));
        match rewrite_add_entity(&reg, &cfg, viewer, target, &spec, &add_pkt) {
            PacketAction::Rewrite(out) => {
                assert_eq!(
                    out.get("entity_type").and_then(Nbt::as_str),
                    Some("minecraft:zombie")
                );
                assert_eq!(
                    out.get("uuid").and_then(Nbt::as_uuid).map(Uuid::to_u128),
                    Some(spec.disguise_uuid.to_u128())
                );
            }
            other => panic!("expected Rewrite, got {other:?}"),
        }
        // Staff with seethrough sees original player entity.
        assert_eq!(
            rewrite_add_entity(&reg, &cfg, staff, target, &spec, &add_pkt),
            PacketAction::Allow
        );

        let data_pkt = Compound::new().with("entity_id", 77i32).with("items", Nbt::List(vec![]));
        match rewrite_entity_data(&reg, &cfg, viewer, target, &spec, &data_pkt) {
            PacketAction::Rewrite(out) => {
                let items = out.get("items").and_then(Nbt::as_list).expect("items");
                assert!(items.len() >= 3);
            }
            other => panic!("expected Rewrite, got {other:?}"),
        }

        // Baby flag writes DATA_BABY_ID (index 16, boolean) and strips colliding player byte index 16.
        let baby_spec = parse_disguise_spec(
            "zombie setBaby",
            &BTreeMap::new(),
            ParseBounds::default(),
            true,
            target,
        )
        .expect("baby zombie spec");
        let player_meta_pkt = Compound::new().with("entity_id", 77i32).with(
            "items",
            Nbt::List(vec![
                Nbt::Compound(
                    Compound::new()
                        .with("index", 9i16)
                        .with("type", "float")
                        .with("value", 20.0f32),
                ),
                Nbt::Compound(
                    Compound::new()
                        .with("index", 16i16)
                        .with("type", "byte")
                        .with("value", 127i8),
                ),
            ]),
        );
        match rewrite_entity_data(&reg, &cfg, viewer, target, &baby_spec, &player_meta_pkt) {
            PacketAction::Rewrite(out) => {
                let items = out.get("items").and_then(Nbt::as_list).expect("items");
                assert!(items.iter().any(|n| n.as_compound().and_then(|c| c.get("index")).and_then(Nbt::as_i64) == Some(9)));
                let idx16 = items
                    .iter()
                    .filter_map(Nbt::as_compound)
                    .find(|c| c.get("index").and_then(Nbt::as_i64) == Some(16))
                    .expect("index 16 baby flag");
                assert_eq!(idx16.get("type").and_then(Nbt::as_str), Some("boolean"));
                assert_eq!(idx16.get("value").and_then(Nbt::as_i64), Some(1));
            }
            other => panic!("expected baby Rewrite, got {other:?}"),
        }

        // Misc disguises (falling_block) strip living/player indices >= 8.
        let block_spec = parse_disguise_spec(
            "falling_block diamond_block",
            &BTreeMap::new(),
            ParseBounds::default(),
            true,
            target,
        )
        .expect("falling_block spec");
        match rewrite_entity_data(&reg, &cfg, viewer, target, &block_spec, &player_meta_pkt) {
            PacketAction::Rewrite(out) => {
                let items = out.get("items").and_then(Nbt::as_list).expect("items");
                // Only suppressed custom_name_visible (index 3 = false) remains; indices >= 8 are stripped.
                assert!(!items.iter().any(|n| n.as_compound().and_then(|c| c.get("index")).and_then(Nbt::as_i64).is_some_and(|i| i >= 8)));
                let idx3 = items
                    .iter()
                    .filter_map(Nbt::as_compound)
                    .find(|c| c.get("index").and_then(Nbt::as_i64) == Some(3))
                    .expect("index 3 custom_name_visible suppressed");
                assert_eq!(idx3.get("value").and_then(Nbt::as_i64), Some(0));
            }
            other => panic!("expected misc strip Rewrite, got {other:?}"),
        }

        // Per-disguise `showName` flag overrides default `HideWhenDisguised: true`.
        let show_name_spec = parse_disguise_spec(
            "cow showName",
            &BTreeMap::new(),
            ParseBounds::default(),
            true,
            target,
        )
        .expect("cow showName");
        assert_eq!(show_name_spec.options.hide_name, Some(false));
        assert!(!packet_hook::should_hide_nametag_for_viewer(
            &reg, &cfg, viewer, target, &show_name_spec
        ));

        // Passenger nametag stripping: strips configured `minecraft:text_display`, keeps `minecraft:boat`.
        reg.record_entity_type(9001, "minecraft:text_display", 1024);
        reg.record_entity_type(9002, "minecraft:boat", 1024);
        let pass_pkt = Compound::new()
            .with("vehicle", 77i32)
            .with("passengers", Nbt::IntArray(vec![9001, 9002]));
        match packet_hook::rewrite_set_passengers(&reg, &cfg, viewer, target, &block_spec, &pass_pkt) {
            PacketAction::Rewrite(out) => match out.get("passengers") {
                Some(Nbt::IntArray(arr)) => assert_eq!(arr.as_slice(), &[9002]),
                other => panic!("expected IntArray([9002]), got {other:?}"),
            },
            other => panic!("expected passenger Rewrite, got {other:?}"),
        }
        // Staff with seethrough still receives passenger nameplate entities.
        assert_eq!(
            packet_hook::rewrite_set_passengers(&reg, &cfg, staff, target, &block_spec, &pass_pkt),
            PacketAction::Allow
        );

        // `set_player_team` Add (method 0) caches members and patches `nametag_visibility` 0 -> 1.
        let mut team_body = Vec::new();
        team_body.push(0x66); // fake packet id varint
        let team_name = b"t_alpha";
        team_body.push(team_name.len() as u8);
        team_body.extend_from_slice(team_name);
        team_body.push(0); // method = Add
        team_body.extend_from_slice(&[8, 0, 0]); // display_name = "" (TAG_String)
        team_body.extend_from_slice(&[8, 0, 0]); // prefix = ""
        team_body.extend_from_slice(&[8, 0, 0]); // suffix = ""
        let vis_idx = team_body.len();
        team_body.push(0); // nametag_visibility = Always (0)
        team_body.push(0); // collision_rule = Always (0)
        team_body.push(0); // has_color = false
        team_body.push(0); // options = 0
        team_body.push(1); // 1 member
        let member = b"Target";
        team_body.push(member.len() as u8);
        team_body.extend_from_slice(member);
        let rewritten = packet_hook::rewrite_set_player_team_body(&reg, &cfg, viewer, false, &team_body)
            .expect("expected team visibility rewrite");
        assert_eq!(rewritten[vis_idx], 1); // Never (1)
        assert!(packet_hook::rewrite_set_player_team_body(&reg, &cfg, staff, false, &team_body).is_none());

        let equip_pkt = Compound::new().with("entity_id", 77i32).with(
            "slots",
            Nbt::List(vec![
                Nbt::Compound(Compound::new().with("slot", "head")),
                Nbt::Compound(Compound::new().with("slot", "main_hand")),
            ]),
        );
        match rewrite_equipment(&reg, &cfg, target, target, &spec, &equip_pkt) {
            PacketAction::Rewrite(out) => {
                let slots = out.get("slots").and_then(Nbt::as_list).expect("slots");
                assert_eq!(slots.len(), 1);
            }
            other => panic!("expected self equipment Rewrite, got {other:?}"),
        }

        assert_eq!(
            map_disguise_sound("minecraft:entity.player.hurt", &spec, &cfg),
            Some("minecraft:entity.zombie.hurt".to_owned())
        );
        let sound_pkt = Compound::new()
            .with("entity_id", 77i32)
            .with("sound", "minecraft:entity.player.hurt");
        match rewrite_sound_entity(&reg, &cfg, viewer, target, &spec, &sound_pkt) {
            PacketAction::Rewrite(out) => assert_eq!(
                out.get("sound").and_then(Nbt::as_str),
                Some("minecraft:entity.zombie.hurt")
            ),
            other => panic!("expected sound Rewrite, got {other:?}"),
        }
    }

    #[test]
    fn permission_matrix_matches_libsdisguises() {
        assert!(can_use_disguise_perm(
            |p| p == PERM_DISGUISE_ALL,
            "zombie",
            "mob"
        ));
        assert!(can_use_disguise_perm(
            |p| p == "morphdisguise.disguise.cow",
            "cow",
            "mob"
        ));
        assert!(!can_use_disguise_perm(
            |p| p == "morphdisguise.disguise.cow",
            "zombie",
            "mob"
        ));
        assert!(can_use_disguise_perm(|p| p == PERM_ADMIN, "player", "player"));
        assert!(can_use_disguise_perm(
            |p| p == "morphdisguise.disguise.misc.*",
            "falling_block",
            "misc"
        ));
    }

    #[test]
    fn morphdisguise_v1_abi_layout_and_round_trip() {
        assert_eq!(SERVICE_MORPHDISGUISE_V1, "morphdisguise.v1");
        assert_eq!(offset_of!(MorphDisguiseServiceV1, header), 0);

        let reg = Arc::new(DisguiseRegistry::new(true));
        let cfg = Arc::new(RwLock::new(Arc::new(MorphConfig::default())));
        let mutations = Arc::new(AtomicUsize::new(0));
        let m_cb = Arc::clone(&mutations);
        set_global_state(Arc::new(MorphServiceState {
            registry: Arc::clone(&reg),
            config: cfg,
            on_mutate: Some(Arc::new(move |_| {
                m_cb.fetch_add(1, Ordering::Relaxed);
            })),
        }));

        let raw_ptr = (&raw const MORPHDISGUISE_SERVICE_V1).cast::<c_void>();
        // SAFETY: `MORPHDISGUISE_SERVICE_V1` is a valid static `#[repr(C)]` vtable.
        let svc = unsafe { validate_table_header::<MorphDisguiseServiceV1>(raw_ptr, 1, 1) }
            .expect("valid morphdisguise.v1 service table");

        let player = uid(900);
        let mut flag: Bool = 1;
        assert_eq!(
            (svc.is_disguised)(player, ptr::null_mut()),
            status::INVALID_ARGUMENT
        );
        assert_eq!((svc.is_disguised)(player, &raw mut flag), status::OK);
        assert_eq!(flag, 0);

        let spec = "zombie setBaby";
        // SAFETY: `spec` is valid UTF-8 for the duration of the call.
        let set_status = unsafe { (svc.set_disguise)(player, Str::new(spec)) };
        assert_eq!(set_status, status::OK);
        assert_eq!(mutations.load(Ordering::Relaxed), 1);

        assert_eq!((svc.is_disguised)(player, &raw mut flag), status::OK);
        assert_eq!(flag, 1);

        let mut buf_bytes = [0u8; 64];
        let mut out_buf = StrBuf {
            ptr: buf_bytes.as_mut_ptr(),
            len: 0,
            cap: buf_bytes.len(),
        };
        // SAFETY: `out_buf` points to a valid 64-byte stack buffer.
        let type_status = unsafe { (svc.disguise_type)(player, &raw mut out_buf) };
        assert_eq!(type_status, status::OK);
        let label = std::str::from_utf8(&buf_bytes[..out_buf.len]).expect("utf8");
        assert_eq!(label, "zombie");

        let mut removed: Bool = 0;
        assert_eq!((svc.undisguise)(player, &raw mut removed), status::OK);
        assert_eq!(removed, 1);
        assert_eq!(mutations.load(Ordering::Relaxed), 2);
        assert_eq!((svc.is_disguised)(player, &raw mut flag), status::OK);
        assert_eq!(flag, 0);

        // Buffer-too-small guard on disguise_type
        // SAFETY: literal is valid UTF-8 for the duration of the call.
        let set_player_status = unsafe { (svc.set_disguise)(player, Str::new("player Notch")) };
        assert_eq!(set_player_status, status::OK);
        let mut tiny = [0u8; 4];
        let mut tiny_buf = StrBuf {
            ptr: tiny.as_mut_ptr(),
            len: 0,
            cap: tiny.len(),
        };
        // SAFETY: `tiny_buf` points to a valid 4-byte stack buffer.
        let small_status = unsafe { (svc.disguise_type)(player, &raw mut tiny_buf) };
        assert_eq!(small_status, status::BUFFER_TOO_SMALL);
        assert_eq!(tiny_buf.len, "player:Notch".len());
        assert_eq!((svc.undisguise)(player, ptr::null_mut()), status::OK);
    }

    #[test]
    fn pending_entity_queue_and_preferences_round_trip() {
        let queue = PendingEntityQueue::new();
        let actor = uid(777);
        queue.set(actor, PendingEntityAction::Undisguise, Duration::from_secs(10));
        assert!(matches!(
            queue.take_valid(actor, Instant::now()),
            Some(PendingEntityAction::Undisguise)
        ));
        assert!(queue.take_valid(actor, Instant::now()).is_none());

        queue.set(actor, PendingEntityAction::Undisguise, Duration::from_secs(1));
        assert!(queue
            .take_valid(actor, Instant::now() + Duration::from_secs(5))
            .is_none());

        let tmp_dir = std::env::temp_dir().join(format!(
            "morphdisguise_test_{}",
            uuid::Uuid::new_v4().simple()
        ));
        let prefs_path = tmp_dir.join("internal").join("preferences.json");
        let prefs = UserPreferences {
            selfdisguise: vec!["00000000-0000-0000-0000-000000000001".to_owned()],
            notifybar: vec!["00000000-0000-0000-0000-000000000002".to_owned()],
        };
        crate::config::save_preferences_atomic(&prefs_path, &prefs).expect("save prefs");
        let reloaded = load_from_disk(&tmp_dir);
        assert_eq!(reloaded.config.preferences, prefs);
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn custom_sound_group_remap_and_self_hearing_toggle() {
        let reg = DisguiseRegistry::new(true);
        let mut cfg = MorphConfig {
            sounds: parse_sounds_yml(
                "DisguiseSounds: true\nGhostGroup:\n  Hurt:\n    - minecraft:entity.allay.hurt\n  minecraft:entity.player.ambient:\n    - minecraft:entity.vex.ambient\n",
            )
            .expect("sounds"),
            ..MorphConfig::default()
        };
        cfg.self_disguise.hear_self_disguise = false;

        let target = uid(20);
        let viewer = uid(21);
        let spec = parse_disguise_spec(
            "zombie setSoundGroup GhostGroup",
            &BTreeMap::new(),
            ParseBounds::default(),
            false,
            target,
        )
        .expect("spec");

        assert_eq!(
            map_disguise_sound("minecraft:entity.player.hurt", &spec, &cfg),
            Some("minecraft:entity.allay.hurt".to_owned())
        );
        assert_eq!(
            map_disguise_sound("minecraft:entity.player.ambient", &spec, &cfg),
            Some("minecraft:entity.vex.ambient".to_owned())
        );

        let pkt = Compound::new()
            .with("entity_id", 10i32)
            .with("sound", "minecraft:entity.player.hurt");
        // Self-hearing disabled => Allow untouched for self.
        assert_eq!(
            rewrite_sound_entity(&reg, &cfg, target, target, &spec, &pkt),
            PacketAction::Allow
        );
        // Other viewer hears remapped sound.
        match rewrite_sound_entity(&reg, &cfg, viewer, target, &spec, &pkt) {
            PacketAction::Rewrite(out) => assert_eq!(
                out.get("sound").and_then(Nbt::as_str),
                Some("minecraft:entity.allay.hurt")
            ),
            other => panic!("expected Rewrite, got {other:?}"),
        }
    }
}
