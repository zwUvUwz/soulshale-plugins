//! `morphdisguise` — 1:1 native Rust Soulshale replacement for `LibsDisguises`
//! with ZERO `packetevents` dependency.
//!
//! Subsystems:
//! - Direct compatibility reader/writer for sibling `../LibsDisguises/` (fallback `data_dir()`):
//!   `configs/libsdisguises.yml`, `configs/disguises.yml`, `configs/self_disguise.yml`,
//!   `configs/sounds.yml`, `configs/commands.yml`, `internal/preferences.json`,
//!   and `Translations/disguises.yml`.
//! - Thread-safe `DisguiseRegistry` covering `MobDisguise`, `PlayerDisguise`, and `MiscDisguise`
//!   with full option/flag parsing, preset expansion, expiry timers, and self-disguise toggles.
//! - Native Soulshale outbound PLAY packet hook (`soulshale_plugin::network::listen`) rewriting
//!   `add_entity`, `set_entity_data`, `set_equipment`, and `sound_entity`.
//! - Complete LibsDisguises command suite & `libsdisguises.*` permission nodes.
//! - Exported `morphdisguise.v1` C-ABI service via `abi_support::service::provide`.

pub mod commands;
pub mod config;
pub mod disguise;
pub mod packet_hook;
pub mod service;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use parking_lot::RwLock;
use soulshale_plugin::prelude::*;

use crate::commands::{PERM_SEETHROUGH, PendingEntityAction, PendingEntityQueue};
use crate::config::{MorphConfig, UserPreferences};
use crate::disguise::DisguiseRegistry;
use crate::service::MorphServiceState;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "morphdisguise";

/// Main concurrent plugin state for `morphdisguise`.
#[derive(Debug)]
pub struct MorphDisguise {
    data_dir: PathBuf,
    storage_dir: RwLock<PathBuf>,
    preferences_path: RwLock<PathBuf>,
    config: Arc<RwLock<MorphConfig>>,
    /// Lock-free disguise registry.
    pub registry: Arc<DisguiseRegistry>,
    /// Per-player pending `/disguiseentity` / `/undisguiseentity` click queue.
    pub pending_entities: Arc<PendingEntityQueue>,
    /// Number of successfully hooked outbound packet channels.
    pub hooked_packets: usize,
    load_warnings: Vec<String>,
}

impl MorphDisguise {
    /// Returns a cloned snapshot of the active [`MorphConfig`].
    pub fn config(&self) -> MorphConfig {
        self.config.read().clone()
    }

    /// Returns a printable display path for the active storage directory.
    pub fn storage_dir_display(&self) -> String {
        self.storage_dir.read().display().to_string()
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
        *self.config.write() = loaded.config;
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

    fn player_has_seethrough(player: Uuid) -> bool {
        let p = Player::new(player);
        p.has_permission(PERM_SEETHROUGH).unwrap_or(false)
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

        let config_arc = Arc::new(RwLock::new(loaded.config));
        let pending_entities = Arc::new(PendingEntityQueue::new());

        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        register_lifecycle_events(load)?;

        let hooked_packets =
            packet_hook::register_packet_hooks(Arc::clone(&registry), Arc::clone(&config_arc))?;

        service::set_global_state(Arc::new(MorphServiceState {
            registry: Arc::clone(&registry),
            config: Arc::clone(&config_arc),
            on_mutate: None,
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
            load_warnings: loaded.warnings,
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        abi_support::perms::register_perm_meta("morphdisguise.disguise.*", "Ngụy trang thành mọi loại mob/thực thể", "Disguise as any mob or entity type", "/d", 2);
        abi_support::perms::register_perm_meta("morphdisguise.disguise.player", "Ngụy trang thành người chơi khác", "Disguise as another player", "/d", 2);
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
        let _ = scheduler::every(Owner::Background, 100, 100, move |_| {
            let _ = reg.purge_expired(Instant::now());
            Ok(())
        });

        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, presets={}, translations={}, sound_groups={}, packet_hooks={}, service={})",
            env!("CARGO_PKG_VERSION"),
            self.storage_dir_display(),
            self.registry.presets().len(),
            self.config().translations.len(),
            self.config().sounds.groups.len(),
            self.hooked_packets,
            service::SERVICE_MORPHDISGUISE_V1,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        if self.config().commands.save_user_preferences {
            self.persist_preferences();
        }
        self.registry.set_enabled(false);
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
            let seethrough = MorphDisguise::player_has_seethrough(uuid);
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
            plugin.registry.unregister_player(uuid);
            Ok(())
        })?;

    // 3. PlayerDeath: clear active disguise on death.
    load.on::<event::PlayerDeath>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, e| {
            plugin.registry.remove_disguise(e.player());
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
                    plugin.registry.set_disguise(target, net_id, *spec);
                    let _ = Player::new(player).send(Text::mini(&format!(
                        "<green>Entity disguised as <gold>{label}</gold>.</green>"
                    )));
                }
                PendingEntityAction::Undisguise => {
                    if plugin.registry.remove_disguise(target).is_some() {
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
        let loaded = load_from_disk(&sibling_data_dir);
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
        let cfg = Arc::new(RwLock::new(MorphConfig::default()));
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
