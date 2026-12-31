//! Comprehensive unit tests for `shulkerview`.

use std::path::Path;
use std::time::Duration;

use soulshale_plugin::Uuid;
use soulshale_plugin::abi::events::click;
use uuid::Uuid as StdUuid;

use crate::config::{BlacklistedItem, LoadedBundle};
use crate::runtime::chest_menu_slot_to_player_inv;
use crate::shulker::{
    AntiDupeGuard, ContainerSlotEntry, ItemInsertVerdict, SHULKER_BOX_IDS, ShulkerLock,
    ShulkerSourceSlot, decode_container_snbt, encode_container_snbt, is_shulker_box_id,
    validate_item_insert,
};
use crate::storage::ShulkerDb;
use crate::text::{extract_custom_name_plain, normalize_sound_id, strip_color_codes};

fn player(id: u64) -> Uuid {
    Uuid { hi: 10, lo: id }
}

fn sample_lock(uid: StdUuid, inv_slot: u32, can_modify: bool) -> ShulkerLock {
    ShulkerLock {
        shulker_uuid: uid,
        source_slot: ShulkerSourceSlot { inv_slot },
        shulker_item_id: "minecraft:purple_shulker_box".to_owned(),
        can_modify,
        creative_mode: false,
        initial_container_snbt: String::new(),
    }
}

#[test]
fn parses_real_lab_axshulkers_configs() {
    let lab_dir = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\AxShulkers");
    if !lab_dir.join("config.yml").is_file() {
        return;
    }
    let bundle = LoadedBundle::load_from_dir(lab_dir);
    assert!(
        bundle.warnings.is_empty(),
        "unexpected warnings parsing real lab AxShulkers YAML: {:?}",
        bundle.warnings
    );
    assert_eq!(bundle.config.version, 13);
    assert_eq!(bundle.messages.version, 6);
    assert!(bundle.config.opening_from_inventory.enabled);
    assert!(bundle.config.opening_from_inventory.open_from_enderchest);
    assert!(bundle.config.disable_commands_while_open);
    assert!(bundle.config.is_world_blacklisted("name_of_world"));
    assert!(bundle.config.is_world_blacklisted("NAME_OF_WORLD"));
    assert!(!bundle.config.is_world_blacklisted("world"));
    assert!(
        bundle
            .config
            .is_item_blacklisted("minecraft:barrier", Some("This is a banned item's name"))
    );
    assert!(
        !bundle
            .config
            .is_item_blacklisted("minecraft:barrier", Some("Safe barrier"))
    );
    assert_eq!(
        bundle.messages.open.sound_id().as_deref(),
        Some("minecraft:block.shulker_box.open")
    );
    assert_eq!(
        bundle.messages.close.sound_id().as_deref(),
        Some("minecraft:block.shulker_box.close")
    );
}

#[test]
fn recognizes_all_17_shulker_box_variants() {
    assert_eq!(SHULKER_BOX_IDS.len(), 17);
    for &id in SHULKER_BOX_IDS {
        assert!(is_shulker_box_id(id), "expected {id} to match");
        let bare = id.strip_prefix("minecraft:").unwrap_or(id);
        assert!(is_shulker_box_id(bare), "expected bare {bare} to match");
        let upper = id.to_ascii_uppercase();
        assert!(is_shulker_box_id(&upper), "expected upper {upper} to match");
    }
    assert!(!is_shulker_box_id("minecraft:chest"));
    assert!(!is_shulker_box_id("minecraft:barrel"));
    assert!(!is_shulker_box_id("minecraft:ender_chest"));
    assert!(!is_shulker_box_id("minecraft:bundle"));
    assert!(!is_shulker_box_id("minecraft:diamond_block"));
}

#[test]
fn blocks_nesting_shulker_boxes_and_blacklisted_items() {
    for &id in SHULKER_BOX_IDS {
        assert_eq!(
            validate_item_insert(true, id, false),
            ItemInsertVerdict::BlockedNestedShulker
        );
    }
    assert_eq!(
        validate_item_insert(false, "minecraft:diamond", false),
        ItemInsertVerdict::BlockedReadOnly
    );
    assert_eq!(
        validate_item_insert(true, "minecraft:barrier", true),
        ItemInsertVerdict::BlockedBlacklisted
    );
    assert_eq!(
        validate_item_insert(true, "minecraft:diamond", false),
        ItemInsertVerdict::Allow
    );
}

#[test]
fn blacklisted_item_matching_strips_colors() {
    let rule = BlacklistedItem {
        material: "barrier".to_owned(),
        name_contains: "banned item".to_owned(),
    };
    assert!(rule.matches("minecraft:barrier", Some("&#FF0000Banned Item!")));
    assert!(rule.matches("BARRIER", Some("&lMy banned item name")));
    assert!(!rule.matches("minecraft:stone", Some("Banned Item")));
    assert!(!rule.matches("minecraft:barrier", Some("Allowed Barrier")));
}

#[test]
fn anti_dupe_guard_enforces_exclusive_locks_and_cooldowns() {
    let guard = AntiDupeGuard::new();
    let uid_a = StdUuid::new_v4();
    let uid_b = StdUuid::new_v4();

    // Player 1 acquires lock on shulker A.
    assert!(guard.try_acquire(player(1), sample_lock(uid_a, 0, true)).is_ok());
    assert_eq!(guard.active_count(), 1);
    assert!(guard.is_shulker_locked(uid_a));
    assert!(guard.has_player_lock(player(1)));

    // Same player cannot open a second shulker.
    assert!(guard.try_acquire(player(1), sample_lock(uid_b, 1, true)).is_err());
    // Another player cannot open the same locked shulker UUID (anti-dupe!).
    assert!(guard.try_acquire(player(2), sample_lock(uid_a, 0, true)).is_err());
    // Another player can open a different shulker UUID.
    assert!(guard.try_acquire(player(2), sample_lock(uid_b, 2, true)).is_ok());
    assert_eq!(guard.active_count(), 2);

    // Releasing player 1 unlocks shulker A so player 3 can now open it.
    let released = guard.release_player(player(1));
    assert_eq!(released.map(|l| l.shulker_uuid), Some(uid_a));
    assert!(!guard.is_shulker_locked(uid_a));
    assert!(guard.try_acquire(player(3), sample_lock(uid_a, 5, true)).is_ok());

    // Cooldown tracking.
    guard.mark_opened(player(10));
    assert!(guard.remaining_cooldown(player(10), 5_000).is_some());
    assert!(guard.remaining_cooldown(player(10), 0).is_none());
    std::thread::sleep(Duration::from_millis(15));
    assert!(guard.remaining_cooldown(player(10), 5).is_none());

    guard.clear();
    assert_eq!(guard.active_count(), 0);
}

#[test]
fn slot_lock_blocks_click_swap_double_click_and_drag() {
    // Hotbar slot 3 maps to menu slot 54 + 3 = 57 in a 27-slot chest menu.
    let lock = sample_lock(StdUuid::new_v4(), 3, true);
    assert_eq!(lock.source_slot.to_chest_menu_slot(), Some(57));
    assert_eq!(chest_menu_slot_to_player_inv(57), Some(3));
    assert_eq!(chest_menu_slot_to_player_inv(27), Some(9));
    assert_eq!(chest_menu_slot_to_player_inv(53), Some(35));
    assert_eq!(chest_menu_slot_to_player_inv(10), None);

    assert!(lock.blocks_locked_slot_click(57, click::PICKUP, 0));
    assert!(lock.blocks_locked_slot_click(5, click::SWAP, 3));
    assert!(!lock.blocks_locked_slot_click(5, click::SWAP, 4));
    assert!(lock.blocks_locked_slot_click(10, click::PICKUP_ALL, 0));
    assert!(!lock.blocks_locked_slot_click(10, click::PICKUP, 0));
    assert!(lock.blocks_locked_slot_drag(&[2, 57, 14]));
    assert!(!lock.blocks_locked_slot_drag(&[2, 14, 20]));

    // Offhand slot (40) blocks offhand swap key (button = 40).
    let offhand_lock = sample_lock(StdUuid::new_v4(), 40, true);
    assert!(offhand_lock.blocks_locked_slot_click(4, click::SWAP, 40));
}

#[test]
fn container_component_snbt_round_trip_with_nested_components() {
    let entries = vec![
        ContainerSlotEntry {
            slot: 0,
            item_snbt: r#"{id:"minecraft:diamond",count:12}"#.to_owned(),
        },
        ContainerSlotEntry {
            slot: 13,
            item_snbt: r#"{id:"minecraft:diamond_sword",count:1,components:{"minecraft:custom_name":{text:"Blade, of \"Fire\""},"minecraft:enchantments":{levels:{"minecraft:sharpness":5}}}}"#.to_owned(),
        },
        ContainerSlotEntry {
            slot: 26,
            item_snbt: r#"{id:"minecraft:golden_apple",count:64}"#.to_owned(),
        },
    ];

    let encoded = encode_container_snbt(&entries);
    assert!(!encoded.is_empty());

    let decoded = decode_container_snbt(&encoded);
    assert_eq!(decoded, entries);

    // Out-of-range slots are filtered on encode.
    let invalid = vec![ContainerSlotEntry {
        slot: 27,
        item_snbt: r#"{id:"minecraft:stone",count:1}"#.to_owned(),
    }];
    assert_eq!(encode_container_snbt(&invalid), "");

    // Empty container encodes to empty string and decodes to empty vec.
    assert_eq!(encode_container_snbt(&[]), "");
    assert!(decode_container_snbt("").is_empty());
    assert!(decode_container_snbt("[]").is_empty());

    // Alternate field ordering with byte suffix `slot:5b`.
    let alt = r#"[{slot:5b,item:{id:"minecraft:emerald",count:3}},{slot:2b,item:{id:"minecraft:apple",count:1}}]"#;
    let parsed_alt = decode_container_snbt(alt);
    assert_eq!(parsed_alt.len(), 2);
    assert_eq!(parsed_alt[0].slot, 2);
    assert_eq!(parsed_alt[1].slot, 5);
}

#[test]
fn sqlite_wal_cache_and_audit_round_trip() {
    let db = ShulkerDb::open_in_memory().unwrap();
    let uid = StdUuid::new_v4();
    let snbt = r#"[{item:{id:"minecraft:gold_ingot",count:8},slot:0}]"#;

    db.upsert_cache(uid, snbt, "editor-1").unwrap();
    let fetched = db.get_cache(uid).unwrap();
    assert!(fetched.is_some());
    assert_eq!(fetched.as_ref().map(|r| r.container_snbt.as_str()), Some(snbt));
    assert_eq!(
        fetched.as_ref().map(|r| r.last_editor.as_str()),
        Some("editor-1")
    );

    db.log_audit(uid, "editor-1", "open", 0).unwrap();
    db.log_audit(uid, "editor-1", "close_save", 1).unwrap();
    assert_eq!(db.stats().unwrap(), (1, 2));

    assert!(db.remove_cache(uid).unwrap());
    assert!(db.get_cache(uid).unwrap().is_none());

    db.upsert_cache(StdUuid::new_v4(), snbt, "editor-2").unwrap();
    assert_eq!(db.clear_cache().unwrap(), 1);
    assert_eq!(db.stats().unwrap(), (0, 2));
}

#[test]
fn text_helpers_work_as_expected() {
    assert_eq!(strip_color_codes("&#CC00FF&lAxShulkers &7» "), "AxShulkers » ");
    assert_eq!(
        strip_color_codes("&x&f&f&0&0&0&0Red §aGreen"),
        "Red Green"
    );
    assert_eq!(
        normalize_sound_id("BLOCK_SHULKER_BOX_OPEN").as_deref(),
        Some("minecraft:block.shulker_box.open")
    );
    assert_eq!(normalize_sound_id(""), None);
    assert_eq!(normalize_sound_id("none"), None);
    assert_eq!(
        extract_custom_name_plain(r#""My Loot Box""#).as_deref(),
        Some("My Loot Box")
    );
    assert_eq!(
        extract_custom_name_plain(r#"{"text":"Vault Box","italic":false}"#).as_deref(),
        Some("Vault Box")
    );
    assert_eq!(
        extract_custom_name_plain(r#"{text:"SNBT Box"}"#).as_deref(),
        Some("SNBT Box")
    );
}
