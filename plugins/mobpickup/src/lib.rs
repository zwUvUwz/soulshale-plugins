//! `mobpickup` — native Rust plugin inspired by `ClickMobs-paper`.
//!
//! Features:
//! - Direct read-only compatibility with sibling `../ClickMobs/config.yml` and
//!  `../ClickMobs/lang/*.json` (full translation parity).
//! - Full ClickMobs tag predicate grammar (`?all`, `?hostile`, `?baby`, `?tamed`,
//!  `?nametagged`, `?silent`, `?mob(...)`, `not`, AND conjunctions), whitelist precedence,
//!  world blacklist, and hand-item blacklist (including harnesses).
//! - Shift+right-click mob capture into PDC-tagged spawn egg items (preserving entity type,
//!  custom name, custom name visibility, health, age/baby, silent, tamed).
//! - Right-click block release respecting `services::may(Action::Place, ...)`.
//! - Commands: `/mobpickup` (`reload`, `status`, `version`).
//! - Permissions: `mobpickup.pickup`, `mobpickup.place`, `mobpickup.admin`, `mobpickup.reload`.

pub mod config;
pub mod pdc;
pub mod rules;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use parking_lot::RwLock;
use mythic_abi::{FfiStr, FfiUuid, FfiVec3, ModelEngineServiceV1, MythicMobsServiceV1};
use soulshale_abi::StrBuf;
use soulshale_plugin::abi::entities::prop;
use soulshale_plugin::abi::{self, BlockPos, Vec3, hand, status};
use soulshale_plugin::prelude::*;
use soulshale_plugin::services::{self, Action};
use soulshale_plugin::{Invocation, Sender};

use crate::config::{LoadedConfig, load_from_dir, normalize_id, resolve_config_dir};
use crate::pdc::{
    CapturedMobData, MOB_DATA_VERSION, PDC_KEY_MOB_DATA, PDC_KEY_OWNER_UUID, build_spawn_snbt,
    extract_snbt_owner_u128, format_owner_hex, format_snbt_owner_int_array, parse_owner_hex,
};
use crate::rules::{
    MobSnapshot, evaluate_mob_access, is_item_blocked, prettify_mob_name, spawn_egg_item_for,
};

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "mobpickup";
/// Permission to pick up mobs (`default: true`).
pub const PERM_PICKUP: &str = "mobpickup.pickup";
/// Permission to place picked-up mobs (`default: true`).
pub const PERM_PLACE: &str = "mobpickup.place";
/// Admin permission (`default: op`).
pub const PERM_ADMIN: &str = "mobpickup.admin";
/// Legacy ClickMobs config/reload permission (`default: op`, matching `ClickMobs/plugin.yml`).
pub const PERM_CONFIG: &str = "mobpickup.config";
/// Reload permission (`default: op`).
pub const PERM_RELOAD: &str = "mobpickup.reload";

const INTERACT_USE_ON_BLOCK: u32 = 0;

/// Thread-safe plugin state.
#[derive(Debug)]
pub struct MobPickupState {
    config_dir: PathBuf,
    loaded: RwLock<LoadedConfig>,
    last_pickup: parking_lot::Mutex<HashMap<u128, Instant>>,
    picked_up_count: AtomicU64,
    placed_count: AtomicU64,
}

impl MobPickupState {
    /// Creates a new state loading config/lang from sibling `../ClickMobs` or `data_dir`.
    #[must_use]
    pub fn new(data_dir: PathBuf) -> Self {
        let config_dir = resolve_config_dir(&data_dir);
        let loaded = load_from_dir(&config_dir);
        Self {
            config_dir,
            loaded: RwLock::new(loaded),
            last_pickup: parking_lot::Mutex::new(HashMap::new()),
            picked_up_count: AtomicU64::new(0),
            placed_count: AtomicU64::new(0),
        }
    }

    /// Records a successful pickup timestamp for `player_uuid` to prevent same-click
    /// `PlayerInteractEntity` -> `PlayerInteract` instant release into the block behind the mob.
    pub fn record_pickup_time(&self, player_uuid: u128) {
        let mut map = self.last_pickup.lock();
        let now = Instant::now();
        if map.len() > 256 {
            map.retain(|_, t| now.duration_since(*t).as_millis() < 1000);
        }
        map.insert(player_uuid, now);
    }

    /// Returns `true` if `player_uuid` picked up a mob within the last `250ms`.
    #[must_use]
    pub fn in_release_debounce(&self, player_uuid: u128) -> bool {
        let map = self.last_pickup.lock();
        map.get(&player_uuid)
            .is_some_and(|t| t.elapsed().as_millis() < 250)
    }

    /// Reloads `config.yml` and `lang/*.json` from disk.
    pub fn reload(&self) -> Vec<String> {
        let fresh = load_from_dir(&self.config_dir);
        let warnings = fresh.warnings.clone();
        *self.loaded.write() = fresh;
        warnings
    }

    /// Returns a cloned snapshot of the current config and language bundle.
    #[must_use]
    pub fn snapshot(&self) -> LoadedConfig {
        self.loaded.read().clone()
    }

    /// Resolves a message key (config override > lang bundle > key).
    #[must_use]
    pub fn format_msg(&self, key: &str, vars: &[(&str, &str)]) -> String {
        let guard = self.loaded.read();
        let template = guard
            .config
            .messages
            .get(key)
            .map(String::as_str)
            .unwrap_or_else(|| guard.lang.get(key));
        let mut out = template.to_owned();
        for (k, v) in vars {
            out = out.replace(&format!("{{{k}}}"), v);
        }
        out
    }

    /// Returns the total mobs picked up since enable.
    #[must_use]
    pub fn picked_up(&self) -> u64 {
        self.picked_up_count.load(Ordering::Relaxed)
    }

    /// Returns the total mobs placed since enable.
    #[must_use]
    pub fn placed(&self) -> u64 {
        self.placed_count.load(Ordering::Relaxed)
    }
}

/// Main concurrent Soulshale plugin handle for `mobpickup`.
#[derive(Debug)]
pub struct MobPickup {
    /// Shared runtime state.
    pub state: Arc<MobPickupState>,
}

impl ConcurrentPlugin for MobPickup {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/mobpickup"));
        let state = Arc::new(MobPickupState::new(data_dir));

        load.permission(PERM_PICKUP, PermissionDefault::True)?;
        load.permission(PERM_PLACE, PermissionDefault::True)?;
        load.permission(PERM_ADMIN, PermissionDefault::Op)?;
        load.permission(PERM_CONFIG, PermissionDefault::Op)?;
        load.permission(PERM_RELOAD, PermissionDefault::Op)?;

        register_commands(load)?;
        register_events(load)?;

        Ok(Self { state })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        abi_support::perms::register_perm_meta("mobpickup.pickup", "Nhặt mob bằng tay vào túi đồ", "Pick up mobs into inventory", "/mpick", 1);
        abi_support::perms::register_perm_meta("mobpickup.place", "Thả mob đã nhặt xuống thế giới", "Place picked-up mobs into the world", "/mpick", 1);
        abi_support::perms::register_perm_meta("mobpickup.admin", "Quyền quản trị plugin MobPickup", "Administer MobPickup plugin", "/mpick", 2);
        abi_support::perms::register_perm_meta("mobpickup.config", "Cấu hình và tải lại MobPickup", "Configure and reload MobPickup", "/clickmobs", 2);
        abi_support::perms::register_perm_meta("mobpickup.reload", "Tải lại cấu hình MobPickup", "Reload MobPickup configuration", "/mpick", 2);
        let snap = self.state.snapshot();
        for warn in &snap.warnings {
            soulshale_plugin::warn!("{PLUGIN_ID}: {warn}");
        }
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, lang={}, whitelist={}, blacklist={})",
            env!("CARGO_PKG_VERSION"),
            snap.source_dir.display(),
            snap.config.language,
            snap.config.whitelisted_mobs.len(),
            snap.config.blacklisted_mobs.len(),
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        soulshale_plugin::info!(
            "{PLUGIN_ID} disabled (picked_up={}, placed={})",
            self.state.picked_up(),
            self.state.placed(),
        );
        Ok(())
    }
}

type Cmd = Command<MobPickup, soulshale_plugin::Concurrent>;

fn register_commands(load: &mut Load<MobPickup, soulshale_plugin::Concurrent>) -> Result<()> {
    for root in ["mpick", "mobpickup"] {
        let cmd = Cmd::literal(root)
            .executes(|plugin, _ctx, inv| cmd_status(plugin, inv))
            .then(Cmd::literal("status").executes(|plugin, _ctx, inv| cmd_status(plugin, inv)))
            .then(Cmd::literal("version").executes(|plugin, _ctx, inv| cmd_version(plugin, inv)))
            .then(Cmd::literal("reload").executes(|plugin, _ctx, inv| cmd_reload(plugin, inv)));
        if let Err(err) = load.command(cmd) {
            soulshale_plugin::warn!("{PLUGIN_ID}: command '/{root}' skipped: {err}");
        }
    }
    Ok(())
}

fn has_admin_or_reload(sender: &Sender) -> bool {
    match sender {
        Sender::Player(uuid) => {
            let p = Player::new(*uuid);
            p.has_permission(PERM_ADMIN).unwrap_or(false)
                || p.has_permission(PERM_CONFIG).unwrap_or(false)
                || p.has_permission(PERM_RELOAD).unwrap_or(false)
        }
        _ => true,
    }
}

fn cmd_reload(plugin: &MobPickup, inv: &Invocation<'_>) -> Result<i32> {
    if !has_admin_or_reload(&inv.sender()) {
        inv.reply(&Text::legacy(&plugin.state.format_msg("no_permission", &[])))?;
        return Ok(0);
    }
    let warnings = plugin.state.reload();
    for warn in warnings {
        soulshale_plugin::warn!("{PLUGIN_ID}: {warn}");
    }
    inv.reply(&Text::legacy(&plugin.state.format_msg("config_reload", &[])))?;
    Ok(1)
}

fn cmd_status(plugin: &MobPickup, inv: &Invocation<'_>) -> Result<i32> {
    if !has_admin_or_reload(&inv.sender()) {
        inv.reply(&Text::legacy(&plugin.state.format_msg("no_permission", &[])))?;
        return Ok(0);
    }
    let snap = plugin.state.snapshot();
    inv.reply(&Text::legacy(&format!(
        "§aMobPickup §fv{} §7(lang={}, shift={}, whitelist={}, blacklist={}, worlds_blocked={}, picked_up={}, placed={})",
        env!("CARGO_PKG_VERSION"),
        snap.config.language,
        snap.config.require_shift,
        snap.config.whitelisted_mobs.len(),
        snap.config.blacklisted_mobs.len(),
        snap.config.blacklisted_worlds.len(),
        plugin.state.picked_up(),
        plugin.state.placed(),
    )))?;
    Ok(1)
}

fn cmd_version(plugin: &MobPickup, inv: &Invocation<'_>) -> Result<i32> {
    if !has_admin_or_reload(&inv.sender()) {
        inv.reply(&Text::legacy(&plugin.state.format_msg("no_permission", &[])))?;
        return Ok(0);
    }
    let snap = plugin.state.snapshot();
    inv.reply(&Text::legacy(&format!(
        "§aMobPickup §fv{} §7(ClickMobs 1:1 native Rust, config_dir={})",
        env!("CARGO_PKG_VERSION"),
        snap.source_dir.display(),
    )))?;
    Ok(1)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CustomEntityKind {
    /// Pure vanilla entity (no MythicMobs entry, no ModelEngine rig).
    Vanilla,
    /// Wild, ownerless MythicMob eligible for lossless capture if config permits.
    WildMythic(String),
    /// Player-owned MythicMob / MCPets pet / tamed custom mob — always blocked (prevents dupes).
    OwnedOrPet,
    /// ModelEngine-only rig without MythicMobs ownership metadata (stands/furniture/mounts).
    ModelEngineOnly,
}

fn inspect_custom_entity(entity: soulshale_abi::Uuid, is_tamed: bool) -> CustomEntityKind {
    let ffi = FfiUuid::from_abi(entity);
    if let Ok(Some(mm)) = abi_support::service::find::<MythicMobsServiceV1>() {
        let mut is_mm = 0u8;
        // SAFETY: `mm` was validated by `abi_support::service::find`; `is_mm` is a valid stack out-pointer.
        if unsafe { (mm.is_mythic_mob)(ffi, &raw mut is_mm) } == status::OK && is_mm != 0 {
            // Fail closed: any tamed mob or owner query failure/non-nil UUID blocks capture
            // so active MCPets pets / summoned companions can never be duplicated or desynced.
            if is_tamed {
                return CustomEntityKind::OwnedOrPet;
            }
            let mut owner = FfiUuid::NIL;
            // SAFETY: `owner` is a valid writable stack destination.
            if unsafe { (mm.get_owner)(ffi, &raw mut owner) } != status::OK || !owner.is_nil() {
                return CustomEntityKind::OwnedOrPet;
            }
            let mut buf = [0u8; 256];
            let mut out = StrBuf {
                ptr: buf.as_mut_ptr(),
                len: 0,
                cap: buf.len(),
            };
            // SAFETY: `out.ptr` points to writable `buf` with capacity `buf.len()`.
            if unsafe { (mm.get_mob_type)(ffi, &raw mut out) } != status::OK
                || out.len == 0
                || out.len > buf.len()
            {
                return CustomEntityKind::ModelEngineOnly;
            }
            let Ok(mob_id) = std::str::from_utf8(&buf[..out.len]) else {
                return CustomEntityKind::ModelEngineOnly;
            };
            return CustomEntityKind::WildMythic(mob_id.to_owned());
        }
    }
    if let Ok(Some(meg)) = abi_support::service::find::<ModelEngineServiceV1>() {
        let mut has_m = 0u8;
        // SAFETY: `meg` was validated by `abi_support::service::find`; `has_m` is a valid stack out-pointer.
        if unsafe { (meg.has_model)(ffi, &raw mut has_m) } == status::OK && has_m != 0 {
            return CustomEntityKind::ModelEngineOnly;
        }
    }
    CustomEntityKind::Vanilla
}

fn apply_restored_entity_state(ent: &soulshale_plugin::EntityMut<'_>, data: &CapturedMobData) {
    if let Some(mh) = data.max_health
        && mh.is_finite()
        && mh > 0.0
        && let Ok(attr) = Key::of("minecraft:max_health")
    {
        let _ = ent.set_attribute_base(attr, mh);
    }
    if let Some(sc) = data.scale
        && sc.is_finite()
        && sc > 0.0
        && let Ok(attr) = Key::of("minecraft:scale")
    {
        let _ = ent.set_attribute_base(attr, sc.clamp(0.0625, 16.0));
    }
    if let Some(name) = &data.custom_name {
        let _ = ent.set_name(&Text::legacy(name));
        let _ = ent.set(prop::CUSTOM_NAME_VISIBLE, &Value::Bool(data.custom_name_visible));
    }
    if data.silent {
        let _ = ent.set(prop::SILENT, &Value::Bool(true));
    }
    if data.persistent {
        let _ = ent.set(prop::PERSISTENT, &Value::Bool(true));
    }
    if data.invisible {
        let _ = ent.set(prop::INVISIBLE, &Value::Bool(true));
    }
    if data.invulnerable {
        let _ = ent.set(prop::INVULNERABLE, &Value::Bool(true));
    }
    if data.tamed {
        let _ = ent.set(prop::TAMED, &Value::Bool(true));
    }
    if let Some(owner_u128) = data.owner_uuid.as_deref().and_then(parse_owner_hex) {
        if !data.is_mythic() {
            let _ = ent.merge_nbt(&format!("{{{}}}", format_snbt_owner_int_array(owner_u128)));
        }
        let _ = ent.set_data(
            PDC_KEY_OWNER_UUID,
            abi::data_type::BYTE_ARRAY,
            format_owner_hex(owner_u128).as_bytes(),
        );
    }
    if let Some(age) = data.age {
        let _ = ent.set(prop::AGE, &Value::Int(age));
    }
    if let Some(health) = data.health
        && health.is_finite()
        && health > 0.0
    {
        let _ = ent.set(prop::HEALTH, &Value::Float(health));
    }
}

fn spawn_mythic_via_service(
    mob_id: &str,
    world: abi::WorldHandle,
    pos: Vec3,
    level: f64,
) -> Option<soulshale_abi::Uuid> {
    let mm = abi_support::service::find::<MythicMobsServiceV1>().ok().flatten()?;
    let mut out_uuid = FfiUuid::NIL;
    let ffi_mob = FfiStr::from_str(mob_id);
    // SAFETY: `mm` validated by `service::find`; `ffi_mob` lives for the call; `out_uuid` is writable.
    let st = unsafe { (mm.spawn_mob)(ffi_mob, world, FfiVec3::from_abi(pos), level, &raw mut out_uuid) };
    if st == status::OK && !out_uuid.is_nil() {
        Some(out_uuid.to_abi())
    } else {
        None
    }
}

fn despawn_mythic_via_service(entity: soulshale_abi::Uuid) -> bool {
    let Ok(Some(mm)) = abi_support::service::find::<MythicMobsServiceV1>() else {
        return false;
    };
    // SAFETY: `mm` validated by `service::find`.
    unsafe { (mm.despawn_mob)(FfiUuid::from_abi(entity)) == status::OK }
}

fn schedule_restore_mythic_state(world: abi::WorldHandle, pre_uuid: soulshale_abi::Uuid, data: CapturedMobData) {
    let _ = scheduler::run_on(Owner::World(world), 1, move |ctx| {
        let mut real_uuid = pre_uuid;
        if let Ok(Some(mm)) = abi_support::service::find::<MythicMobsServiceV1>() {
            let mut out_real = FfiUuid::NIL;
            // SAFETY: `mm` validated by `service::find`; `out_real` is writable.
            if unsafe { (mm.resolve_entity)(FfiUuid::from_abi(pre_uuid), &raw mut out_real) } == status::OK
                && !out_real.is_nil()
            {
                real_uuid = out_real.to_abi();
            }
        }
        let ent = ctx.entity(real_uuid);
        apply_restored_entity_state(&ent, &data);
        Ok(())
    });
}

fn register_events(load: &mut Load<MobPickup, soulshale_plugin::Concurrent>) -> Result<()> {
    // Shift+right-click mob capture.
    load.on::<event::PlayerInteractEntity>()
        .priority(Priority::NORMAL)
        .handle(|plugin, ctx, e| {
            if e.is_cancelled() || e.hand() != hand::MAIN {
                return Ok(());
            }
            let player_uuid = e.player();
            let target_uuid = e.entity();
            if target_uuid.to_u128() == 0 || target_uuid.to_u128() == player_uuid.to_u128() {
                return Ok(());
            }

            let snap = plugin.state.snapshot();
            let held_kind = if e.item().is_empty() {
                None
            } else {
                e.item().kind().ok().and_then(|k| k.name().ok())
            };
            // Optional soft-owner stamp when a player applies a Name Tag (does not overwrite existing owner).
            if snap.config.protect_nametagged_owner
                && held_kind
                    .as_deref()
                    .is_some_and(|k| normalize_id(k) == "name_tag")
            {
                let target_ent = ctx.entity(target_uuid);
                let has_owner = target_ent
                    .data(PDC_KEY_OWNER_UUID)
                    .ok()
                    .flatten()
                    .is_some();
                if !has_owner {
                    let _ = target_ent.set_data(
                        PDC_KEY_OWNER_UUID,
                        abi::data_type::BYTE_ARRAY,
                        format_owner_hex(player_uuid.to_u128()).as_bytes(),
                    );
                }
            }
            let player_ent = ctx.entity(player_uuid);
            if snap.config.require_shift {
                let sneaking = player_ent
                    .get(prop::SNEAKING)
                    .ok()
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if !sneaking {
                    return Ok(());
                }
            }

            let p = Player::new(player_uuid);
            if !p.has_permission(PERM_PICKUP).unwrap_or(false)
                && !p.has_permission(PERM_ADMIN).unwrap_or(false)
            {
                let _ = p.action_bar(Text::legacy(&plugin.state.format_msg("no_permission", &[])));
                return Ok(());
            }

            // World blacklist check.
            let Ok(target_loc) = ctx.entity(target_uuid).location() else {
                return Ok(());
            };
            let world_name = world_name_of(target_loc.world);
            if !snap.config.is_world_allowed(&world_name) {
                return Ok(());
            }

            // Blacklisted items in hand check.
            if is_item_blocked(&snap.config, held_kind.as_deref()) {
                return Ok(());
            }

            // Do not pick up players.
            let is_player = Player::online()
                .ok()
                .is_some_and(|list| {
                    list.iter()
                        .any(|info| info.uuid().to_u128() == target_uuid.to_u128())
                });
            if is_player {
                return Ok(());
            }

            // Protection check (fail-closed on provider error).
            let block_pos = BlockPos {
                x: target_loc.pos.x.floor() as i32,
                y: target_loc.pos.y.floor() as i32,
                z: target_loc.pos.z.floor() as i32,
            };
            if !services::may(
                Some(player_uuid),
                Action::Interact,
                World(target_loc.world),
                block_pos,
            )
            .unwrap_or(false)
            {
                return Ok(());
            }

            let target = ctx.entity(target_uuid);
            let Ok(kind_key) = target.kind() else {
                return Ok(());
            };
            let Ok(entity_type) = kind_key.name() else {
                return Ok(());
            };
            let bare_id = normalize_id(&entity_type);
            let tamed = target
                .get(prop::TAMED)
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let vanilla_owner = target
                .nbt()
                .ok()
                .and_then(|s| extract_snbt_owner_u128(&s));
            let soft_owner = target
                .data(PDC_KEY_OWNER_UUID)
                .ok()
                .flatten()
                .and_then(|(_, b)| std::str::from_utf8(&b).ok().and_then(parse_owner_hex));
            let is_admin = p.has_permission(PERM_ADMIN).unwrap_or(false);
            if !is_admin {
                if snap.config.protect_tamed_from_others
                    && let Some(owner) = vanilla_owner
                    && owner != player_uuid.to_u128()
                {
                    let _ = p.action_bar(Text::legacy(&plugin.state.format_msg("not_owner", &[])));
                    e.cancel();
                    return Ok(());
                }
                if snap.config.protect_nametagged_owner
                    && let Some(owner) = soft_owner
                    && owner != player_uuid.to_u128()
                {
                    let _ = p.action_bar(Text::legacy(&plugin.state.format_msg("not_owner", &[])));
                    e.cancel();
                    return Ok(());
                }
            }
            let effective_owner = vanilla_owner.or(soft_owner).map(format_owner_hex);

            // Inspect custom entity status via existing `mythicmobs.v1` / `modelengine.v1` C-ABI tables
            // (zero new hooks into `mcpets`):
            // - Owned / pet MythicMobs (`get_owner != NIL` or `tamed`) -> ALWAYS blocked (prevents MCPets dupe/desync)
            // - ModelEngine-only rigs (mounts/wheelchairs/furniture) -> ALWAYS blocked
            // - Wild, ownerless MythicMobs -> allowed when `allow_wild_mythicmobs: true` & not blacklisted
            let custom_kind = inspect_custom_entity(target_uuid, tamed);
            let mythic_mob_id = match custom_kind {
                CustomEntityKind::OwnedOrPet => {
                    let _ = p.action_bar(Text::legacy(
                        &plugin.state.format_msg("pet_protected", &[]),
                    ));
                    e.cancel();
                    return Ok(());
                }
                CustomEntityKind::ModelEngineOnly => {
                    let _ = p.action_bar(Text::legacy(
                        &plugin.state.format_msg("blacklisted_mob", &[]),
                    ));
                    e.cancel();
                    return Ok(());
                }
                CustomEntityKind::WildMythic(id) => {
                    if !snap.config.allow_wild_mythicmobs {
                        let _ = p.action_bar(Text::legacy(
                            &plugin.state.format_msg("mythic_disabled", &[]),
                        ));
                        e.cancel();
                        return Ok(());
                    }
                    Some(id)
                }
                CustomEntityKind::Vanilla => {
                    // Reject non-living/storage/complex vanilla entities whose inventories or trades cannot be preserved losslessly.
                    if !crate::rules::is_safe_pickup_mob(&bare_id) {
                        let _ = p.action_bar(Text::legacy(
                            &plugin.state.format_msg("blacklisted_mob", &[]),
                        ));
                        e.cancel();
                        return Ok(());
                    }
                    None
                }
            };

            let custom_name = target.name().ok().filter(|n| !n.is_empty());
            let custom_name_visible = target
                .get(prop::CUSTOM_NAME_VISIBLE)
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let health = target.get(prop::HEALTH).ok().and_then(|v| v.as_f64());
            if health.is_some_and(|h| !h.is_finite() || h <= 0.0) {
                return Ok(());
            }
            let max_health = Key::of("minecraft:max_health")
                .ok()
                .and_then(|k| target.attribute(k).ok())
                .map(|a| a.value);
            let scale = Key::of("minecraft:scale")
                .ok()
                .and_then(|k| target.attribute(k).ok())
                .map(|a| a.value);
            let age = target.get(prop::AGE).ok().and_then(|v| v.as_i64());
            let silent = target
                .get(prop::SILENT)
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let persistent = target
                .get(prop::PERSISTENT)
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let invisible = target
                .get(prop::INVISIBLE)
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let invulnerable = target
                .get(prop::INVULNERABLE)
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            let mob_snapshot = MobSnapshot {
                entity_type: entity_type.clone(),
                custom_name: custom_name.clone(),
                is_baby: age.is_some_and(|a| a < 0),
                is_tamed: tamed,
                is_silent: silent,
            };

            let (allowed, whitelisted) = match mythic_mob_id.as_deref() {
                Some(mid) => crate::rules::evaluate_wild_mythic_access(&snap.config, mid, &mob_snapshot),
                None => evaluate_mob_access(&snap.config, &mob_snapshot),
            };
            if !allowed {
                let _ = p.action_bar(Text::legacy(
                    &plugin.state.format_msg("blacklisted_mob", &[]),
                ));
                e.cancel();
                return Ok(());
            }
            if snap.config.per_mob_permissions && !whitelisted {
                let perm_id = mythic_mob_id.as_deref().unwrap_or(&bare_id).to_ascii_lowercase();
                let mob_perm = format!("{PERM_PICKUP}.{perm_id}");
                if !p.has_permission(&mob_perm).unwrap_or(false)
                    && !p.has_permission(PERM_ADMIN).unwrap_or(false)
                {
                    let _ = p.action_bar(Text::legacy(
                        &plugin.state.format_msg("no_permission", &[]),
                    ));
                    e.cancel();
                    return Ok(());
                }
            }

            let captured = CapturedMobData {
                version: MOB_DATA_VERSION,
                entity_type: entity_type.clone(),
                custom_name: custom_name.clone(),
                custom_name_visible,
                health,
                age,
                silent,
                tamed,
                mythic_mob_id: mythic_mob_id.clone(),
                mythic_level: mythic_mob_id.as_ref().map(|_| 1.0),
                max_health,
                scale,
                persistent,
                invisible,
                invulnerable,
                owner_uuid: effective_owner,
            };
            let Ok(payload) = captured.to_bytes() else {
                let _ = p.action_bar(Text::legacy(&plugin.state.format_msg("write_error", &[])));
                return Ok(());
            };

            let pretty_base = mythic_mob_id
                .as_deref()
                .map(prettify_mob_name)
                .unwrap_or_else(|| prettify_mob_name(&entity_type));
            let display_name = match &custom_name {
                Some(name) => name.clone(),
                None if captured.is_baby() => {
                    plugin.state.format_msg("baby_mob", &[("mob", &pretty_base)])
                }
                None => pretty_base.clone(),
            };
            let lore_lines: Vec<Text> = snap
                .lang
                .format_lore(&display_name)
                .into_iter()
                .map(|l| Text::legacy(&l))
                .collect();

            let item_id = spawn_egg_item_for(&entity_type);
            let Ok(item) = ItemStack::of(&item_id, 1) else {
                let _ = p.action_bar(Text::legacy(&plugin.state.format_msg("write_error", &[])));
                return Ok(());
            };
            let mut meta = ItemMeta::new()
                .name(Text::plain(&display_name))
                .lore(lore_lines);
            let cmd_key = mythic_mob_id.as_deref().unwrap_or(&bare_id);
            if let Some(cmd) = snap.config.model_data_for(cmd_key) {
                meta = meta.custom_model_data(cmd as f32);
            }
            if item.apply(&meta).is_err()
                || item
                    .set_data(PDC_KEY_MOB_DATA, abi::data_type::BYTE_ARRAY, &payload)
                    .is_err()
            {
                let _ = p.action_bar(Text::legacy(&plugin.state.format_msg("write_error", &[])));
                return Ok(());
            }

            // Remove target FIRST to prevent entity duplication if removal fails.
            if let Some(ref mid) = mythic_mob_id {
                if !despawn_mythic_via_service(target_uuid) {
                    let _ = p.action_bar(Text::legacy(&plugin.state.format_msg("write_error", &[])));
                    return Ok(());
                }
                if ctx.player(player_uuid).give(&item).is_err() {
                    if let Some(pre) = spawn_mythic_via_service(mid, target_loc.world, target_loc.pos, 1.0) {
                        schedule_restore_mythic_state(target_loc.world, pre, captured);
                    }
                    let _ = p.action_bar(Text::legacy(&plugin.state.format_msg("write_error", &[])));
                    return Ok(());
                }
            } else {
                let entity_key = match Key::of(&entity_type) {
                    Ok(k) => k,
                    Err(_) => {
                        let _ = p.action_bar(Text::legacy(&plugin.state.format_msg("write_error", &[])));
                        return Ok(());
                    }
                };
                let rollback_snbt = build_spawn_snbt(&captured);
                if target.remove().is_err() {
                    let _ = p.action_bar(Text::legacy(&plugin.state.format_msg("write_error", &[])));
                    return Ok(());
                }
                if ctx.player(player_uuid).give(&item).is_err() {
                    // Attempt rollback spawn so the mob is not lost.
                    let _ = ctx
                        .world(target_loc.world)
                        .spawn(entity_key, target_loc.pos, 0.0, 0.0, &rollback_snbt);
                    let _ = p.action_bar(Text::legacy(&plugin.state.format_msg("write_error", &[])));
                    return Ok(());
                }
            }
            plugin.state.record_pickup_time(player_uuid.to_u128());
            plugin.state.picked_up_count.fetch_add(1, Ordering::Relaxed);
            e.cancel();

            let _ = p.action_bar(Text::legacy(
                &plugin
                    .state
                    .format_msg("pick_up", &[("mob", &display_name)]),
            ));
            let _ = p.sound(&snap.config.sounds.pickup, abi::players::sound_source::PLAYER, target_loc.pos, 1.0, 1.0);
            Ok(())
        })?;

    // Right-click block release for PDC-tagged mob items.
    load.on::<event::PlayerInteract>()
        .priority(Priority::NORMAL)
        .handle(|plugin, ctx, e| {
            if e.is_cancelled() || e.action() != INTERACT_USE_ON_BLOCK || e.hand() != hand::MAIN {
                return Ok(());
            }
            if e.item().is_empty() {
                return Ok(());
            }
            let Ok(held) = e.item().to_owned() else {
                return Ok(());
            };
            let Ok(Some((_, bytes))) = held.data(PDC_KEY_MOB_DATA) else {
                return Ok(());
            };

            let player_uuid = e.player();
            if plugin.state.in_release_debounce(player_uuid.to_u128()) {
                e.cancel();
                return Ok(());
            }
            let p = Player::new(player_uuid);
            if !p.has_permission(PERM_PLACE).unwrap_or(false)
                && !p.has_permission(PERM_ADMIN).unwrap_or(false)
            {
                let _ = p.action_bar(Text::legacy(&plugin.state.format_msg("no_permission", &[])));
                e.cancel();
                return Ok(());
            }

            let snap = plugin.state.snapshot();
            let world_name = world_name_of(e.world());
            if !snap.config.is_world_allowed(&world_name) {
                e.cancel();
                return Ok(());
            }

            let spawn_bp = offset_block_pos(e.pos(), e.face());
            if !services::may(Some(player_uuid), Action::Place, World(e.world()), spawn_bp)
                .unwrap_or(false)
            {
                e.cancel();
                return Ok(());
            }

            let Ok(data) = CapturedMobData::from_bytes(&bytes) else {
                let _ = p.action_bar(Text::legacy(&plugin.state.format_msg("read_error", &[])));
                e.cancel();
                return Ok(());
            };
            // Revalidate schema version, safe mob allowlist, and current blacklist rules against PDC tampering.
            let bare_id = normalize_id(&data.entity_type);
            let check_snap = MobSnapshot {
                entity_type: data.entity_type.clone(),
                custom_name: data.custom_name.clone(),
                is_baby: data.is_baby(),
                is_tamed: data.tamed,
                is_silent: data.silent,
            };
            let (allowed, _) = match data.mythic_mob_id.as_deref() {
                Some(mid) => crate::rules::evaluate_wild_mythic_access(&snap.config, mid, &check_snap),
                None => evaluate_mob_access(&snap.config, &check_snap),
            };
            let vanilla_ok = data.is_mythic() || crate::rules::is_safe_pickup_mob(&bare_id);
            if data.version != MOB_DATA_VERSION || !vanilla_ok || !allowed || data.is_mythic() && data.tamed {
                let _ = p.action_bar(Text::legacy(&plugin.state.format_msg("blacklisted_mob", &[])));
                e.cancel();
                return Ok(());
            }

            // Verify & consume 1 item from main hand BEFORE spawning to prevent infinite egg dupes.
            let Ok(cur) = held.count() else {
                let _ = p.action_bar(Text::legacy(&plugin.state.format_msg("read_error", &[])));
                e.cancel();
                return Ok(());
            };
            let prev_held = held.try_clone().ok();
            let consumed = if cur <= 1 {
                ctx.entity(player_uuid)
                    .set_slot("weapon.mainhand", &ItemStack::from_handle(abi::item_stack::EMPTY))
                    .is_ok()
            } else {
                held.set_count(cur - 1).is_ok()
                    && ctx
                        .entity(player_uuid)
                        .set_slot("weapon.mainhand", &held)
                        .is_ok()
            };
            if !consumed {
                let _ = p.action_bar(Text::legacy(&plugin.state.format_msg("read_error", &[])));
                e.cancel();
                return Ok(());
            }

            let spawn_at = Vec3 {
                x: f64::from(spawn_bp.x) + 0.5,
                y: f64::from(spawn_bp.y),
                z: f64::from(spawn_bp.z) + 0.5,
            };
            if let Some(ref mid) = data.mythic_mob_id {
                let level = data.mythic_level.filter(|l| l.is_finite() && *l > 0.0).unwrap_or(1.0);
                let Some(pre_uuid) = spawn_mythic_via_service(mid, e.world(), spawn_at, level) else {
                    if let Some(orig) = prev_held {
                        let _ = ctx.entity(player_uuid).set_slot("weapon.mainhand", &orig);
                    }
                    let _ = p.action_bar(Text::legacy(&plugin.state.format_msg("read_error", &[])));
                    e.cancel();
                    return Ok(());
                };
                let mut restore_data = data;
                if snap.config.protect_nametagged_owner && restore_data.owner_uuid.is_none() {
                    restore_data.owner_uuid = Some(format_owner_hex(player_uuid.to_u128()));
                }
                schedule_restore_mythic_state(e.world(), pre_uuid, restore_data);
            } else {
                let Ok(entity_key) = Key::of(&data.entity_type) else {
                    if let Some(orig) = prev_held {
                        let _ = ctx.entity(player_uuid).set_slot("weapon.mainhand", &orig);
                    }
                    let _ = p.action_bar(Text::legacy(&plugin.state.format_msg("read_error", &[])));
                    e.cancel();
                    return Ok(());
                };
                let snbt = build_spawn_snbt(&data);
                let Ok(spawned_uuid) = ctx.world(e.world()).spawn(entity_key, spawn_at, 0.0, 0.0, &snbt)
                else {
                    // Rollback consumed item on spawn failure.
                    if let Some(orig) = prev_held {
                        let _ = ctx.entity(player_uuid).set_slot("weapon.mainhand", &orig);
                    }
                    let _ = p.action_bar(Text::legacy(&plugin.state.format_msg("read_error", &[])));
                    e.cancel();
                    return Ok(());
                };

                let spawned = ctx.entity(spawned_uuid);
                apply_restored_entity_state(&spawned, &data);
                if snap.config.protect_nametagged_owner && data.owner_uuid.is_none() {
                    let _ = spawned.set_data(
                        PDC_KEY_OWNER_UUID,
                        abi::data_type::BYTE_ARRAY,
                        format_owner_hex(player_uuid.to_u128()).as_bytes(),
                    );
                }
            }

            plugin.state.placed_count.fetch_add(1, Ordering::Relaxed);
            e.cancel();
            let _ = p.sound(&snap.config.sounds.place, abi::players::sound_source::PLAYER, spawn_at, 1.0, 1.0);
            Ok(())
        })?;

    Ok(())
}

fn world_name_of(handle: abi::WorldHandle) -> String {
    let mut name = String::new();
    let _ = World(handle).info(|info| {
        if !info.folder.ptr.is_null() && info.folder.len > 0 {
            // SAFETY: Host guarantees `info.folder` bytes are valid for the duration of this closure.
            let bytes = unsafe { std::slice::from_raw_parts(info.folder.ptr, info.folder.len) };
            if let Ok(s) = std::str::from_utf8(bytes) {
                name = s.to_owned();
            }
        }
    });
    if name.is_empty() {
        "world".to_owned()
    } else {
        name
    }
}

fn offset_block_pos(pos: BlockPos, face: u32) -> BlockPos {
    match face {
        0 => BlockPos {
            x: pos.x,
            y: pos.y - 1,
            z: pos.z,
        },
        1 => BlockPos {
            x: pos.x,
            y: pos.y + 1,
            z: pos.z,
        },
        2 => BlockPos {
            x: pos.x,
            y: pos.y,
            z: pos.z - 1,
        },
        3 => BlockPos {
            x: pos.x,
            y: pos.y,
            z: pos.z + 1,
        },
        4 => BlockPos {
            x: pos.x - 1,
            y: pos.y,
            z: pos.z,
        },
        5 => BlockPos {
            x: pos.x + 1,
            y: pos.y,
            z: pos.z,
        },
        _ => BlockPos {
            x: pos.x,
            y: pos.y + 1,
            z: pos.z,
        },
    }
}

soulshale_plugin::export_plugin!(concurrent MobPickup);

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::config::{ClickMobsConfig, LangBundle, load_from_dir};
    use crate::pdc::{CapturedMobData, MOB_DATA_VERSION, build_spawn_snbt};
    use crate::rules::{
        MobSnapshot, evaluate_mob_access, is_item_blocked, prettify_mob_name, rule_matches_mob,
        spawn_egg_item_for,
    };

    const REAL_CLICKMOBS_DIR: &str = r"d:\MC\MC_Soulshale_Test\run\plugins\ClickMobs";

    #[test]
    fn parses_real_lab_clickmobs_config_and_lang() {
        let dir = Path::new(REAL_CLICKMOBS_DIR);
        if !dir.is_dir() {
            return;
        }
        let loaded = load_from_dir(dir);
        assert!(
            loaded.warnings.is_empty(),
            "unexpected warnings: {:?}",
            loaded.warnings
        );
        assert_eq!(loaded.config.version, 8);
        assert_eq!(loaded.config.language, "en_US");
        assert!(loaded.config.enable_dispensers);
        assert!(!loaded.config.per_mob_permissions);
        assert!(
            loaded.config.whitelisted_mobs.iter().any(|m| m == "cow")
                && loaded.config.whitelisted_mobs.iter().any(|m| m == "pig")
                && loaded.config.whitelisted_mobs.iter().any(|m| m == "sheep"),
            "unexpected whitelisted_mobs: {:?}",
            loaded.config.whitelisted_mobs
        );
        assert!(
            loaded.config.blacklisted_mobs.iter().any(|m| m == "?hostile")
                && loaded.config.blacklisted_mobs.iter().any(|m| m == "wither")
                && loaded.config.blacklisted_mobs.iter().any(|m| m == "ender_dragon"),
            "unexpected blacklisted_mobs: {:?}",
            loaded.config.blacklisted_mobs
        );
        assert_eq!(loaded.config.blacklisted_items_in_hand, vec!["lead", "saddle"]);
        assert_eq!(loaded.config.custom_model_data.get("skeleton"), Some(&0));
        assert_eq!(loaded.config.custom_model_data.get("creeper"), Some(&0));

        assert_eq!(loaded.lang.version, 4);
        assert_eq!(
            loaded.lang.format("pick_up", &[("mob", "Cow")]),
            "You picked up a Cow"
        );
        assert_eq!(
            loaded.lang.format("baby_mob", &[("mob", "Pig")]),
            "Baby Pig"
        );
        assert_eq!(
            loaded.lang.format_lore("Sheep"),
            vec!["§8Right click to place the Sheep back."]
        );
    }

    #[test]
    fn allow_deny_mob_rules_and_whitelist_precedence() {
        let cfg = ClickMobsConfig {
            whitelisted_mobs: vec!["cow".to_owned(), "creeper".to_owned()],
            blacklisted_mobs: vec!["?hostile".to_owned(), "ender_dragon".to_owned()],
            ..ClickMobsConfig::default()
        };

        let cow = MobSnapshot {
            entity_type: "minecraft:cow".to_owned(),
            ..MobSnapshot::default()
        };
        assert_eq!(evaluate_mob_access(&cfg, &cow), (true, true));

        // Whitelist overrides ?hostile blacklist.
        let creeper = MobSnapshot {
            entity_type: "minecraft:creeper".to_owned(),
            ..MobSnapshot::default()
        };
        assert_eq!(evaluate_mob_access(&cfg, &creeper), (true, true));

        let zombie = MobSnapshot {
            entity_type: "minecraft:zombie".to_owned(),
            ..MobSnapshot::default()
        };
        assert_eq!(evaluate_mob_access(&cfg, &zombie), (false, false));

        let villager = MobSnapshot {
            entity_type: "minecraft:villager".to_owned(),
            ..MobSnapshot::default()
        };
        assert_eq!(evaluate_mob_access(&cfg, &villager), (true, false));
    }

    #[test]
    fn tag_grammar_supports_negation_and_conjunction() {
        let named_creeper = MobSnapshot {
            entity_type: "minecraft:creeper".to_owned(),
            custom_name: Some("Friendly!".to_owned()),
            is_baby: false,
            is_tamed: false,
            is_silent: true,
        };
        assert!(rule_matches_mob(
            "?mob(creeper, zombie) ?nametagged(Friendly!)",
            &named_creeper
        ));
        assert!(!rule_matches_mob("not ?hostile", &named_creeper));
        assert!(rule_matches_mob("?silent ?nametagged", &named_creeper));
        assert!(!rule_matches_mob("?baby ?silent", &named_creeper));
    }

    #[test]
    fn world_and_hand_item_rules() {
        let cfg = ClickMobsConfig {
            blacklisted_worlds: vec!["world_nether".to_owned(), "Arena".to_owned()],
            ..ClickMobsConfig::default()
        };
        assert!(cfg.is_world_allowed("world"));
        assert!(!cfg.is_world_allowed("world_nether"));
        assert!(!cfg.is_world_allowed("arena"));

        assert!(!is_item_blocked(&cfg, None));
        assert!(!is_item_blocked(&cfg, Some("minecraft:air")));
        assert!(is_item_blocked(&cfg, Some("minecraft:lead")));
        assert!(is_item_blocked(&cfg, Some("saddle")));
        assert!(is_item_blocked(&cfg, Some("minecraft:red_harness")));
        assert!(!is_item_blocked(&cfg, Some("minecraft:stick")));
    }

    #[test]
    fn pdc_round_trip_and_snbt() {
        let original = CapturedMobData {
            version: MOB_DATA_VERSION,
            entity_type: "minecraft:wolf".to_owned(),
            custom_name: Some("Rex".to_owned()),
            custom_name_visible: true,
            health: Some(14.5),
            age: Some(-1200),
            silent: true,
            tamed: true,
            mythic_mob_id: None,
            mythic_level: None,
            max_health: Some(20.0),
            scale: Some(1.0),
            persistent: false,
            invisible: false,
            invulnerable: false,
            owner_uuid: Some(crate::pdc::format_owner_hex(0x0123_4567_89ab_cdef_fedc_ba98_7654_3210)),
        };
        let bytes = original.to_bytes().expect("serialize");
        let decoded = CapturedMobData::from_bytes(&bytes).expect("deserialize");
        assert_eq!(original, decoded);
        assert!(decoded.is_baby());
        assert!(!decoded.is_mythic());
        let snbt = build_spawn_snbt(&decoded);
        assert!(snbt.contains("Owner:[I;"), "snbt missing Owner: {snbt}");
        assert_eq!(
            crate::pdc::extract_snbt_owner_u128(&snbt),
            Some(0x0123_4567_89ab_cdef_fedc_ba98_7654_3210)
        );

        // Legacy v1 egg JSON without mythic fields must deserialize cleanly.
        let legacy_json = br#"{"version":1,"entity_type":"minecraft:cow","custom_name_visible":false,"health":8.0,"silent":false,"tamed":false}"#;
        let legacy = CapturedMobData::from_bytes(legacy_json).expect("legacy v1 json");
        assert_eq!(legacy.entity_type, "minecraft:cow");
        assert!(!legacy.is_mythic());

        // Wild MythicMob round-trip & policy rules.
        let mm = CapturedMobData {
            version: MOB_DATA_VERSION,
            entity_type: "minecraft:fox".to_owned(),
            custom_name: Some("§dHồ Ly Hoa Đào".to_owned()),
            custom_name_visible: false,
            health: Some(18.0),
            age: None,
            silent: true,
            tamed: false,
            mythic_mob_id: Some("tf_sakura_kit".to_owned()),
            mythic_level: Some(1.0),
            max_health: Some(20.0),
            scale: Some(1.15),
            persistent: true,
            invisible: true,
            invulnerable: false,
            owner_uuid: None,
        };
        let mm_dec = CapturedMobData::from_bytes(&mm.to_bytes().expect("mm ser")).expect("mm de");
        assert_eq!(mm, mm_dec);
        assert!(mm_dec.is_mythic());

        let mut cfg = ClickMobsConfig::default();
        let fox = MobSnapshot {
            entity_type: "minecraft:fox".to_owned(),
            ..MobSnapshot::default()
        };
        assert_eq!(
            crate::rules::evaluate_wild_mythic_access(&cfg, "tf_sakura_kit", &fox),
            (true, false)
        );
        // Blocked prefixes (bosses, dungeon mobs, pet templates) always rejected.
        assert_eq!(
            crate::rules::evaluate_wild_mythic_access(&cfg, "Boss_AncientGolem", &fox),
            (false, false)
        );
        assert_eq!(
            crate::rules::evaluate_wild_mythic_access(&cfg, "MfPet_otter", &fox),
            (false, false)
        );
        assert_eq!(
            crate::rules::evaluate_wild_mythic_access(&cfg, "PetWolf", &fox),
            (false, false)
        );
        assert_eq!(
            crate::rules::evaluate_wild_mythic_access(&cfg, "PhoBanBoss1", &fox),
            (false, false)
        );
        // Base hostile entity stays blocked unless explicitly whitelisted.
        let zombie = MobSnapshot {
            entity_type: "minecraft:zombie".to_owned(),
            ..MobSnapshot::default()
        };
        assert_eq!(
            crate::rules::evaluate_wild_mythic_access(&cfg, "tf_hollow_stalker", &zombie),
            (false, false)
        );
        // Config switch disables wild MythicMob pickup completely.
        cfg.allow_wild_mythicmobs = false;
        assert_eq!(
            crate::rules::evaluate_wild_mythic_access(&cfg, "tf_sakura_kit", &fox),
            (false, false)
        );

        let snbt = build_spawn_snbt(&decoded);
        assert!(snbt.contains("Health:14.50f"));
        assert!(snbt.contains("Age:-1200"));
        assert!(snbt.contains("Silent:1b"));
        assert!(snbt.contains("CustomNameVisible:1b"));

        assert_eq!(prettify_mob_name("minecraft:zombie_villager"), "Zombie Villager");
        assert_eq!(spawn_egg_item_for("minecraft:cow"), "minecraft:cow_spawn_egg");
        assert_eq!(spawn_egg_item_for("minecraft:custom_boss"), "minecraft:paper");
        assert!(crate::rules::is_safe_pickup_mob("cow"));
        assert!(!crate::rules::is_safe_pickup_mob("villager"));
        assert!(!crate::rules::is_safe_pickup_mob("donkey"));
        assert!(!crate::rules::is_safe_pickup_mob("tnt"));
        assert!(!crate::rules::is_safe_pickup_mob("armor_stand"));
        assert!(LangBundle::default().get("config_reload").contains("Reloaded"));
    }
}
