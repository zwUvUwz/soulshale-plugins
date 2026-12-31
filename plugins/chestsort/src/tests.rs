//! Unit and read-only real-lab integration tests for `chestsort`.

use std::path::Path;

use crate::categories::{CategoryPattern, CategoryRegistry, parse_category_content};
use crate::config::{GuiToggleKind, LoadedBundle, SortKeyToken, SortTime};
use crate::sorter::{SortItem, extract_color_index, material_tier, merge_and_sort};
use crate::storage::{ChestSortDb, PlayerSettings};
use crate::text::{strip_colors, to_text};

const LAB_CHESTSORT_DIR: &str = r"d:\MC\MC_Soulshale_Test\run\plugins\ChestSort";

#[test]
fn reads_real_lab_config_gui_and_all_categories() {
    let dir = Path::new(LAB_CHESTSORT_DIR);
    if !dir.is_dir() {
        return;
    }

    let bundle = LoadedBundle::load_from_dir(dir);
    assert!(
        bundle.warnings.is_empty(),
        "unexpected load warnings: {:?}",
        bundle.warnings
    );

    // config.yml assertions
    assert!(bundle.config.use_permissions);
    assert!(bundle.config.allow_automatic_sorting);
    assert!(bundle.config.allow_automatic_inventory_sorting);
    assert_eq!(bundle.config.sort_time, SortTime::Close);
    assert_eq!(bundle.config.hotkey_cooldown_ms, 200);
    assert_eq!(
        bundle.config.sorting_method,
        vec![
            SortKeyToken::Category,
            SortKeyToken::ItemsFirst,
            SortKeyToken::Name,
            SortKeyToken::Color,
            SortKeyToken::CustomName,
        ]
    );
    assert!(bundle.config.hotkeys.middle_click);
    assert!(bundle.config.hotkeys.shift_click);
    assert!(!bundle.config.hotkeys.left_click);
    assert_eq!(bundle.config.plugin_version, "14.2.0");
    assert_eq!(bundle.config.blocked_holder_regexes.len(), 1);
    assert!(
        !bundle.config.messages.container_sorted.is_empty(),
        "container_sorted message must be non-empty"
    );

    // gui.yml assertions (YAML anchors & merge keys resolved)
    assert_eq!(bundle.gui.size, 45);
    assert_eq!(bundle.gui.toggle_at(11), Some(GuiToggleKind::AutoSorting));
    assert_eq!(bundle.gui.toggle_at(15), Some(GuiToggleKind::AutoInvSorting));
    assert_eq!(bundle.gui.toggle_at(19), Some(GuiToggleKind::ShiftClick));
    assert_eq!(bundle.gui.toggle_at(21), Some(GuiToggleKind::MiddleClick));
    assert_eq!(bundle.gui.toggle_at(23), Some(GuiToggleKind::DoubleClick));
    assert_eq!(bundle.gui.toggle_at(25), Some(GuiToggleKind::ShiftRightClick));
    assert_eq!(bundle.gui.toggle_at(29), Some(GuiToggleKind::LeftClick));
    assert_eq!(bundle.gui.toggle_at(31), Some(GuiToggleKind::Outside));
    assert_eq!(bundle.gui.toggle_at(33), Some(GuiToggleKind::RightClick));

    let enabled_btn = bundle.gui.toggle_item(GuiToggleKind::AutoSorting, true, true);
    assert_eq!(enabled_btn.material, "player_head");
    assert!(enabled_btn.base64.is_some());
    assert!(!enabled_btn.display_name.is_empty());
    assert!(!enabled_btn.lore.is_empty());

    let noperm_btn = bundle.gui.toggle_item(GuiToggleKind::AutoInvSorting, false, false);
    assert!(!noperm_btn.material.is_empty());
    assert!(!noperm_btn.display_name.is_empty());

    // ALL 12 real category files parsed cleanly in numeric weight order
    assert_eq!(bundle.categories.categories.len(), 12);
    assert_eq!(bundle.categories.categories[0].name, "900-weapons");
    assert!(bundle.categories.categories[0].sticky);
    assert_eq!(bundle.categories.categories[1].name, "905-common-tools");
    assert!(bundle.categories.categories[1].sticky);
    assert_eq!(bundle.categories.categories[11].name, "981-corals");
    assert!(bundle.categories.total_patterns() > 150);

    // Spot-check wildcard matches against real categories
    assert_eq!(
        bundle.categories.find("minecraft:diamond_sword").map(|m| m.weight),
        Some(900)
    );
    assert_eq!(
        bundle.categories.find("netherite_pickaxe").map(|m| m.weight),
        Some(905)
    );
    assert_eq!(
        bundle.categories.find("cooked_beef").map(|m| m.weight),
        Some(909)
    );
    assert_eq!(
        bundle.categories.find("music_disc_cat").map(|m| m.weight),
        Some(910)
    );
    assert_eq!(
        bundle.categories.find("fire_coral_fan").map(|m| m.weight),
        Some(981)
    );
    assert!(bundle.categories.find("totally_unknown_mod_item").is_none());
}

#[test]
fn wildcard_pattern_matching_covers_all_forms() {
    let exact = CategoryPattern::compile("minecraft:Diamond").unwrap();
    assert!(exact.matches("diamond"));
    assert!(!exact.matches("diamond_block"));

    let prefix = CategoryPattern::compile("glowstone*").unwrap();
    assert!(prefix.matches("glowstone"));
    assert!(prefix.matches("glowstone_dust"));
    assert!(!prefix.matches("red_glowstone"));

    let suffix = CategoryPattern::compile("*_sword").unwrap();
    assert!(suffix.matches("diamond_sword"));
    assert!(!suffix.matches("sword_blade"));

    let contains = CategoryPattern::compile("*_coral*").unwrap();
    assert!(contains.matches("dead_tube_coral_block"));
    assert!(contains.matches("fire_coral"));
    assert!(!contains.matches("coral"));
}

#[test]
fn merge_and_sort_merges_partial_stacks_and_orders_categories() {
    let cats = CategoryRegistry {
        categories: vec![
            parse_category_content(900, "900-weapons".into(), "sticky=true\nbow\n*_sword\nshield\n"),
            parse_category_content(909, "909-food".into(), "sticky=false\napple\nbread\n"),
        ],
    };
    let method = SortKeyToken::parse_method("{category},{itemsFirst},{name},{color},{customName}");

    let input = vec![
        SortItem::simple(1, "minecraft:dirt", 30, 64),
        SortItem::simple(2, "minecraft:bread", 20, 64),
        SortItem::simple(3, "minecraft:shield", 1, 1),
        SortItem::simple(4, "minecraft:dirt", 50, 64),
        SortItem::simple(5, "minecraft:bow", 1, 1),
        SortItem::simple(6, "minecraft:apple", 10, 64),
        SortItem::simple(7, "minecraft:bread", 44, 64),
        SortItem::simple(8, "minecraft:diamond_sword", 1, 1),
    ];

    let sorted = merge_and_sort(input, &cats, &method);
    let summary: Vec<(&str, u32)> = sorted
        .iter()
        .map(|i| (i.material_id.as_str(), i.count))
        .collect();

    assert_eq!(
        summary,
        vec![
            ("bow", 1),
            ("diamond_sword", 1),
            ("shield", 1),
            ("apple", 10),
            ("bread", 64),
            ("dirt", 64),
            ("dirt", 16),
        ]
    );
}

#[test]
fn color_and_tier_tiebreakers() {
    assert!(extract_color_index("white_wool") < extract_color_index("red_wool"));
    assert!(extract_color_index("light_blue_wool") < extract_color_index("black_wool"));
    assert!(material_tier("netherite_sword") < material_tier("diamond_sword"));
    assert!(material_tier("diamond_pickaxe") < material_tier("iron_pickaxe"));
    assert!(material_tier("wooden_axe") < material_tier("stick"));

    let cats = CategoryRegistry::default();
    let method = SortKeyToken::parse_method("{name},{color}");
    let items = vec![
        SortItem::simple(1, "red_wool", 1, 64),
        SortItem::simple(2, "white_wool", 1, 64),
        SortItem::simple(3, "blue_wool", 1, 64),
    ];
    let sorted = merge_and_sort(items, &cats, &method);
    let names: Vec<&str> = sorted.iter().map(|i| i.material_id.as_str()).collect();
    assert_eq!(names, vec!["white_wool", "blue_wool", "red_wool"]);
}

#[test]
fn text_formatting_strips_legacy_and_hex_tags() {
    let raw = "<#000000>&l[<#007700>&lChest<#339933>&lSort<#000000>&l] &rSettings";
    assert_eq!(strip_colors(raw), "[ChestSort] Settings");
    let _rendered = to_text(raw);
}

#[test]
fn sqlite_player_settings_roundtrip() {
    let db = ChestSortDb::open_in_memory().expect("open in-memory db");
    let uuid = "0123456789abcdef0123456789abcdef";
    assert!(db.get(uuid).expect("get").is_none());

    let mut s = PlayerSettings::from_defaults(&crate::config::ChestSortConfig::default());
    s.sorting_enabled = true;
    s.inv_sorting_enabled = true;
    s.flip_toggle(GuiToggleKind::LeftClick);
    db.upsert(uuid, &s).expect("upsert");

    let loaded = db.get(uuid).expect("get").expect("present");
    assert_eq!(loaded, s);
    assert_eq!(db.count().expect("count"), 1);

    assert_eq!(db.clear_all().expect("clear"), 1);
    assert_eq!(db.count().expect("count after clear"), 0);
}

#[test]
fn canonical_merge_key_isolates_pdc_custom_data() {
    let vanilla_1 = r#"{id:"minecraft:paper",count:1}"#;
    let vanilla_32 = r#"{count:32,id:"minecraft:paper"}"#;
    let custom_pdc = r#"{id:"minecraft:paper",count:1,components:{"minecraft:custom_data":{crate_key:"legendary"}}}"#;
    assert_eq!(
        crate::runtime::canonical_merge_key(vanilla_1),
        crate::runtime::canonical_merge_key(vanilla_32)
    );
    assert_ne!(
        crate::runtime::canonical_merge_key(vanilla_1),
        crate::runtime::canonical_merge_key(custom_pdc)
    );

    let mut items = vec![
        SortItem::simple(1, "paper", 1, 64),
        SortItem::simple(2, "paper", 1, 64),
    ];
    items[0].merge_key = crate::runtime::canonical_merge_key(custom_pdc);
    items[1].merge_key = crate::runtime::canonical_merge_key(vanilla_1);
    let merged = crate::sorter::merge_stacks(items);
    assert_eq!(merged.len(), 2, "PDC custom_data item must NEVER merge with vanilla stack");
}
