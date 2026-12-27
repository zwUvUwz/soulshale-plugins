//! `mobpickup` — 1:1 native Rust Soulshale replacement for `ClickMobs-paper-1.3.1.jar`.
//!
//! Features:
//! - Direct read-only compatibility with sibling `../ClickMobs/config.yml` and
//!   `../ClickMobs/lang/*.json` (full translation parity).
//! - Full ClickMobs tag predicate grammar (`?all`, `?hostile`, `?baby`, `?tamed`,
//!   `?nametagged`, `?silent`, `?mob(...)`, `not`, AND conjunctions), whitelist precedence,
//!   world blacklist, and hand-item blacklist (including harnesses).
//! - Shift+right-click mob capture into PDC-tagged spawn egg items (preserving entity type,
//!   custom name, custom name visibility, health, age/baby, silent, tamed).
//! - Right-click block release respecting `services::may(Action::Place, ...)`.
//! - Commands: `/clickmobs` (`reload`, `status`, `version`).
//! - Permissions: `clickmobs.pickup`, `clickmobs.place`, `clickmobs.admin`, `clickmobs.reload`.

pub mod config;
pub mod pdc;
pub mod rules;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::RwLock;
use soulshale_plugin::abi::entities::prop;
use soulshale_plugin::abi::{self, BlockPos, Vec3, hand};
use soulshale_plugin::prelude::*;
use soulshale_plugin::services::{self, Action};
use soulshale_plugin::{Invocation, Sender};

use crate::config::{LoadedConfig, load_from_dir, normalize_id, resolve_config_dir};
use crate::pdc::{CapturedMobData, MOB_DATA_VERSION, PDC_KEY_MOB_DATA, build_spawn_snbt};
use crate::rules::{
    MobSnapshot, evaluate_mob_access, is_item_blocked, prettify_mob_name, spawn_egg_item_for,
};

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "mobpickup";
/// Permission to pick up mobs (`default: true`).
pub const PERM_PICKUP: &str = "clickmobs.pickup";
/// Permission to place picked-up mobs (`default: true`).
pub const PERM_PLACE: &str = "clickmobs.place";
/// Admin permission (`default: op`).
pub const PERM_ADMIN: &str = "clickmobs.admin";
/// Legacy ClickMobs config/reload permission (`default: op`, matching `ClickMobs/plugin.yml`).
pub const PERM_CONFIG: &str = "clickmobs.config";
/// Reload permission (`default: op`).
pub const PERM_RELOAD: &str = "clickmobs.reload";

const INTERACT_USE_ON_BLOCK: u32 = 0;

/// Thread-safe plugin state.
#[derive(Debug)]
pub struct MobPickupState {
    config_dir: PathBuf,
    loaded: RwLock<LoadedConfig>,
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
            picked_up_count: AtomicU64::new(0),
            placed_count: AtomicU64::new(0),
        }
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
        abi_support::perms::register_perm_meta("clickmobs.pickup", "Nhặt mob bằng tay vào túi đồ", "Pick up mobs into inventory", "/mpick", 1);
        abi_support::perms::register_perm_meta("clickmobs.place", "Thả mob đã nhặt xuống thế giới", "Place picked-up mobs into the world", "/mpick", 1);
        abi_support::perms::register_perm_meta("clickmobs.admin", "Quyền quản trị plugin MobPickup", "Administer MobPickup plugin", "/mpick", 2);
        abi_support::perms::register_perm_meta("clickmobs.config", "Cấu hình và tải lại ClickMobs", "Configure and reload ClickMobs", "/clickmobs", 2);
        abi_support::perms::register_perm_meta("clickmobs.reload", "Tải lại cấu hình MobPickup", "Reload MobPickup configuration", "/mpick", 2);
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
    for root in ["mpick", "mobpickup", "clickmobs"] {
        load.command(
            Cmd::literal(root)
                .executes(|plugin, _ctx, inv| cmd_status(plugin, inv))
                .then(Cmd::literal("status").executes(|plugin, _ctx, inv| cmd_status(plugin, inv)))
                .then(Cmd::literal("version").executes(|plugin, _ctx, inv| cmd_version(plugin, inv)))
                .then(Cmd::literal("reload").executes(|plugin, _ctx, inv| cmd_reload(plugin, inv))),
        )?;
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
    let snap = plugin.state.snapshot();
    inv.reply(&Text::legacy(&format!(
        "§aMobPickup §fv{} §7(ClickMobs 1:1 native Rust, config_dir={})",
        env!("CARGO_PKG_VERSION"),
        snap.source_dir.display(),
    )))?;
    Ok(1)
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
            let held_kind = if e.item().is_empty() {
                None
            } else {
                e.item().kind().ok().and_then(|k| k.name().ok())
            };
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

            // Protection check.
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
            .unwrap_or(true)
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

            let custom_name = target.name().ok().filter(|n| !n.is_empty());
            let custom_name_visible = target
                .get(prop::CUSTOM_NAME_VISIBLE)
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let health = target.get(prop::HEALTH).ok().and_then(|v| v.as_f64());
            let age = target.get(prop::AGE).ok().and_then(|v| v.as_i64());
            let silent = target
                .get(prop::SILENT)
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let tamed = target
                .get(prop::TAMED)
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

            let (allowed, whitelisted) = evaluate_mob_access(&snap.config, &mob_snapshot);
            if !allowed {
                let _ = p.action_bar(Text::legacy(
                    &plugin.state.format_msg("blacklisted_mob", &[]),
                ));
                e.cancel();
                return Ok(());
            }
            if snap.config.per_mob_permissions && !whitelisted {
                let mob_perm = format!("{PERM_PICKUP}.{bare_id}");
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
            };
            let Ok(payload) = captured.to_bytes() else {
                let _ = p.action_bar(Text::legacy(&plugin.state.format_msg("write_error", &[])));
                return Ok(());
            };

            let pretty_base = prettify_mob_name(&entity_type);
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
            if let Some(cmd) = snap.config.model_data_for(&bare_id) {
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

            if ctx.player(player_uuid).give(&item).is_err() {
                let _ = p.action_bar(Text::legacy(&plugin.state.format_msg("write_error", &[])));
                return Ok(());
            }
            let _ = target.remove();
            plugin.state.picked_up_count.fetch_add(1, Ordering::Relaxed);
            e.cancel();

            let _ = p.action_bar(Text::legacy(
                &plugin
                    .state
                    .format_msg("pick_up", &[("mob", &display_name)]),
            ));
            let _ = p.sound(&snap.config.sounds.pickup, 0, target_loc.pos, 1.0, 1.0);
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
                .unwrap_or(true)
            {
                e.cancel();
                return Ok(());
            }

            let Ok(data) = CapturedMobData::from_bytes(&bytes) else {
                let _ = p.action_bar(Text::legacy(&plugin.state.format_msg("read_error", &[])));
                e.cancel();
                return Ok(());
            };
            let Ok(entity_key) = Key::of(&data.entity_type) else {
                let _ = p.action_bar(Text::legacy(&plugin.state.format_msg("read_error", &[])));
                e.cancel();
                return Ok(());
            };

            let spawn_at = Vec3 {
                x: f64::from(spawn_bp.x) + 0.5,
                y: f64::from(spawn_bp.y),
                z: f64::from(spawn_bp.z) + 0.5,
            };
            let snbt = build_spawn_snbt(&data);
            let Ok(spawned_uuid) = ctx.world(e.world()).spawn(entity_key, spawn_at, 0.0, 0.0, &snbt)
            else {
                let _ = p.action_bar(Text::legacy(&plugin.state.format_msg("read_error", &[])));
                e.cancel();
                return Ok(());
            };

            let spawned = ctx.entity(spawned_uuid);
            if let Some(name) = &data.custom_name {
                let _ = spawned.set_name(&Text::legacy(name));
                if data.custom_name_visible {
                    let _ = spawned.set(prop::CUSTOM_NAME_VISIBLE, &Value::Bool(true));
                }
            }
            if data.silent {
                let _ = spawned.set(prop::SILENT, &Value::Bool(true));
            }
            if data.tamed {
                let _ = spawned.set(prop::TAMED, &Value::Bool(true));
            }
            if let Some(age) = data.age {
                let _ = spawned.set(prop::AGE, &Value::Int(age));
            }
            if let Some(health) = data.health
                && health.is_finite()
                && health > 0.0
            {
                let _ = spawned.set(prop::HEALTH, &Value::Float(health));
            }

            // Decrement held item count in main hand (consume 1).
            if let Ok(cur) = held.count() {
                if cur <= 1 {
                    let _ = ctx
                        .entity(player_uuid)
                        .set_slot("weapon.mainhand", &ItemStack::from_handle(abi::item_stack::EMPTY));
                } else {
                    let _ = held.set_count(cur - 1);
                    let _ = ctx.entity(player_uuid).set_slot("weapon.mainhand", &held);
                }
            }

            plugin.state.placed_count.fetch_add(1, Ordering::Relaxed);
            e.cancel();
            let _ = p.sound(&snap.config.sounds.place, 0, spawn_at, 1.0, 1.0);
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

    const REAL_CLICKMOBS_DIR: &str = r"test_fixtures/plugins/ClickMobs";

    #[test]
    fn parses_real_lab_clickmobs_config_and_lang() {
        let dir = Path::new(REAL_CLICKMOBS_DIR);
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
        };
        let bytes = original.to_bytes().expect("serialize");
        let decoded = CapturedMobData::from_bytes(&bytes).expect("deserialize");
        assert_eq!(original, decoded);
        assert!(decoded.is_baby());

        let snbt = build_spawn_snbt(&decoded);
        assert!(snbt.contains("Health:14.50f"));
        assert!(snbt.contains("Age:-1200"));
        assert!(snbt.contains("Silent:1b"));
        assert!(snbt.contains("CustomNameVisible:1b"));

        assert_eq!(prettify_mob_name("minecraft:zombie_villager"), "Zombie Villager");
        assert_eq!(spawn_egg_item_for("minecraft:cow"), "minecraft:cow_spawn_egg");
        assert_eq!(spawn_egg_item_for("minecraft:custom_boss"), "minecraft:paper");
        assert!(LangBundle::default().get("config_reload").contains("Reloaded"));
    }
}
