//! `sitpose` — 1:1 native Rust Soulshale replacement for `GSit-3.5.1.jar`.
//!
//! Features:
//! - Direct config/lang/DB compatibility with sibling `../GSit/` (`config.yml`, `lang/*.yml`,
//!   `data/data.db` with exact `gsit_sit_toggle`, `gsit_player_toggle`, `gsit_crawl_toggle` tables).
//! - Right-click stair/slab/carpet/snow sitting with configurable tags, offsets, `bottom-part-only`,
//!   `empty-hand-only`, `max-distance`, `same-block-rest`, and `center-block`.
//! - Player-on-player stacking (`PlayerSit`) with `max-stack` and `sneak-ejects`.
//! - Pose (`/lay`, `/bellyflop`, `/spin`) and crawl (`/crawl` + double-sneak) session tracking.
//! - Clean session teardown on dismount, quit, death, world change, damage, block break, and disable.
//! - Exported `sitpose.v1` C-ABI service via `abi_support::service::provide`.

pub mod commands;
pub mod config;
pub mod engine;
pub mod service;
pub mod storage;

use std::path::PathBuf;
use std::sync::Arc;

use soulshale_plugin::abi::{hand, BlockPos};
use soulshale_plugin::prelude::*;

const INTERACT_USE_ON_BLOCK: u32 = 0;

use crate::commands::{PERM_PLAYER_SIT, PERM_SIT_CLICK};
use crate::config::match_seat_offset;
use crate::engine::{SessionKind, SitPoseEngine, StartOutcome, resolve_world_name};
use crate::service::SitPoseServiceState;
use crate::storage::ToggleKind;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "sitpose";

/// Main concurrent plugin handle for `sitpose`.
#[derive(Debug)]
pub struct SitPose {
    /// Core thread-safe sitting/posing/crawling engine.
    pub engine: Arc<SitPoseEngine>,
}

impl ConcurrentPlugin for SitPose {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/sitpose"));
        let engine = Arc::new(SitPoseEngine::new(data_dir)?);

        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        register_events(load)?;

        service::set_global_state(Arc::new(SitPoseServiceState {
            engine: Arc::clone(&engine),
        }));
        service::provide()?;

        Ok(Self { engine })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        register_permission_meta();
        for warn in self.engine.warnings() {
            soulshale_plugin::warn!("{PLUGIN_ID}: {warn}");
        }
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, service={})",
            env!("CARGO_PKG_VERSION"),
            self.engine.config_dir().display(),
            service::SERVICE_SITPOSE_V1,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        let _ = service::withdraw();
        service::clear_global_state();
        self.engine.shutdown();
        Ok(())
    }
}

fn register_events(load: &mut Load<SitPose, soulshale_plugin::Concurrent>) -> Result<()> {
    // Right-click block to sit.
    load.on::<event::PlayerInteract>()
        .priority(Priority::NORMAL)
        .handle(|plugin, ctx, e| {
            if e.action() != INTERACT_USE_ON_BLOCK || e.hand() != hand::MAIN {
                return Ok(());
            }
            let player = e.player();
            let cfg = plugin.engine.config();
            if !plugin.engine.is_toggle_enabled(ToggleKind::Sit, player) {
                return Ok(());
            }
            let p = Player::new(player);
            if !commands::has_perm(player, PERM_SIT_CLICK) {
                return Ok(());
            }
            if cfg.sit.empty_hand_only && !e.item().is_empty() {
                return Ok(());
            }
            let world_name = resolve_world_name(e.world());
            if !cfg.is_world_allowed(&world_name) {
                return Ok(());
            }
            let bp: BlockPos = e.pos();
            if cfg.sit.max_distance > 0.0
                && let Ok(loc) = ctx.entity(player).location()
            {
                let dx = loc.pos.x - (f64::from(bp.x) + 0.5);
                let dy = loc.pos.y - (f64::from(bp.y) + 0.5);
                let dz = loc.pos.z - (f64::from(bp.z) + 0.5);
                if dx * dx + dy * dy + dz * dz > cfg.sit.max_distance * cfg.sit.max_distance {
                    return Ok(());
                }
            }
            let state = soulshale_plugin::BlockState(e.state());
            let Ok(kind_key) = state.kind() else {
                return Ok(());
            };
            let Ok(block_id) = kind_key.name() else {
                return Ok(());
            };
            let props = state.properties().unwrap_or_default();
            let Some(seat_pos) = match_seat_offset(&cfg, &block_id, bp.x, bp.y, bp.z, &props) else {
                return Ok(());
            };
            let origin = ctx.entity(player).location().ok();
            let yaw = origin.as_ref().map(|l| l.yaw).unwrap_or(0.0);
            // Clean up any previous live session/seat BEFORE spawning a replacement seat.
            let _ = plugin.engine.end_session_live(ctx, player);
            let seat_entity = plugin
                .engine
                .try_spawn_and_mount_seat(ctx, e.world(), player, seat_pos, yaw);

            match plugin.engine.start_session(
                player,
                &world_name,
                SessionKind::Sit {
                    block: Some(bp),
                    seat_entity,
                },
                origin,
            ) {
                StartOutcome::Started | StartOutcome::EndedPrevious => {
                    if cfg.custom_message {
                        let _ = p.action_bar(Text::legacy(&plugin.engine.msg("action-sit-info")));
                    }
                }
                StartOutcome::BlockOccupied => {
                    if let Some(seat) = seat_entity {
                        let _ = ctx.entity(seat).remove();
                    }
                    let _ = p.send(Text::legacy(&plugin.engine.msg("action-sit-kick-error")));
                }
                StartOutcome::WorldBlocked | StartOutcome::StackLimitReached => {
                    if let Some(seat) = seat_entity {
                        let _ = ctx.entity(seat).remove();
                    }
                }
            }
            Ok(())
        })?;

    // Right-click another player to sit on them.
    load.on::<event::PlayerInteractEntity>()
        .priority(Priority::NORMAL)
        .handle(|plugin, ctx, e| {
            if e.hand() != hand::MAIN {
                return Ok(());
            }
            let cfg = plugin.engine.config();
            if !cfg.player_sit.allow_sit {
                return Ok(());
            }
            let player = e.player();
            if !plugin.engine.is_toggle_enabled(ToggleKind::PlayerSit, player) {
                return Ok(());
            }
            let p = Player::new(player);
            if !commands::has_perm(player, PERM_PLAYER_SIT) {
                return Ok(());
            }
            if cfg.player_sit.empty_hand_only && !e.item().is_empty() {
                return Ok(());
            }
            let host = e.entity();
            if host.to_u128() == player.to_u128() || host.to_u128() == 0 {
                return Ok(());
            }
            let host_is_player = Player::online()
                .ok()
                .is_some_and(|list| list.iter().any(|info| info.uuid().to_u128() == host.to_u128()));
            if !host_is_player && !cfg.player_sit.allow_sit_npc {
                return Ok(());
            }
            let world_name = crate::engine::player_world_name(player);
            let origin = ctx.entity(player).location().ok();
            if cfg.player_sit.max_distance > 0.0
                && let (Some(p_loc), Ok(h_loc)) = (&origin, ctx.entity(host).location())
            {
                let dx = p_loc.pos.x - h_loc.pos.x;
                let dy = p_loc.pos.y - h_loc.pos.y;
                let dz = p_loc.pos.z - h_loc.pos.z;
                if dx * dx + dy * dy + dz * dz
                    > cfg.player_sit.max_distance * cfg.player_sit.max_distance
                {
                    return Ok(());
                }
            }
            let _ = plugin.engine.end_session_live(ctx, player);
            match plugin
                .engine
                .start_session(player, &world_name, SessionKind::PlayerSit { host }, origin)
            {
                StartOutcome::Started | StartOutcome::EndedPrevious => {
                    let _ = ctx.entity(player).mount(host);
                    if cfg.custom_message {
                        let _ = p.action_bar(Text::legacy(
                            &plugin.engine.msg("action-playersit-info"),
                        ));
                    }
                }
                _ => {}
            }
            Ok(())
        })?;

    // Sneak: stand up, eject passengers, or trigger double-sneak crawl.
    load.on::<event::PlayerToggleSneak>()
        .priority(Priority::MONITOR)
        .handle(|plugin, ctx, e| {
            if !e.on() {
                return Ok(());
            }
            let player = e.player();
            let cfg = plugin.engine.config();

            if cfg.player_sit.sneak_ejects {
                plugin.engine.eject_passengers_live(ctx, player);
            }

            if let Some(session) = plugin.engine.get_session(player) {
                let should_stand = if session.is_crawling() {
                    cfg.crawl.get_up_sneak
                } else {
                    cfg.get_up_sneak
                };
                if should_stand {
                    let _ = plugin.engine.end_session_live(ctx, player);
                }
                return Ok(());
            }

            if cfg.crawl.double_sneak
                && plugin.engine.is_toggle_enabled(ToggleKind::Crawl, player)
                && plugin.engine.record_sneak_and_check_double(player)
                && let Ok(loc) = ctx.entity(player).location()
                && loc.pitch >= 80.0
            {
                let world_name = crate::engine::player_world_name(player);
                if matches!(
                    plugin.engine.start_session(
                        player,
                        &world_name,
                        SessionKind::Crawl { marker_block: None },
                        Some(loc),
                    ),
                    StartOutcome::Started | StartOutcome::EndedPrevious
                ) && cfg.custom_message
                {
                    plugin.engine.apply_player_pose(ctx, player, 3);
                    let _ = Player::new(player)
                        .action_bar(Text::legacy(&plugin.engine.msg("action-crawl-info")));
                }
            }
            Ok(())
        })?;

    // Dismount cleanup.
    load.on::<event::VehicleExit>()
        .priority(Priority::MONITOR)
        .skip_own()
        .handle(|plugin, ctx, e| {
            let passenger = e.passenger();
            if plugin.engine.get_session(passenger).is_some() {
                let _ = plugin.engine.end_session_on_vehicle_exit(ctx, passenger);
            }
            Ok(())
        })?;

    // Block break beneath seat cleanup.
    load.on::<event::BlockBreak>()
        .priority(Priority::MONITOR)
        .handle(|plugin, ctx, e| {
            let cfg = plugin.engine.config();
            if !cfg.get_up_break {
                return Ok(());
            }
            let world_name = resolve_world_name(e.world());
            if let Some(player) = plugin.engine.player_at_block(&world_name, e.pos()) {
                let _ = plugin.engine.end_session_live(ctx, player);
            }
            Ok(())
        })?;

    // Damage stand-up when configured.
    load.on::<event::EntityDamage>()
        .priority(Priority::MONITOR)
        .handle(|plugin, ctx, e| {
            if !plugin.engine.config().get_up_damage {
                return Ok(());
            }
            let entity = e.entity();
            if plugin.engine.get_session(entity).is_some() {
                let _ = plugin.engine.end_session_live(ctx, entity);
            }
            Ok(())
        })?;

    // Command blacklist enforcement while active.
    load.on::<event::PlayerCommand>()
        .priority(Priority::HIGH)
        .handle(|plugin, _ctx, e| {
            let player = e.player();
            if plugin.engine.get_session(player).is_none() {
                return Ok(());
            }
            let cfg = plugin.engine.config();
            if cfg.is_command_blocked(e.text()) {
                e.cancel();
                let _ = Player::new(player)
                    .send(Text::legacy(&plugin.engine.msg("action-blocked-error")));
            }
            Ok(())
        })?;

    // Quit, death, world change cleanup.
    load.on::<event::PlayerLeave>()
        .priority(Priority::MONITOR)
        .handle(|plugin, ctx, e| {
            let player = e.player();
            plugin.engine.evict_player_transient(player);
            plugin.engine.eject_passengers_live(ctx, player);
            let _ = plugin.engine.end_session_live(ctx, player);
            Ok(())
        })?;

    load.on::<event::PlayerDeath>()
        .priority(Priority::MONITOR)
        .handle(|plugin, ctx, e| {
            let player = e.player();
            plugin.engine.eject_passengers_live(ctx, player);
            let _ = plugin.engine.end_session_live(ctx, player);
            Ok(())
        })?;

    load.on::<event::PlayerChangeWorld>()
        .priority(Priority::MONITOR)
        .handle(|plugin, ctx, e| {
            let player = e.player();
            plugin.engine.eject_passengers_live(ctx, player);
            let _ = plugin.engine.end_session_live(ctx, player);
            Ok(())
        })?;

    Ok(())
}

soulshale_plugin::export_plugin!(concurrent SitPose);


/// Submits permission metadata to `permcore.meta.v1` when available.
pub(crate) fn register_permission_meta() {
    const META: &[(&str, &str, &str, &str, u32)] = &[
        ("sitpose.admin", "Quản trị toàn bộ SitPose (ngồi, nằm, bò, xoay)", "Administer SitPose (sit, lay, crawl, spin)", "/sitpose", 2),
        ("sitpose.reload", "Tải lại cấu hình SitPose", "Reload SitPose configuration", "/sitpose reload", 2),
        ("sitpose.sit", "Dùng lệnh ngồi /sit", "Use /sit command", "/sit", 1),
        ("sitpose.sitclick", "Chuột phải để ngồi lên bậc/ghế", "Right-click blocks to sit", "/sit", 1),
        ("sitpose.lay", "Dùng lệnh nằm /lay", "Use /lay command", "/lay", 1),
        ("sitpose.layback", "Dùng lệnh nằm ngửa /layback", "Use /layback command", "/layback", 1),
        ("sitpose.bellyflop", "Dùng lệnh nằm sấp /bellyflop", "Use /bellyflop command", "/bellyflop", 1),
        ("sitpose.spin", "Dùng lệnh xoay /spin", "Use /spin command", "/spin", 1),
        ("sitpose.crawl", "Dùng lệnh bò /crawl", "Use /crawl command", "/crawl", 1),
        ("sitpose.playersit", "Ngồi lên người chơi khác", "Sit on other players", "/psit", 1),
    ];
    for &(node, desc_vi, desc_en, command, default_val) in META {
        abi_support::perms::register_perm_meta(node, desc_vi, desc_en, command, default_val);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;
    use std::path::Path;
    use std::ptr;

    use abi_support::service::validate_table_header;
    use soulshale_abi::{Bool, status};

    use crate::config::{
        LangBundle, MaterialRule, SitPoseConfig, load_from_dir, match_seat_offset,
        matches_block_tag,
    };
    use crate::engine::{PoseKind, SessionKind, SitPoseEngine, StartOutcome};
    use crate::service::{
        SERVICE_SITPOSE_V1, SITPOSE_SERVICE_V1, SitPoseServiceV1, clear_global_state,
        set_global_state,
    };
    use crate::storage::{SitStore, ToggleKind, parse_uuid, uuid_to_dashed};

    fn uid(n: u64) -> Uuid {
        Uuid { hi: 0xABCD, lo: n }
    }

    fn test_engine(cfg: SitPoseConfig) -> SitPoseEngine {
        let store = SitStore::open_in_memory().expect("in-memory sqlite");
        SitPoseEngine::from_parts(
            PathBuf::from("test_data"),
            PathBuf::from("test_cfg"),
            cfg,
            LangBundle::default(),
            store,
        )
    }

    #[test]
    fn parse_real_lab_gsit_config_and_lang_readonly() {
        let lab_dir = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\GSit");
        if !lab_dir.join("config.yml").is_file() {
            return;
        }
        let loaded = load_from_dir(lab_dir);
        assert!(
            loaded.warnings.is_empty(),
            "unexpected warnings: {:?}",
            loaded.warnings
        );
        let cfg = &loaded.config;
        assert_eq!(cfg.lang, "en_us");
        assert!(cfg.client_lang);
        assert!(!cfg.get_up_damage);
        assert!(cfg.get_up_sneak);
        assert!(!cfg.get_up_return);
        assert!(cfg.get_up_break);
        assert!(!cfg.allow_unsafe);
        assert!(!cfg.same_block_rest);
        assert!(cfg.center_block);
        assert!(cfg.custom_message);
        assert_eq!(cfg.sit.sit_materials.len(), 7);
        assert!(cfg.sit.bottom_part_only);
        assert!(cfg.sit.empty_hand_only);
        assert!(cfg.sit.default_sit_mode);
        assert!(cfg.player_sit.allow_sit);
        assert!(cfg.player_sit.sneak_ejects);
        assert!(cfg.crawl.default_crawl_mode);
        assert!(cfg.is_command_blocked("/skin steve"));
        assert!(cfg.is_command_blocked("nick Bob"));
        assert!(!cfg.is_command_blocked("/spawn"));

        assert!(!loaded.lang.prefix.is_empty(), "GSit lang prefix must be non-empty");
        assert!(
            loaded.lang.get("plugin-reload").contains(&loaded.lang.prefix),
            "plugin-reload message should carry configured prefix"
        );
        assert!(loaded.lang.get("command-gsit-toggle-on").contains("sit"));
    }

    #[test]
    fn verify_real_lab_gsit_db_schema_parity() {
        let db_path = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\GSit\data\data.db");
        if !db_path.is_file() {
            return;
        }
        let conn = rusqlite::Connection::open_with_flags(
            db_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .expect("open lab db read-only");
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
            .expect("query tables");
        let tables: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .expect("map")
            .collect::<std::result::Result<_, _>>()
            .expect("collect");
        assert!(tables.contains(&"gsit_sit_toggle".to_owned()));
        assert!(tables.contains(&"gsit_player_toggle".to_owned()));
        assert!(tables.contains(&"gsit_crawl_toggle".to_owned()));
    }

    #[test]
    fn material_tags_and_seat_offsets() {
        let mut cfg = SitPoseConfig::default();
        assert!(matches_block_tag("stairs", "oak_stairs"));
        assert!(matches_block_tag("stairs", "minecraft:deepslate_tile_stairs"));
        assert!(!matches_block_tag("stairs", "oak_slab"));
        assert!(matches_block_tag("slabs", "stone_brick_slab"));
        assert!(matches_block_tag("carpets", "red_carpet"));
        assert!(matches_block_tag("wool_carpets", "white_carpet"));

        // Bottom stair allowed and centered.
        let s = match_seat_offset(
            &cfg,
            "minecraft:oak_stairs",
            10,
            64,
            -5,
            &[("half".to_owned(), "bottom".to_owned())],
        )
        .expect("bottom stair seat");
        assert_eq!(s.x, 10.5);
        assert_eq!(s.y, 64.5);
        assert_eq!(s.z, -4.5);

        // Top stair blocked when bottom-part-only is true.
        assert!(
            match_seat_offset(
                &cfg,
                "oak_stairs",
                10,
                64,
                -5,
                &[("half".to_owned(), "top".to_owned())],
            )
            .is_none()
        );

        // Top slab allowed when bottom-part-only is false.
        cfg.sit.bottom_part_only = false;
        let top_slab = match_seat_offset(
            &cfg,
            "stone_slab",
            0,
            70,
            0,
            &[("type".to_owned(), "top".to_owned())],
        )
        .expect("top slab allowed");
        assert_eq!(top_slab.y, 71.0);

        // Carpet height offset.
        let carpet = match_seat_offset(&cfg, "moss_carpet", 1, 65, 2, &[]).expect("carpet");
        assert!((carpet.y - 65.0625).abs() < 1e-6);

        // Custom `;offset`.
        cfg.sit
            .sit_materials
            .push(MaterialRule::parse("emerald_block;0.25").expect("rule"));
        let custom = match_seat_offset(&cfg, "emerald_block", 0, 64, 0, &[]).expect("custom");
        assert!((custom.y - 65.25).abs() < 1e-6);

        // Material blacklist blocks sitting.
        cfg.material_blacklist.insert("oak_stairs".to_owned());
        assert!(match_seat_offset(&cfg, "oak_stairs", 10, 64, -5, &[]).is_none());
    }

    #[test]
    fn toggle_persistence_round_trip() {
        let store = SitStore::open_in_memory().expect("store");
        let p = uid(42);
        let dashed = uuid_to_dashed(p);
        assert_eq!(parse_uuid(&dashed).map(|u| u.to_u128()), Some(p.to_u128()));

        for kind in [ToggleKind::Sit, ToggleKind::PlayerSit, ToggleKind::Crawl] {
            assert!(!store.contains(kind, p).expect("initial"));
            store.set_present(kind, p, true).expect("insert");
            assert!(store.contains(kind, p).expect("after insert"));
            // Idempotent double insert.
            store.set_present(kind, p, true).expect("insert dup");
            assert_eq!(store.load_all(kind).expect("load_all").len(), 1);
            store.set_present(kind, p, false).expect("delete");
            assert!(!store.contains(kind, p).expect("after delete"));
        }

        // Engine honors default-*-mode inversion.
        let mut cfg = SitPoseConfig::default();
        cfg.sit.default_sit_mode = true;
        let engine = test_engine(cfg);
        assert!(engine.is_toggle_enabled(ToggleKind::Sit, p));
        assert!(!engine.flip_toggle(ToggleKind::Sit, p));
        assert!(!engine.is_toggle_enabled(ToggleKind::Sit, p));
        assert!(engine.flip_toggle(ToggleKind::Sit, p));
        assert!(engine.is_toggle_enabled(ToggleKind::Sit, p));
    }

    #[test]
    fn session_lifecycle_and_block_occupancy() {
        let mut cfg = SitPoseConfig {
            same_block_rest: true,
            ..SitPoseConfig::default()
        };
        cfg.player_sit.max_stack = 2;
        cfg.world_blacklist.insert("nether_blocked".to_owned());
        let engine = test_engine(cfg);

        let p1 = uid(1);
        let p2 = uid(2);
        let p3 = uid(3);
        let seat1 = uid(100);
        let bp = BlockPos { x: 5, y: 64, z: 5 };

        assert_eq!(
            engine.start_session(
                p1,
                "nether_blocked",
                SessionKind::Sit {
                    block: Some(bp),
                    seat_entity: Some(seat1),
                },
                None,
            ),
            StartOutcome::WorldBlocked
        );

        assert_eq!(
            engine.start_session(
                p1,
                "world",
                SessionKind::Sit {
                    block: Some(bp),
                    seat_entity: Some(seat1),
                },
                None,
            ),
            StartOutcome::Started
        );
        assert!(engine.is_sitting(p1));
        assert!(!engine.is_crawling(p1));
        assert!(!engine.is_posing(p1));
        assert_eq!(engine.player_by_seat(seat1).map(|u| u.to_u128()), Some(p1.to_u128()));
        assert_eq!(engine.player_at_block("world", bp).map(|u| u.to_u128()), Some(p1.to_u128()));

        // Same block occupied by p1 blocks p2.
        assert_eq!(
            engine.start_session(
                p2,
                "world",
                SessionKind::Sit {
                    block: Some(bp),
                    seat_entity: None,
                },
                None,
            ),
            StartOutcome::BlockOccupied
        );

        // Pose replaces sit cleanly.
        assert_eq!(
            engine.start_session(
                p1,
                "world",
                SessionKind::Pose {
                    pose: PoseKind::Lay,
                    block: None,
                    seat_entity: None,
                },
                None,
            ),
            StartOutcome::Started
        );
        assert!(engine.is_posing(p1));
        assert!(!engine.is_sitting(p1));
        assert_eq!(engine.player_by_seat(seat1).map(|u| u.to_u128()), None);

        // Player-sit stack limit of 2.
        assert_eq!(
            engine.start_session(p2, "world", SessionKind::PlayerSit { host: p1 }, None),
            StartOutcome::Started
        );
        assert_eq!(
            engine.start_session(p3, "world", SessionKind::PlayerSit { host: p2 }, None),
            StartOutcome::StackLimitReached
        );
        let passengers: Vec<u128> = engine.passengers_of(p1).into_iter().map(|u| u.to_u128()).collect();
        assert_eq!(passengers, vec![p2.to_u128()]);

        let stats = engine.stats();
        assert_eq!(stats.posing, 1);
        assert_eq!(stats.sitting, 1);
        assert_eq!(stats.crawling, 0);

        engine.shutdown();
        assert_eq!(engine.stats().total, 0);
    }

    #[test]
    fn service_v1_abi_layout_and_calls() {
        assert_eq!(offset_of!(SitPoseServiceV1, header), 0);
        assert_eq!(SERVICE_SITPOSE_V1, "sitpose.v1");
        let raw_ptr = (&raw const SITPOSE_SERVICE_V1).cast::<std::ffi::c_void>();
        // SAFETY: `SITPOSE_SERVICE_V1` is a valid static `#[repr(C)]` service table.
        let _svc = unsafe { validate_table_header::<SitPoseServiceV1>(raw_ptr, 1, 1) }
            .expect("valid sitpose.v1 table");

        let engine = Arc::new(test_engine(SitPoseConfig::default()));
        let p = uid(99);
        engine.start_session(
            p,
            "world",
            SessionKind::Crawl { marker_block: None },
            None,
        );

        set_global_state(Arc::new(SitPoseServiceState {
            engine: Arc::clone(&engine),
        }));

        let mut sitting: Bool = 0;
        let mut crawling: Bool = 0;
        let mut posing: Bool = 0;

        // SAFETY: Valid non-null pointers to stack locals.
        unsafe {
            assert_eq!(
                (SITPOSE_SERVICE_V1.is_sitting)(p, ptr::null_mut()),
                status::INVALID_ARGUMENT
            );
            assert_eq!((SITPOSE_SERVICE_V1.is_sitting)(p, &mut sitting), status::OK);
            assert_eq!(
                (SITPOSE_SERVICE_V1.is_crawling)(p, &mut crawling),
                status::OK
            );
            assert_eq!((SITPOSE_SERVICE_V1.is_posing)(p, &mut posing), status::OK);
        }
        assert_eq!(sitting, 0);
        assert_eq!(crawling, 1);
        assert_eq!(posing, 0);

        clear_global_state();
    }
}
