//! Comprehensive unit tests for `invrestore`.

use std::mem::{offset_of, size_of};
use std::path::Path;
use std::sync::Arc;

use abi_support::service::ServiceHeader;
use soulshale_plugin::abi::{Str, Uuid, status};

use crate::config::{AxConfig, AxDiscordConfig, AxMessages, BackupReason, ConfigBundle};
use crate::model::{NewBackup, SavedItem};
use crate::service::{
    INVRESTORE_SERVICE_V1, InvRestoreServiceState, InvRestoreServiceV1, SERVICE_INVRESTORE_V1,
    SERVICE_VERSION, clear_global_state, set_global_state,
};
use crate::snapshot::{format_abi_uuid, parse_abi_uuid};
use crate::storage::BackupStorage;

const LAB_AX_DIR: &str = r"d:\MC\MC_Soulshale_Test\run\plugins\AxInventoryRestore";

fn sample_items() -> (Vec<SavedItem>, Vec<SavedItem>, Vec<SavedItem>, Vec<SavedItem>) {
    let contents = vec![
        SavedItem {
            slot: 0,
            item_id: "minecraft:diamond_sword".to_owned(),
            count: 1,
            snbt: Some("{id:\"minecraft:diamond_sword\",count:1}".to_owned()),
        },
        SavedItem {
            slot: 1,
            item_id: "minecraft:golden_apple".to_owned(),
            count: 16,
            snbt: None,
        },
    ];
    let armor = vec![SavedItem {
        slot: 3,
        item_id: "minecraft:netherite_helmet".to_owned(),
        count: 1,
        snbt: None,
    }];
    let offhand = vec![SavedItem {
        slot: 0,
        item_id: "minecraft:totem_of_undying".to_owned(),
        count: 1,
        snbt: None,
    }];
    let ender = vec![SavedItem {
        slot: 4,
        item_id: "minecraft:shulker_box".to_owned(),
        count: 1,
        snbt: None,
    }];
    (contents, armor, offhand, ender)
}

#[test]
fn parses_real_lab_axinventoryrestore_yaml_files() {
    let dir = Path::new(LAB_AX_DIR);
    if !dir.is_dir() {
        return;
    }

    let cfg_raw = std::fs::read_to_string(dir.join("config.yml")).expect("read config.yml");
    let cfg: AxConfig = serde_yaml::from_str(&cfg_raw).expect("parse config.yml");
    assert_eq!(cfg.cleanup_after_days, 14);
    assert!(cfg.enable_all_category);
    assert!(cfg.automatic_backup.enabled);
    assert_eq!(cfg.automatic_backup.seconds, 180);
    assert_eq!(cfg.menu_rows.safe_main(), 4);
    assert_eq!(cfg.menu_rows.safe_selector(), 4);
    assert!(cfg.enabled_backups.death);
    assert!(cfg.enabled_backups.join);
    assert!(cfg.enabled_backups.quit);
    assert!(cfg.enabled_backups.world_change);
    assert_eq!(cfg.save_limit_for(&BackupReason::Death), None);
    assert_eq!(cfg.total_save_limit(), None);

    let msg_raw = std::fs::read_to_string(dir.join("messages.yml")).expect("read messages.yml");
    let msgs: AxMessages = serde_yaml::from_str(&msg_raw).expect("parse messages.yml");
    assert_eq!(msgs.version, 9);
    assert!(msgs.categories.contains_key("DEATH"));
    assert!(msgs.categories.contains_key("JOIN"));
    assert!(msgs.categories.contains_key("QUIT"));
    assert!(msgs.categories.contains_key("WORLD_CHANGE"));

    let discord_raw = std::fs::read_to_string(dir.join("discord.yml")).expect("read discord.yml");
    let discord: AxDiscordConfig = serde_yaml::from_str(&discord_raw).expect("parse discord.yml");
    assert_eq!(discord.version, 3);
    assert!(discord.backup_restore.enabled);
    assert!(!discord.backup_create.enabled);

    let bundle = ConfigBundle::load_from_disk(&dir.parent().unwrap().join("invrestore"));
    assert!(bundle.warnings.is_empty(), "warnings: {:?}", bundle.warnings);
    assert_eq!(bundle.ax_dir, dir);
}

#[test]
fn reason_parsing_and_config_keys() {
    assert_eq!(BackupReason::parse("death"), BackupReason::Death);
    assert_eq!(BackupReason::parse("WORLD_CHANGE"), BackupReason::WorldChange);
    assert_eq!(BackupReason::parse("world-change"), BackupReason::WorldChange);
    assert_eq!(BackupReason::parse("admin"), BackupReason::Manual);
    assert_eq!(BackupReason::parse("leave"), BackupReason::Quit);
    assert_eq!(BackupReason::WorldChange.config_key(), "world-change");
    assert_eq!(BackupReason::Death.default_material(), "minecraft:totem_of_undying");
    assert_eq!(BackupReason::gui_categories(true).len(), 6);
    assert_eq!(BackupReason::gui_categories(false).len(), 5);
}

#[test]
fn sqlite_snapshot_round_trip_and_filtering() {
    let storage = BackupStorage::open_in_memory().expect("open memory db");
    let (contents, armor, offhand, ender) = sample_items();

    let id1 = storage
        .insert_backup(&NewBackup {
            player_uuid: "00000000-0000-0000-0000-000000000001",
            player_name: "Alice",
            reason: "DEATH",
            world: "world",
            x: 10.5,
            y: 64.0,
            z: -22.25,
            level: 30,
            xp: 0.5,
            contents: &contents,
            armor: &armor,
            offhand: &offhand,
            ender: &ender,
            created_at: 1_700_000_100,
        })
        .expect("insert death");

    let _id2 = storage
        .insert_backup(&NewBackup {
            player_uuid: "00000000-0000-0000-0000-000000000001",
            player_name: "Alice",
            reason: "JOIN",
            world: "world_nether",
            x: 0.0,
            y: 70.0,
            z: 0.0,
            level: 31,
            xp: 0.25,
            contents: &[],
            armor: &[],
            offhand: &[],
            ender: &[],
            created_at: 1_700_000_200,
        })
        .expect("insert join");

    let snap = storage.get_backup(id1).expect("query").expect("found");
    assert_eq!(snap.player_name, "Alice");
    assert_eq!(snap.reason, "DEATH");
    assert_eq!(snap.world, "world");
    assert_eq!(snap.level, 30);
    assert_eq!(snap.item_count(), 4);
    assert_eq!(snap.ender_count(), 1);
    assert_eq!(snap.shulker_slots_needed(), 1);
    assert_eq!(snap.contents[0].display_label(), "diamond_sword");
    assert_eq!(snap.contents[1].display_label(), "golden_apple x16");

    let all = storage
        .list_backups("00000000-0000-0000-0000-000000000001", None, 10, 0)
        .expect("list all");
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].reason, "JOIN"); // newest first

    let deaths = storage
        .list_backups("00000000-0000-0000-0000-000000000001", Some("DEATH"), 10, 0)
        .expect("list deaths");
    assert_eq!(deaths.len(), 1);
    assert_eq!(deaths[0].id, id1);

    let counts = storage
        .count_by_reason("00000000-0000-0000-0000-000000000001")
        .expect("counts");
    assert_eq!(counts.get("DEATH"), Some(&1));
    assert_eq!(counts.get("JOIN"), Some(&1));

    let found = storage.find_player_by_name("alice").expect("find").expect("exists");
    assert_eq!(found.0, "00000000-0000-0000-0000-000000000001");
}

#[test]
fn sqlite_wal_file_mode_and_retention_pruning() {
    let tmp = std::env::temp_dir().join(format!(
        "invrestore_wal_test_{}.db",
        uuid::Uuid::new_v4().simple()
    ));
    let storage = BackupStorage::open(&tmp).expect("open wal db");
    let now = 1_700_000_000i64;
    let day = 86_400i64;

    // 1 old backup (20 days ago) + 3 recent backups.
    for (i, ts) in [now - 20 * day, now - 5 * day, now - 2 * day, now - 10]
        .iter()
        .enumerate()
    {
        storage
            .insert_backup(&NewBackup {
                player_uuid: "00000000-0000-0000-0000-000000000002",
                player_name: "Bob",
                reason: "MANUAL",
                world: "world",
                x: i as f64,
                y: 64.0,
                z: 0.0,
                level: i as i32,
                xp: 0.0,
                contents: &[],
                armor: &[],
                offhand: &[],
                ender: &[],
                created_at: *ts,
            })
            .expect("insert");
    }

    let pruned = storage.prune_older_than_days(14, now).expect("prune");
    assert_eq!(pruned, 1);
    assert_eq!(storage.total_count().expect("count"), 3);

    // Keep at most 2 per player.
    let trimmed = storage
        .enforce_player_limit("00000000-0000-0000-0000-000000000002", Some("MANUAL"), 2)
        .expect("enforce limit");
    assert_eq!(trimmed, 1);
    assert_eq!(storage.total_count().expect("count"), 2);

    storage.compact().expect("vacuum");
    drop(storage);
    let _ = std::fs::remove_file(&tmp);
    let _ = std::fs::remove_file(tmp.with_extension("db-wal"));
    let _ = std::fs::remove_file(tmp.with_extension("db-shm"));
}

#[test]
fn json_and_yaml_export_import_round_trip() {
    let src = BackupStorage::open_in_memory().expect("src db");
    let (contents, armor, offhand, ender) = sample_items();
    src.insert_backup(&NewBackup {
        player_uuid: "00000000-0000-0000-0000-000000000003",
        player_name: "Carol",
        reason: "WORLD_CHANGE",
        world: "world_the_end",
        x: 100.0,
        y: 50.0,
        z: 0.0,
        level: 42,
        xp: 0.75,
        contents: &contents,
        armor: &armor,
        offhand: &offhand,
        ender: &ender,
        created_at: 1_700_000_500,
    })
    .expect("insert");

    let json = src.export_json(None).expect("export json");
    let dst_json = BackupStorage::open_in_memory().expect("dst json db");
    assert_eq!(dst_json.import_json(&json).expect("import json"), 1);
    let restored = dst_json.get_backup(1).expect("get").expect("present");
    assert_eq!(restored.player_name, "Carol");
    assert_eq!(restored.contents.len(), 2);
    assert_eq!(restored.armor.len(), 1);
    assert_eq!(restored.offhand.len(), 1);
    assert_eq!(restored.ender.len(), 1);

    let yaml = src.export_yaml(None).expect("export yaml");
    let dst_yaml = BackupStorage::open_in_memory().expect("dst yaml db");
    assert_eq!(dst_yaml.import_yaml(&yaml).expect("import yaml"), 1);
    assert_eq!(dst_yaml.total_count().expect("count"), 1);
}

#[test]
fn abi_uuid_round_trip_and_service_layout() {
    let orig = Uuid {
        hi: 0x0123_4567_89ab_cdef,
        lo: 0xfedc_ba98_7654_3210,
    };
    let s = format_abi_uuid(orig);
    let parsed = parse_abi_uuid(&s).expect("parse uuid");
    assert_eq!(parsed.hi, orig.hi);
    assert_eq!(parsed.lo, orig.lo);

    // Service ABI header must sit at offset 0 with exact table size & version.
    assert_eq!(SERVICE_INVRESTORE_V1, "invrestore.v1");
    assert_eq!(offset_of!(InvRestoreServiceV1, header), 0);
    assert_eq!(size_of::<ServiceHeader>(), 16);
    assert!(
        INVRESTORE_SERVICE_V1
            .header
            .is_compatible(size_of::<InvRestoreServiceV1>(), SERVICE_VERSION)
    );

    // Exercise C-ABI callbacks end-to-end.
    let storage = Arc::new(BackupStorage::open_in_memory().expect("service db"));
    set_global_state(Arc::new(InvRestoreServiceState { storage }));

    let mut out_id: i64 = 0;
    let st = (INVRESTORE_SERVICE_V1.trigger_backup)(
        orig,
        Str::new("Tester"),
        Str::new("MANUAL"),
        &raw mut out_id,
    );
    assert_eq!(st, status::OK);
    assert!(out_id > 0);

    let mut count: u64 = 0;
    let st2 = (INVRESTORE_SERVICE_V1.backup_count)(Str::new(""), &raw mut count);
    assert_eq!(st2, status::OK);
    assert_eq!(count, 1);

    clear_global_state();
}
