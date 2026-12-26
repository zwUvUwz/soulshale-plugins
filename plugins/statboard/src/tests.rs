//! Unit tests for `statboard` including read-only verification against real lab data.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use abi_support::service::{ServiceHeader, ServiceTable, validate_table_header};
use uuid::Uuid;

use crate::abi_service::{
    SERVICE_STATBOARD_V1, SERVICE_VERSION, STATBOARD_SERVICE_V1, StatBoardServiceV1,
    StatSummaryV1, clear_global_stats, set_global_stats,
};
use crate::config::PluginSettings;
use crate::format::{
    format_count, format_detail, format_distance, format_duration, format_help, format_summary,
    format_top, prettify_key, resolve_detail_key,
};
use crate::model::{BlockAction, ItemAction};
use crate::placeholders::resolve;
use crate::service::StatsService;
use crate::storage::StatsStorage;

fn temp_db_path(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("statboard_tests");
    let _ = std::fs::create_dir_all(&dir);
    dir.join(format!("{label}_{}.db", Uuid::new_v4()))
}

#[test]
fn real_lab_config_and_db_readonly() {
    let lab_dir = Path::new(r"test_fixtures/plugins/PlayerStats");
    let cfg_path = lab_dir.join("config.yml");
    let db_path = lab_dir.join("playerstats.db");
    if !cfg_path.is_file() || !db_path.is_file() {
        return;
    }

    let raw_yaml = std::fs::read_to_string(&cfg_path).expect("read config.yml");
    let settings = PluginSettings::from_yaml_str(&raw_yaml).expect("parse config.yml");
    assert_eq!(settings.storage.file, "playerstats.db");
    assert_eq!(settings.storage.flush_interval_ticks, 600);
    assert!(settings.tracking.movement);
    assert!(settings.tracking.block_events);
    assert!(settings.tracking.interactions);
    assert!(settings.tracking.combat);
    assert!(settings.tracking.crafting);
    assert!(settings.tracking.items);
    assert_eq!(settings.display.top_limit, 5);
    assert_eq!(settings.display.detail_limit, 10);

    // Open a read-only copy so we never touch the lab DB's WAL/SHM files.
    let copy_path = temp_db_path("lab_ro");
    std::fs::copy(&db_path, &copy_path).expect("copy lab db");
    let storage = StatsStorage::open(&copy_path).expect("open copied lab db");
    let count = storage.total_player_count().expect("count players");
    assert_eq!(count, 21, "expected 21 real rows in player_totals");

    let top = storage.top_players("playtime", 5).expect("top playtime");
    assert_eq!(top.len(), 5);
    assert_eq!(top[0].name, "Alex");

    let fdx_uuid = storage
        .find_uuid_by_name("alex")
        .expect("lookup uuid")
        .expect("Alex exists");
    let fdx = storage
        .load_player(fdx_uuid)
        .expect("load player")
        .expect("Alex row");
    assert_eq!(fdx.name, "Alex");
    assert_eq!(fdx.broken_blocks.get("GRASS_BLOCK").copied(), Some(13));
    assert_eq!(fdx.broken_blocks.get("SHORT_GRASS").copied(), Some(2));
    assert_eq!(fdx.interactions.get("block:grass_block").copied(), Some(19));
    assert_eq!(fdx.picked_up_items.get("DIRT").copied(), Some(12));

    drop(storage);
    let _ = std::fs::remove_file(&copy_path);
}

#[test]
fn stat_accumulation_flush_reload_and_placeholders() {
    let db_path = temp_db_path("roundtrip");
    let storage = Arc::new(StatsStorage::open(&db_path).expect("open temp db"));
    let svc = Arc::new(StatsService::new(Arc::clone(&storage)));

    let player = Uuid::new_v4();
    svc.on_join(player, "Alice");
    svc.record_move(player, 0.0, 64.0, 0.0, 3.0, 64.0, 4.0);
    svc.set_sprinting(player, true);
    svc.record_move(player, 3.0, 64.0, 4.0, 3.0, 65.0, 6.0);
    svc.set_sprinting(player, false);
    svc.set_sneaking(player, true);
    svc.record_move(player, 3.0, 65.0, 6.0, 4.0, 65.0, 6.0);
    svc.record_block(player, BlockAction::Broken, "minecraft:stone");
    svc.record_block(player, BlockAction::Broken, "stone");
    svc.record_block(player, BlockAction::Placed, "minecraft:oak_planks");
    svc.record_interaction(player, "block:oak_door");
    svc.record_entity_kill(player, "minecraft:zombie");
    svc.record_item(player, ItemAction::Crafted, "minecraft:stick", 4);
    svc.record_item(player, ItemAction::Dropped, "minecraft:dirt", 2);
    svc.record_item(player, ItemAction::PickedUp, "minecraft:diamond", 1);
    svc.record_death(player);
    svc.age_session(player, Duration::from_secs(7_205));

    let flushed = svc.flush_dirty().expect("flush dirty");
    assert_eq!(flushed, 1);
    // An active online session may accrue >=1ms between flushes; verify it remains dirty-free after leaving.
    svc.on_leave(player);
    assert_eq!(svc.flush_dirty().expect("flush after leave noop"), 0);

    // Verify placeholders against live service.
    assert_eq!(resolve(&svc, Some(player), "deaths").as_deref(), Some("1"));
    assert_eq!(resolve(&svc, Some(player), "me_deaths").as_deref(), Some("1"));
    assert_eq!(resolve(&svc, Some(player), "kills").as_deref(), Some("1"));
    assert_eq!(resolve(&svc, Some(player), "blocks_broken").as_deref(), Some("2"));
    assert_eq!(resolve(&svc, Some(player), "blocks_placed").as_deref(), Some("1"));
    assert_eq!(resolve(&svc, Some(player), "blocks_total").as_deref(), Some("3"));
    assert_eq!(resolve(&svc, Some(player), "jumps").as_deref(), Some("1"));
    assert_eq!(resolve(&svc, Some(player), "joins").as_deref(), Some("1"));
    assert_eq!(resolve(&svc, Some(player), "hours_played").as_deref(), Some("2"));
    assert_eq!(resolve(&svc, Some(player), "crafted").as_deref(), Some("4"));
    assert_eq!(resolve(&svc, Some(player), "dropped").as_deref(), Some("2"));
    assert_eq!(resolve(&svc, Some(player), "picked_up").as_deref(), Some("1"));
    assert_eq!(resolve(&svc, Some(player), "interactions").as_deref(), Some("1"));
    assert_eq!(
        resolve(&svc, None, "top_blocks_broken_1_name").as_deref(),
        Some("Alice")
    );
    assert_eq!(
        resolve(&svc, None, "top_blocks_broken_1_value").as_deref(),
        Some("2")
    );

    // Reload from a fresh storage handle to prove persistence across all 5 tables.
    drop(svc);
    drop(storage);
    let reopened = StatsStorage::open(&db_path).expect("reopen db");
    let loaded = reopened
        .load_player(player)
        .expect("load player")
        .expect("player exists");
    assert_eq!(loaded.name, "Alice");
    assert_eq!(loaded.blocks_broken, 2);
    assert_eq!(loaded.blocks_placed, 1);
    assert_eq!(loaded.jump_count, 1);
    assert_eq!(loaded.death_count, 1);
    assert_eq!(loaded.join_count, 1);
    assert!(loaded.play_time_ms >= 7_205_000);
    assert_eq!(loaded.broken_blocks.get("STONE").copied(), Some(2));
    assert_eq!(loaded.placed_blocks.get("OAK_PLANKS").copied(), Some(1));
    assert_eq!(loaded.interactions.get("block:oak_door").copied(), Some(1));
    assert_eq!(loaded.entity_kills.get("ZOMBIE").copied(), Some(1));
    assert_eq!(loaded.crafted_items.get("STICK").copied(), Some(4));
    assert_eq!(loaded.dropped_items.get("DIRT").copied(), Some(2));
    assert_eq!(loaded.picked_up_items.get("DIAMOND").copied(), Some(1));

    let snap = loaded.snapshot();
    assert!(format_summary(&snap, 5).contains("Alice"));
    assert!(format_detail(&snap, "blocks_broken", 10).contains("Stone"));
    assert!(format_detail(&snap, "totals", 10).contains("Items Crafted"));
    assert!(format_help().contains("/playerstats"));
    assert!(format_top("blocks_broken", &[]).contains("No statistics"));

    drop(reopened);
    let _ = std::fs::remove_file(&db_path);
}

#[test]
fn format_helpers_and_aliases() {
    assert_eq!(resolve_detail_key("blocks_destroyed"), Some("blocks_broken"));
    assert_eq!(resolve_detail_key("move"), Some("movement"));
    assert_eq!(resolve_detail_key("picked_up"), Some("pickups"));
    assert_eq!(resolve_detail_key("unknown"), None);
    assert_eq!(format_count(1_234_567), "1,234,567");
    assert_eq!(format_count(-42), "-42");
    assert_eq!(format_distance(12.34), "12.3 blocks");
    assert_eq!(format_duration(3_661), "1h 01m 01s");
    assert_eq!(format_duration(125), "2m 05s");
    assert_eq!(format_duration(9), "9s");
    assert_eq!(prettify_key("block:grass_block"), "Grass Block");
}

#[test]
fn statboard_v1_abi_layout_and_calls() {
    assert_eq!(StatBoardServiceV1::NAME, SERVICE_STATBOARD_V1);
    assert_eq!(StatBoardServiceV1::VERSION, SERVICE_VERSION);
    assert_eq!(std::mem::offset_of!(StatBoardServiceV1, header), 0);
    assert_eq!(std::mem::size_of::<ServiceHeader>(), 16);

    let ptr = (&raw const STATBOARD_SERVICE_V1).cast::<c_void>();
    // SAFETY: `STATBOARD_SERVICE_V1` is a valid static `StatBoardServiceV1` with `ServiceHeader` at offset 0.
    let table = unsafe {
        validate_table_header::<StatBoardServiceV1>(ptr, SERVICE_VERSION, SERVICE_VERSION)
    }
    .expect("valid statboard.v1 header");

    let db_path = temp_db_path("abi");
    let storage = Arc::new(StatsStorage::open(&db_path).expect("open abi db"));
    let svc = Arc::new(StatsService::new(storage));
    let player = Uuid::new_v4();
    svc.on_join(player, "AbiTester");
    svc.record_block(player, BlockAction::Broken, "DIAMOND_ORE");
    svc.flush_dirty().expect("flush abi db");

    set_global_stats(Arc::clone(&svc));

    let mut total: i64 = 0;
    let st = (table.total_players)(&raw mut total);
    assert_eq!(st, soulshale_plugin::abi::status::OK);
    assert_eq!(total, 1);

    let mut summary = StatSummaryV1::default();
    let abi_uuid = abi_support::ffi::uuid_from_bytes(*player.as_bytes());
    let st = (table.get_summary)(abi_uuid, &raw mut summary);
    assert_eq!(st, soulshale_plugin::abi::status::OK);
    assert_eq!(summary.blocks_broken, 1);
    assert_eq!(summary.join_count, 1);

    clear_global_stats();
    drop(svc);
    let _ = std::fs::remove_file(&db_path);
}
