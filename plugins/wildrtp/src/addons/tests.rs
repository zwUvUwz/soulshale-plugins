//! Comprehensive unit tests for integrated `wildrtp::addons` (real lab compatibility, SQLite parity,
//! portal AABB hit testing + preview, flashback countdown + actionbar, logger round-trip, party RTP,
//! and direct in-process event handling).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::RwLock;
use rusqlite::Connection;
use uuid::Uuid as StdUuid;

use crate::addons::commands::{parse_logger_args, parse_magicstick_target};
use crate::addons::config::{
    AddonsConfig, FlashbackWarning, PluginConfig, java_date_format_to_chrono,
    normalize_material_key,
};
use crate::addons::error::AddonsError;
use crate::addons::flashback::{FlashbackManager, FlashbackTickAction, format_actionbar_countdown};
use crate::addons::locale::LocaleRegistry;
use crate::addons::portals::{PortalManager, PortalRegion};
use crate::addons::storage::{LoggerStorage, PortalsStorage, StoredLocation, append_text_log};
use crate::addons::{AddonEngine, AddonsRuntimeSnapshot, RtpEventData, format_event_commands};

/// Creates a unique temporary directory under `std::env::temp_dir()` for isolated test I/O.
struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "wildrtp_addons_{prefix}_{}",
            StdUuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).expect("create temp test dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn lab_addons_dir() -> PathBuf {
    PathBuf::from(r"d:\MC\MC_Soulshale_Test\run\plugins\BetterRTPAddons")
}

#[test]
fn parses_real_lab_betterrtpaddons_config_yml() {
    let cfg_path = lab_addons_dir().join("config.yml");
    assert!(
        cfg_path.is_file(),
        "expected real lab config at {}",
        cfg_path.display()
    );
    let raw = fs::read_to_string(&cfg_path).expect("read lab config.yml");
    let cfg = AddonsConfig::from_yaml_str(&raw).expect("parse lab config.yml");

    assert_eq!(cfg.language_file, "en.yml");
    assert!(!cfg.flashback.enabled);
    assert_eq!(cfg.flashback.delay_seconds, 600);
    assert_eq!(cfg.flashback.warnings.len(), 3);
    assert_eq!(cfg.flashback.warnings[0].seconds_left, 600);
    assert_eq!(cfg.flashback.warnings[1].seconds_left, 60);
    assert_eq!(cfg.flashback.warnings[2].seconds_left, 1);

    assert!(cfg.logger.enabled);
    assert!(cfg.logger.log_to_console);
    assert_eq!(cfg.logger.format, "yyyy-MM-dd HH:mm:ss");

    assert!(cfg.portals.enabled);
    assert!(cfg.portals.ignore_delay);
    assert!(cfg.portals.ignore_cooldown);

    assert!(cfg.extra_effects.enabled);
    assert!(cfg.extra_effects.y_offset_enabled);
    assert_eq!(cfg.extra_effects.y_offset, 50);

    assert!(!cfg.magic_stick.enabled);
    assert!(cfg.magic_stick.give_first_join);
    assert_eq!(cfg.magic_stick.first_join_amount, 1);
    assert_eq!(cfg.magic_stick.item_material, "Stick");
    assert!(cfg.magic_stick.take);
    assert_eq!(cfg.magic_stick.item_lore.len(), 3);

    assert!(!cfg.commands.enabled);
    assert!(cfg.commands.on_teleport_enabled);
    assert_eq!(cfg.commands.on_teleport_commands.len(), 1);
    assert!(!cfg.commands.on_cancelled_enabled);

    assert!(cfg.parties.enabled);

    assert!(!cfg.rtp_menu.enabled);
    assert_eq!(cfg.rtp_menu.title, "Choose World");
    assert_eq!(cfg.rtp_menu.lines, 3);
    assert_eq!(cfg.rtp_menu.world_list.len(), 2);
    assert_eq!(cfg.rtp_menu.world_list[0].world, "world");
    assert_eq!(cfg.rtp_menu.world_list[0].slot, 3);
    assert_eq!(cfg.rtp_menu.world_list[1].world, "world_nether");
    assert_eq!(cfg.rtp_menu.world_list[1].slot, 5);
}

#[test]
fn parses_real_lab_lang_en_yml_and_substitutes_placeholders() {
    let dir = lab_addons_dir();
    assert!(dir.join("lang").join("en.yml").is_file());
    let locale = LocaleRegistry::load(&dir, &dir, "en.yml");
    assert_eq!(locale.language_file(), "en.yml");
    assert!(locale.source_path().is_some());

    let created = locale.raw(
        "Portals.Created.Confirmation.Destination",
        &[("name", "spawn_gate"), ("world", "world_nether")],
    );
    assert!(created.contains("spawn_gate"));
    assert!(created.contains("world_nether"));

    let enabled = locale.raw("Addons.List.Enabled", &[("addon", "Logger")]);
    assert!(enabled.contains("Logger"));
    assert!(enabled.contains("Enabled"));
}

#[test]
fn parses_extended_addon_config_aliases_and_sibling_dir_discovery() {
    let yaml = r#"
Language-File: en
ExtraCommands:
  Enabled: true
  Commands:
    - "say %player_name% landed in %world%"
Interfaces:
  Enabled: true
  Title: "Select Arena"
  Lines: 4
FirstJoin:
  Enabled: true
  World: "survival"
  BypassCooldown: true
  BypassCost: true
  DelayTicks: 40
Worlds:
  Enabled: true
  world: true
  world_the_end: false
Party:
  Enabled: false
"#;
    let cfg = AddonsConfig::from_yaml_str(yaml).expect("parse extended aliases");
    assert!(cfg.commands.enabled);
    assert_eq!(
        cfg.commands.on_teleport_commands,
        vec!["say %player_name% landed in %world%"]
    );
    assert!(cfg.rtp_menu.enabled);
    assert_eq!(cfg.rtp_menu.title, "Select Arena");
    assert_eq!(cfg.rtp_menu.lines, 4);
    assert!(cfg.first_join.enabled);
    assert_eq!(cfg.first_join.world, "survival");
    assert_eq!(cfg.first_join.delay_ticks, 40);
    assert!(cfg.worlds.enabled);
    assert_eq!(cfg.worlds.overrides.get("world"), Some(&true));
    assert_eq!(cfg.worlds.overrides.get("world_the_end"), Some(&false));
    assert!(!cfg.parties.enabled);

    // Sibling discovery: plugins/wildrtp-addons -> ../BetterRTPAddons
    let tmp = TempDir::new("sibling");
    let sibling = tmp.path().join("BetterRTPAddons");
    let plugin_dir = tmp.path().join("wildrtp-addons");
    fs::create_dir_all(&sibling).expect("mkdir sibling");
    fs::create_dir_all(&plugin_dir).expect("mkdir plugin_dir");
    let pcfg = PluginConfig::default();
    assert_eq!(pcfg.resolve_addons_dir(&plugin_dir), sibling);
}

#[test]
fn real_lab_sqlite_databases_match_exact_schema_and_round_trip_on_copy() {
    let tmp = TempDir::new("lab_db_copy");
    let src_logger = lab_addons_dir().join("data").join("addon_logger.db");
    let src_portals = lab_addons_dir().join("data").join("addon_portals.db");
    assert!(src_logger.is_file());
    assert!(src_portals.is_file());

    let dst_logger = tmp.path().join("addon_logger.db");
    let dst_portals = tmp.path().join("addon_portals.db");
    fs::copy(&src_logger, &dst_logger).expect("copy logger db");
    fs::copy(&src_portals, &dst_portals).expect("copy portals db");

    // Verify exact BRTP_Data columns in logger DB
    {
        let conn = Connection::open(&dst_logger).expect("open logger db");
        let mut stmt = conn
            .prepare("PRAGMA table_info(BRTP_Data)")
            .expect("pragma table_info");
        let cols: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .expect("query cols")
            .map(|c| c.expect("col"))
            .collect();
        assert_eq!(
            cols,
            vec!["log_id", "uuid", "name", "location_from", "location_to"]
        );
    }

    // Verify exact BRTP_Data columns in portals DB
    {
        let conn = Connection::open(&dst_portals).expect("open portals db");
        let mut stmt = conn
            .prepare("PRAGMA table_info(BRTP_Data)")
            .expect("pragma table_info");
        let cols: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .expect("query cols")
            .map(|c| c.expect("col"))
            .collect();
        assert_eq!(cols, vec!["name", "location_1", "location_2", "world"]);
    }

    // Open copied DBs with our stores and verify read/write parity
    let logger_store = LoggerStorage::open(&dst_logger).expect("open LoggerStorage");
    let u = StdUuid::new_v4();
    let log_id = logger_store
        .insert_rtp(
            u,
            "Steve",
            &StoredLocation::new("world", 0.0, 64.0, 0.0, 0.0, 0.0),
            &StoredLocation::new("world", 512.5, 72.0, -300.25, 0.0, 0.0),
        )
        .expect("insert rtp log");
    assert!(log_id >= 1);
    let rows = logger_store
        .recent_logs(Some("steve"), 5)
        .expect("query logger");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name, "Steve");
    assert_eq!(rows[0].uuid, u.hyphenated().to_string());

    let portals_store = Arc::new(PortalsStorage::open(&dst_portals).expect("open PortalsStorage"));
    let pm = PortalManager::new(Arc::clone(&portals_store)).expect("init PortalManager");
    pm.create_portal(
        "spawn_rtp",
        &StoredLocation::block("world", 10, 64, 10),
        &StoredLocation::block("world", 12, 67, 12),
        Some("world_nether"),
    )
    .expect("create portal");
    assert_eq!(pm.len(), 1);
    assert_eq!(portals_store.count().expect("portal count"), 1);
}

#[test]
fn stored_location_parses_multiple_formats_cleanly() {
    let a = StoredLocation::parse("world,10.5,64.0,-20.25").expect("csv 4");
    assert_eq!(a.world, "world");
    assert_eq!(a.block_coords(), (10, 64, -21));

    let b = StoredLocation::parse("world_nether,1,70,2,90.0,-15.0").expect("csv 6");
    assert_eq!(b.world, "world_nether");
    assert!((b.yaw - 90.0).abs() < 1e-4);
    assert!((b.pitch + 15.0).abs() < 1e-4);

    let c = StoredLocation::parse("x: 604, y: 71, z: 170, world: world").expect("kv");
    assert_eq!(c.world, "world");
    assert_eq!(c.block_coords(), (604, 71, 170));

    let d = StoredLocation::parse(r#"{"world":"world_the_end","x":-50,"y":60,"z":80}"#)
        .expect("json");
    assert_eq!(d.world, "world_the_end");
    assert_eq!(d.block_coords(), (-50, 60, 80));

    let encoded = b.encode();
    let reparsed = StoredLocation::parse(&encoded).expect("round-trip");
    assert_eq!(reparsed.world, b.world);
    assert_eq!(reparsed.block_coords(), b.block_coords());

    assert!(StoredLocation::parse("").is_err());
    assert!(StoredLocation::parse("not_a_location").is_err());
}

#[test]
fn portal_aabb_hit_testing_selection_lifecycle_and_debounce() {
    let storage = Arc::new(PortalsStorage::open_in_memory().expect("mem portals db"));
    let mgr = PortalManager::new(Arc::clone(&storage)).expect("portal mgr");

    let admin = StdUuid::new_v4();
    // Inverted corners including negative coordinates
    assert!(!mgr.set_loc1(admin, StoredLocation::block("world", -5, 70, 20)));
    assert!(mgr.set_loc2(admin, StoredLocation::block("world", -10, 64, 15)));

    let created = mgr
        .create_from_selection(admin, "WestGate", Some("world_nether"))
        .expect("create from selection");
    assert_eq!(created.min_x, -10);
    assert_eq!(created.max_x, -5);
    assert_eq!(created.min_y, 64);
    assert_eq!(created.max_y, 70);
    assert_eq!(created.min_z, 15);
    assert_eq!(created.max_z, 20);

    // Duplicate name rejected (case-insensitive)
    let dup_err = mgr
        .create_portal(
            "westgate",
            &StoredLocation::block("world", 0, 64, 0),
            &StoredLocation::block("world", 1, 65, 1),
            None,
        )
        .expect_err("duplicate rejected");
    assert!(matches!(dup_err, AddonsError::PortalAlreadyExists(_)));

    // Hit tests: corners, fractional interior, outside, wrong world
    assert!(mgr.find_at("world", -10.0, 64.0, 15.0).is_some());
    assert!(mgr.find_at("world", -5.99, 70.99, 20.99).is_some());
    assert!(mgr.find_at("world", -7.5, 67.2, 17.8).is_some());
    assert!(mgr.find_at("world", -10.01, 64.0, 15.0).is_none());
    assert!(mgr.find_at("world", -4.0, 64.0, 15.0).is_none());
    assert!(mgr.find_at("world", -7.5, 63.99, 17.8).is_none());
    assert!(mgr.find_at("world_nether", -7.5, 67.2, 17.8).is_none());

    // Debounce check
    let player = StdUuid::new_v4();
    assert!(mgr.try_acquire_trigger(player, 2_000, 10_000));
    assert!(!mgr.try_acquire_trigger(player, 2_000, 11_500));
    assert!(mgr.try_acquire_trigger(player, 2_000, 12_000));

    // Reload from DB preserves portal
    let mgr2 = PortalManager::new(storage).expect("reload mgr2");
    assert_eq!(mgr2.len(), 1);
    assert!(mgr2.find_at("world", -7.0, 66.0, 17.0).is_some());

    // Remove portal
    let removed = mgr2.remove_portal("westgate").expect("remove");
    assert_eq!(removed.name, "WestGate");
    assert!(mgr2.is_empty());
    assert!(matches!(
        mgr2.remove_portal("westgate"),
        Err(AddonsError::PortalNotFound(_))
    ));

    // Mismatched worlds rejected
    let mismatch = PortalRegion::from_corners(
        "bad",
        &StoredLocation::block("world", 0, 64, 0),
        &StoredLocation::block("world_nether", 5, 66, 5),
        None,
    );
    assert!(matches!(
        mismatch,
        Err(AddonsError::InvalidPortalSelection(_))
    ));
}

#[test]
fn flashback_warnings_expiration_and_manual_return() {
    let fb = FlashbackManager::new();
    let p1 = StdUuid::new_v4();
    let p2 = StdUuid::new_v4();
    let origin1 = StoredLocation::new("world", 100.0, 65.0, -50.0, 0.0, 0.0);
    let origin2 = StoredLocation::new("world", 200.0, 70.0, 10.0, 0.0, 0.0);

    let warnings = vec![
        FlashbackWarning {
            seconds_left: 60,
            message: "60s left".to_owned(),
        },
        FlashbackWarning {
            seconds_left: 10,
            message: "10s left".to_owned(),
        },
    ];

    // Delay 0 does not register
    fb.record(p1, "Zero".to_owned(), origin1.clone(), 0, 1_000);
    assert_eq!(fb.active_count(), 0);

    // Record 100s timer for p1 and p2 at t = 10_000ms (expires at 110_000ms)
    fb.record(p1, "Alice".to_owned(), origin1.clone(), 100, 10_000);
    fb.record(p2, "Bob".to_owned(), origin2.clone(), 100, 10_000);
    assert_eq!(fb.active_count(), 2);
    assert_eq!(fb.remaining_secs(p1, 20_000), Some(90));

    // At 90s remaining: no warnings yet
    assert!(fb.poll_tick(&warnings, 20_000).is_empty());

    // Manual early return for p2 removes p2 immediately
    let early = fb.take(p2).expect("p2 active");
    assert_eq!(early.origin, origin2);
    assert_eq!(fb.active_count(), 1);

    // At 55s remaining (t = 55_000ms): 60s warning fires once
    let a1 = fb.poll_tick(&warnings, 55_000);
    assert_eq!(a1.len(), 1);
    assert!(matches!(
        &a1[0],
        FlashbackTickAction::Warn { uuid, message, .. } if *uuid == p1 && message == "60s left"
    ));

    // At 50s remaining: 60s warning does NOT re-fire
    assert!(fb.poll_tick(&warnings, 60_000).is_empty());

    // At 5s remaining (t = 105_000ms): 10s warning fires
    let a2 = fb.poll_tick(&warnings, 105_000);
    assert_eq!(a2.len(), 1);
    assert!(matches!(
        &a2[0],
        FlashbackTickAction::Warn { uuid, message, .. } if *uuid == p1 && message == "10s left"
    ));

    // At expiration (t = 110_000ms): Return action emitted and entry removed
    let a3 = fb.poll_tick(&warnings, 110_000);
    assert_eq!(a3.len(), 1);
    assert!(matches!(
        &a3[0],
        FlashbackTickAction::Return { uuid, origin, .. } if *uuid == p1 && *origin == origin1
    ));
    assert_eq!(fb.active_count(), 0);
}

#[test]
fn logger_round_trip_and_text_log_append() {
    let tmp = TempDir::new("logger_rt");
    let db_path = tmp.path().join("data").join("addon_logger.db");
    let log_txt = tmp.path().join("log.txt");

    let store = LoggerStorage::open(&db_path).expect("open logger");
    let u1 = StdUuid::new_v4();
    let u2 = StdUuid::new_v4();

    store
        .insert_rtp(
            u1,
            "Alice",
            &StoredLocation::block("world", 0, 64, 0),
            &StoredLocation::block("world", 1000, 70, -500),
        )
        .expect("insert 1");
    store
        .insert_rtp(
            u2,
            "Bob",
            &StoredLocation::block("world", 10, 64, 10),
            &StoredLocation::block("world_nether", -200, 45, 300),
        )
        .expect("insert 2");
    store
        .insert_rtp(
            u1,
            "Alice",
            &StoredLocation::block("world", 1000, 70, -500),
            &StoredLocation::block("world", -750, 80, 900),
        )
        .expect("insert 3");

    assert_eq!(store.count().expect("count"), 3);

    let all = store.recent_logs(None, 2).expect("recent 2");
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].log_id, 3);
    assert_eq!(all[1].log_id, 2);

    let alice_by_name = store.recent_logs(Some("ALICE"), 10).expect("alice by name");
    assert_eq!(alice_by_name.len(), 2);
    assert_eq!(alice_by_name[0].log_id, 3);

    let bob_by_uuid = store
        .recent_logs(Some(&u2.hyphenated().to_string()), 10)
        .expect("bob by uuid");
    assert_eq!(bob_by_uuid.len(), 1);
    assert_eq!(bob_by_uuid[0].name, "Bob");

    append_text_log(&log_txt, "yyyy-MM-dd HH:mm:ss", "Alice RTP'd").expect("append log.txt");
    let text = fs::read_to_string(&log_txt).expect("read log.txt");
    assert!(text.contains("[WildRtpAddons]: Alice RTP'd"));
}

#[test]
fn extra_commands_argument_parsers_and_normalizers() {
    let event = RtpEventData {
        uuid: StdUuid::nil(),
        name: "Alex".to_owned(),
        from: StoredLocation::block("world", 1, 64, 2),
        to: StoredLocation::block("world_nether", -40, 50, 80),
        include_party: false,
    };
    let rendered = format_event_commands(
        &[
            "/broadcast %player_name% -> %world% (%x%, %y%, %z%) from %from_world%".to_owned(),
            "   ".to_owned(),
        ],
        &event,
    );
    assert_eq!(
        rendered,
        vec!["broadcast Alex -> world_nether (-40, 50, 80) from world"]
    );

    assert_eq!(parse_logger_args(""), (None, 10));
    assert_eq!(parse_logger_args("25"), (None, 25));
    assert_eq!(parse_logger_args("Steve"), (Some("Steve".to_owned()), 10));
    assert_eq!(
        parse_logger_args("Steve 15"),
        (Some("Steve".to_owned()), 15)
    );
    assert_eq!(
        parse_logger_args("Steve 999"),
        (Some("Steve".to_owned()), 50)
    );

    assert_eq!(parse_magicstick_target(""), None);
    assert_eq!(parse_magicstick_target("give"), None);
    assert_eq!(parse_magicstick_target("give Alex"), Some("Alex".to_owned()));
    assert_eq!(parse_magicstick_target("Alex"), Some("Alex".to_owned()));

    assert_eq!(normalize_material_key("Stick"), "minecraft:stick");
    assert_eq!(
        normalize_material_key("minecraft:blaze_rod"),
        "minecraft:blaze_rod"
    );
    assert_eq!(
        java_date_format_to_chrono("yyyy-MM-dd HH:mm:ss"),
        "%Y-%m-%d %H:%M:%S"
    );
}

#[test]
fn integrated_in_process_event_party_portal_preview_and_actionbar() {
    let player = StdUuid::new_v4();
    let friend = StdUuid::new_v4();
    let stranger = StdUuid::new_v4();

    let tmp = TempDir::new("in_process_addons");
    let mut cfg = AddonsConfig::default();
    cfg.logger.enabled = true;
    cfg.logger.log_to_console = false;
    cfg.logger.log_to_file = true;
    cfg.flashback.enabled = true;
    cfg.flashback.delay_seconds = 120;
    cfg.commands.enabled = false;
    cfg.extra_effects.enabled = false;
    cfg.parties.enabled = true;

    let rt = Arc::new(AddonsRuntimeSnapshot {
        addons_dir: tmp.path().to_path_buf(),
        logger_db_path: tmp.path().join("addon_logger.db"),
        portals_db_path: tmp.path().join("addon_portals.db"),
        log_txt_path: tmp.path().join("log.txt"),
        config: cfg,
        locale: Arc::new(LocaleRegistry::load(tmp.path(), tmp.path(), "en.yml")),
        config_source: None,
        load_warning: None,
    });
    let logger_db = Arc::new(LoggerStorage::open_in_memory().expect("mem logger"));
    let portals_db = Arc::new(PortalsStorage::open_in_memory().expect("mem portals"));
    let engine = AddonEngine::new(Arc::new(RwLock::new(rt)), Arc::clone(&logger_db), portals_db)
        .expect("engine");

    // 1. Direct in-process RTP event writes Logger DB + log.txt + Flashback (zero C-ABI!)
    let ev = RtpEventData {
        uuid: player,
        name: "Notch".to_owned(),
        from: StoredLocation::block("world", 10, 64, -20),
        to: StoredLocation::block("world", 900, 75, 450),
        include_party: false,
    };
    engine.handle_rtp_event(&ev, false);

    let logs = logger_db.recent_logs(Some("Notch"), 5).expect("query logs");
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].name, "Notch");
    assert!(logs[0].location_to.contains("900.00"));
    assert_eq!(engine.flashback().active_count(), 1);
    assert_eq!(
        engine.flashback().get(player).expect("fb").origin.block_coords(),
        (10, 64, -20)
    );
    assert!(format_actionbar_countdown(125).contains("02:05"));

    // 2. Party invite/accept/expiry/leave/disband lifecycle
    assert!(engine.invite_to_party(player, friend, 1_000).is_ok());
    assert!(engine.accept_party_invite(friend, 62_000).is_err()); // expired after 60s
    assert!(engine.invite_to_party(player, friend, 70_000).is_ok());
    let party = engine.accept_party_invite(friend, 75_000).expect("accepted");
    assert_eq!(party.leader, player);
    assert!(party.members.contains(&friend));
    assert!(engine.invite_to_party(friend, stranger, 76_000).is_err()); // non-leader
    assert_eq!(engine.leave_party(friend), Some((false, vec![player])));
    assert!(engine.get_party_for_player(friend).is_none());
    assert!(engine.invite_to_party(player, friend, 80_000).is_ok());
    engine.accept_party_invite(friend, 81_000).expect("rejoin");
    let disbanded = engine.leave_party(player).expect("disband");
    assert!(disbanded.0);
    assert!(engine.get_party_for_player(friend).is_none());

    // 3. Portal wireframe edge sampler produces bounded points
    let region = PortalRegion::from_corners(
        "spawn_gate",
        &StoredLocation::block("world", 0, 64, 0),
        &StoredLocation::block("world", 4, 68, 2),
        Some("world"),
    )
    .expect("region");
    let pts = region.sample_border_points(48);
    assert!(!pts.is_empty() && pts.len() <= 48);

    // 4. Hazard filter rejects dripstone/campfire/cobweb & biome-aware queue works
    assert!(crate::sampler::is_fluid_or_hazard("minecraft:pointed_dripstone"));
    assert!(crate::sampler::is_fluid_or_hazard("minecraft:campfire"));
    assert!(crate::sampler::is_fluid_or_hazard("minecraft:cobweb"));
    let qdb = crate::storage::RtpStorage::open(&tmp.path().join("q.db")).expect("qdb");
    qdb.enqueue_location_with_biome("world", 100, 200, "minecraft:desert", 1)
        .expect("enq desert");
    qdb.enqueue_location_with_biome("world", 300, 400, "minecraft:cherry_grove", 2)
        .expect("enq cherry");
    let hit = qdb
        .pop_queued_location_for_biomes("world", &["cherry_grove".to_owned()])
        .expect("pop")
        .expect("cherry hit");
    assert_eq!((hit.x, hit.z), (300, 400));
    assert_eq!(qdb.queue_count(Some("world")).expect("cnt"), 1);
}
