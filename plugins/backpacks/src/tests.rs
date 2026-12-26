//! Unit and read-only lab integration tests for `backpacks`.

use std::path::Path;
use std::sync::Arc;

use abi_support::service::ServiceTable;
use uuid::Uuid;

use crate::config::{BackpackType, LoadedBundle};
use crate::error::BackpackError;
use crate::service::{
    BACKPACKS_SERVICE_V1, BackpacksServiceV1, SERVICE_BACKPACKS_V1, SERVICE_VERSION,
    ServiceBackend, clear_global_backend, set_global_backend,
};
use crate::storage::{BackpackStorage, StoredSlot};
use crate::text::{normalize_for_legacy, resolve_conditionals, sha1_hex};

const LAB_DIR: &str = "test_fixtures/plugins/BackpackPlus";

#[test]
fn real_lab_config_and_localization_load() {
    let dir = Path::new(LAB_DIR);
    if !dir.join("config.yml").is_file() {
        return;
    }
    let bundle = LoadedBundle::load_from_dir(dir).expect("load lab BackpackPlus config");
    assert_eq!(bundle.language, "eng");
    assert!(bundle.tiers.contains_key(&1));
    assert!(bundle.tiers.contains_key(&2));
    assert!(bundle.tiers.contains_key(&3));
    assert!(bundle.tiers.contains_key(&4));

    assert_eq!(bundle.tiers[&1].size, 9);
    assert_eq!(bundle.tiers[&1].chest_page_size(), 9);
    assert_eq!(bundle.tiers[&2].size, 27);
    assert_eq!(bundle.tiers[&2].chest_page_size(), 27);
    assert_eq!(bundle.tiers[&3].size, 54);
    assert_eq!(bundle.tiers[&3].chest_page_size(), 54);
    assert_eq!(bundle.tiers[&4].size, 109);
    assert_eq!(bundle.tiers[&4].kind, BackpackType::Filtered);
    assert!(bundle.tiers[&4].max_pages() >= 3);
    assert!(bundle.tiers[&4].allows_item("minecraft:dirt"));
    assert!(!bundle.tiers[&4].allows_item("minecraft:diamond"));

    assert!(!bundle.messages.is_empty());
    assert!(bundle.messages.contains_key("plugin-reloaded"));
    assert!(bundle.local_resource_pack_sha1.is_some());
    assert_eq!(
        bundle
            .local_resource_pack_sha1
            .as_deref()
            .map(str::len),
        Some(40)
    );
}

#[test]
fn real_lab_sqlite_db_preserves_21_players_read_only() {
    let db_path = Path::new(LAB_DIR).join("backpack.db");
    if !db_path.is_file() {
        return;
    }
    let storage = BackpackStorage::open_read_only(&db_path).expect("open lab db read-only");
    let tables = storage.table_names().expect("list tables");
    assert!(tables.contains(&"backpacks".to_owned()));
    assert!(tables.contains(&"deaths_items".to_owned()));
    assert!(tables.contains(&"players".to_owned()));
    assert_eq!(storage.player_count(), 21);
    let sample = storage
        .find_player_by_name("Alex")
        .expect("query Alex")
        .expect("Alex must exist");
    assert_eq!(sample.player_uuid, "b8fd5549-25aa-30ba-819e-18fbd71b3b72");
}

#[test]
fn temp_db_create_lock_anti_dupe_save_and_death_items_round_trip() {
    let tmp = std::env::temp_dir().join(format!("backpacks_test_{}.db", Uuid::new_v4()));
    let storage = BackpackStorage::open(&tmp).expect("create temp db");

    let owner = Uuid::new_v4();
    let owner_str = owner.hyphenated().to_string();
    let other_str = Uuid::new_v4().hyphenated().to_string();
    let bp_uuid = Uuid::new_v4().hyphenated().to_string();

    storage.upsert_player(owner, "Tester").expect("upsert player");
    assert_eq!(storage.player_count(), 1);

    let created = storage
        .create_backpack(&bp_uuid, 2, &owner_str)
        .expect("create backpack");
    assert_eq!(created.tier, 2);
    assert!(!created.is_open);
    assert_eq!(storage.backpack_count(), 1);

    // Acquire anti-dupe lock.
    let locked = storage
        .acquire_open_lock(&bp_uuid, &owner_str)
        .expect("first lock succeeds");
    assert!(locked.is_open);
    assert!(storage.is_open(&bp_uuid).expect("is_open check"));

    // Concurrent second open must fail with AlreadyOpen.
    let dup = storage.acquire_open_lock(&bp_uuid, &other_str);
    assert!(matches!(dup, Err(BackpackError::AlreadyOpen(_))));

    // Save JSON items and unlock.
    let slots = vec![StoredSlot {
        slot: 0,
        snbt: "{id:\"minecraft:diamond\",count:5}".to_owned(),
        item_id: "minecraft:diamond".to_owned(),
        count: 5,
    }];
    let json = BackpackStorage::encode_content(&slots).expect("encode slots");
    assert!(
        storage
            .save_and_unlock(&bp_uuid, &owner_str, &json, true)
            .expect("save and unlock")
    );
    assert!(!storage.is_open(&bp_uuid).expect("unlocked after save"));

    let reloaded = storage
        .get_backpack(&bp_uuid)
        .expect("reload backpack")
        .expect("exists");
    let parsed = BackpackStorage::parse_content(&reloaded.content_json);
    assert_eq!(parsed, slots);

    // Re-lock and clear via startup recovery.
    storage
        .acquire_open_lock(&bp_uuid, &owner_str)
        .expect("re-lock");
    assert_eq!(storage.clear_all_locks().expect("clear locks"), 1);
    assert!(!storage.is_open(&bp_uuid).expect("unlocked by recovery"));

    // Transfer owner and death items round-trip.
    assert!(
        storage
            .transfer_owner(&bp_uuid, &other_str)
            .expect("transfer owner")
    );
    assert_eq!(
        storage.list_by_owner(&other_str).expect("list new owner").len(),
        1
    );

    let death_json = format!("[\"{bp_uuid}\"]");
    storage
        .save_death_items(&other_str, &death_json)
        .expect("save death items");
    let taken = storage
        .take_death_items(&other_str)
        .expect("take death items");
    assert_eq!(taken.len(), 1);
    assert_eq!(taken[0].content_json, death_json);
    assert!(
        storage
            .take_death_items(&other_str)
            .expect("second take empty")
            .is_empty()
    );

    assert!(storage.delete_backpack(&bp_uuid).expect("delete backpack"));
    assert_eq!(storage.backpack_count(), 0);

    drop(storage);
    let _ = std::fs::remove_file(&tmp);
    let _ = std::fs::remove_file(tmp.with_extension("db-wal"));
    let _ = std::fs::remove_file(tmp.with_extension("db-shm"));
}

#[test]
fn backpacks_v1_abi_layout_and_callbacks() {
    assert_eq!(BackpacksServiceV1::NAME, SERVICE_BACKPACKS_V1);
    assert_eq!(BackpacksServiceV1::VERSION, SERVICE_VERSION);
    assert_eq!(
        std::mem::offset_of!(BackpacksServiceV1, header),
        0,
        "ServiceHeader must be at offset 0"
    );
    assert_eq!(
        BACKPACKS_SERVICE_V1.header.size as usize,
        std::mem::size_of::<BackpacksServiceV1>()
    );
    assert_eq!(BACKPACKS_SERVICE_V1.header.version, SERVICE_VERSION);

    let tmp = std::env::temp_dir().join(format!("backpacks_abi_{}.db", Uuid::new_v4()));
    let storage = Arc::new(BackpackStorage::open(&tmp).expect("open abi db"));
    let bp_uuid = Uuid::new_v4().hyphenated().to_string();
    let owner_str = Uuid::new_v4().hyphenated().to_string();
    storage
        .create_backpack(&bp_uuid, 1, &owner_str)
        .expect("seed backpack");
    storage
        .acquire_open_lock(&bp_uuid, &owner_str)
        .expect("lock backpack");

    set_global_backend(Arc::new(ServiceBackend {
        storage: Arc::clone(&storage),
    }));

    let mut count: u64 = 99;
    let st = (BACKPACKS_SERVICE_V1.backpack_count)(&raw mut count);
    assert_eq!(st, soulshale_plugin::abi::status::OK);
    assert_eq!(count, 1);

    let mut open_flag: u8 = 0;
    let st_open = (BACKPACKS_SERVICE_V1.is_backpack_open)(
        soulshale_plugin::abi::Str::new(&bp_uuid),
        &raw mut open_flag,
    );
    assert_eq!(st_open, soulshale_plugin::abi::status::OK);
    assert_eq!(open_flag, 1);

    clear_global_backend();
    drop(storage);
    let _ = std::fs::remove_file(&tmp);
    let _ = std::fs::remove_file(tmp.with_extension("db-wal"));
    let _ = std::fs::remove_file(tmp.with_extension("db-shm"));
}

#[test]
fn formatting_conditionals_and_sha1() {
    assert_eq!(
        normalize_for_legacy("<#E3680E>Basic <bold>Backpack"),
        "&#e3680eBasic &lBackpack"
    );
    assert_eq!(
        normalize_for_legacy("<gradient:#FD5959:#545eb6>Example</gradient>"),
        "&#fd5959Example"
    );
    assert_eq!(
        resolve_conditionals("Page %[(max_pages > 1)%page%/%max_pages%]%", 2, 3, true),
        "Page %page%/%max_pages%"
    );
    assert_eq!(
        resolve_conditionals("Page %[(max_pages > 1)%page%/%max_pages%]%", 1, 1, true),
        "Page "
    );
    assert_eq!(
        resolve_conditionals("%[(has_owner == true)Owned ~: Unowned]%", 1, 1, false),
        "Unowned"
    );
    // Known SHA-1 test vector for "abc".
    assert_eq!(
        sha1_hex(b"abc"),
        "a9993e364706816aba3e25717850c26c9cd0d89d"
    );
}

#[test]
fn global_blocklist_and_bundle_rules() {
    let dir = Path::new(LAB_DIR);
    if !dir.join("config.yml").is_file() {
        return;
    }
    let mut bundle = LoadedBundle::load_from_dir(dir).expect("load lab config");
    assert!(!bundle.allow_bundles_in_backpacks);
    assert!(bundle.is_item_blocked("minecraft:bundle"));
    assert!(bundle.is_item_blocked("red_bundle"));
    assert!(!bundle.is_item_blocked("minecraft:diamond"));
    bundle.blocked_materials.insert("minecraft:bedrock".to_owned());
    assert!(bundle.is_item_blocked("BEDROCK"));
}
