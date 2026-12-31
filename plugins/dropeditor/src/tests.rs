//! Unit tests for `dropeditor`: real lab config/JSON parsing, drop rolls, Looting/Fortune
//! scaling, permission/world conditions, placed-block anti-exploit tracker, and persistence.

use std::fs;
use std::path::{Path, PathBuf};

use rand::SeedableRng;
use rand::rngs::StdRng;

use crate::config::LoadedBundle;
use crate::drops::{
    DropEntry, DropRegistry, DropTable, DropsFile, MetaDataFile, PlacedBlockTracker, RollContext,
    TargetKind, TrackedPos, normalize_id, roll_table,
};
use crate::text::normalize_hex_for_legacy;

fn lab_dropedit_dir() -> PathBuf {
    PathBuf::from(r"d:\MC\MC_Soulshale_Test\run\plugins\DropEdit2")
}

fn temp_test_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("dropeditor_test_{tag}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn parses_real_lab_dropedit2_files() {
    let dir = lab_dropedit_dir();
    if !dir.is_dir() {
        return;
    }
    let bundle = LoadedBundle::load_from_dir(&dir);
    assert!(
        bundle.warnings.is_empty(),
        "unexpected warnings: {:?}",
        bundle.warnings
    );
    assert_eq!(bundle.config.language, "EN");
    assert!(bundle.config.use_loot_enchantment);
    assert!(bundle.config.use_fortune_enchantment);
    assert!(!bundle.config.drop_items_to_inventory);
    assert!(!bundle.config.allow_custom_drops_only_for_players);
    assert_eq!(bundle.config.save_data_interval_minutes, 10);
    assert_eq!(bundle.lang.gui.name5, "Select drops to configure");
    assert_eq!(bundle.lang.messages.saved_drops, "&cSaved drops for %s");

    let drops = DropsFile::load(&dir.join("data/drops.json")).expect("load drops.json");
    let _ = drops.entity_info_map.len();

    let meta = MetaDataFile::load(&dir.join("data/meta_data.json")).expect("load meta_data.json");
    let _ = meta.0.is_some();

    let tracker = PlacedBlockTracker::new();
    let _count = tracker
        .load_gzip(&dir.join("data/blockTracker.json.gz"))
        .expect("load blockTracker.json.gz");
}

#[test]
fn drop_roll_respects_chance_amounts_and_looting() {
    let mut table = DropTable::mob();
    table.vanilla_drops = false;
    table.xp_override = 25;
    table.drops.push(DropEntry::new("diamond", 100.0, 2, 2));
    table.drops.push(DropEntry::new("emerald", 0.0, 1, 5));

    let allow_all = |_: &str| true;
    let ctx = RollContext {
        world: "world",
        enchant_level: 3,
        allow_enchant_scaling: true,
        by_player: true,
        from_spawner: false,
        custom_only_for_players: true,
        has_permission: &allow_all,
    };

    let mut rng = StdRng::seed_from_u64(42);
    for _ in 0..50 {
        let res = roll_table(&table, &ctx, &mut rng);
        assert!(!res.keep_vanilla);
        assert_eq!(res.xp_override, 25);
        assert_eq!(res.items.len(), 1);
        assert_eq!(res.items[0].item_id, "minecraft:diamond");
        assert!((2..=5).contains(&res.items[0].amount));
    }

    // Without enchant scaling, amount stays strictly at base 2.
    let no_ench = RollContext {
        allow_enchant_scaling: false,
        ..ctx
    };
    let res = roll_table(&table, &no_ench, &mut rng);
    assert_eq!(res.items[0].amount, 2);
}

#[test]
fn drop_roll_respects_spawner_player_world_and_permission_conditions() {
    let mut table = DropTable::mob();
    table.spawner_drops = false;
    table.permission = Some("vip.drops".to_owned());
    table.worlds = vec!["world_nether".to_owned()];
    table.drops.push(DropEntry::new("gold_ingot", 100.0, 1, 1));

    let mut rng = StdRng::seed_from_u64(7);
    let deny = |_: &str| false;
    let allow = |p: &str| p == "vip.drops";

    // Wrong world
    let ctx_world = RollContext {
        world: "world",
        enchant_level: 0,
        allow_enchant_scaling: true,
        by_player: true,
        from_spawner: false,
        custom_only_for_players: false,
        has_permission: &allow,
    };
    assert!(roll_table(&table, &ctx_world, &mut rng).items.is_empty());

    // Spawner blocked
    let ctx_spawner = RollContext {
        world: "world_nether",
        from_spawner: true,
        ..ctx_world
    };
    assert!(roll_table(&table, &ctx_spawner, &mut rng).items.is_empty());

    // Missing permission
    let ctx_perm = RollContext {
        world: "world_nether",
        has_permission: &deny,
        ..ctx_world
    };
    assert!(roll_table(&table, &ctx_perm, &mut rng).items.is_empty());

    // Non-player blocked when custom_only_for_players=true
    let ctx_non_player = RollContext {
        world: "world_nether",
        by_player: false,
        custom_only_for_players: true,
        ..ctx_world
    };
    assert!(
        roll_table(&table, &ctx_non_player, &mut rng)
            .items
            .is_empty()
    );

    // All conditions satisfied
    let ctx_ok = RollContext {
        world: "world_nether",
        ..ctx_world
    };
    assert_eq!(roll_table(&table, &ctx_ok, &mut rng).items.len(), 1);
}

#[test]
fn chance_distribution_is_sane() {
    let mut table = DropTable::block();
    table.drops.push(DropEntry::new("netherite_scrap", 25.0, 1, 1));
    let allow = |_: &str| true;
    let ctx = RollContext {
        world: "world",
        enchant_level: 0,
        allow_enchant_scaling: false,
        by_player: true,
        from_spawner: false,
        custom_only_for_players: false,
        has_permission: &allow,
    };
    let mut rng = StdRng::seed_from_u64(1234);
    let mut hits = 0usize;
    for _ in 0..2000 {
        if !roll_table(&table, &ctx, &mut rng).items.is_empty() {
            hits += 1;
        }
    }
    assert!((400..=600).contains(&hits), "hits={hits} out of 2000");
}

#[test]
fn nan_and_inf_chance_never_guarantee_drop() {
    let mut table = DropTable::block();
    table.drops.push(DropEntry {
        item_id: "minecraft:diamond".to_owned(),
        chance: f64::NAN,
        min_amount: 1,
        max_amount: 1,
        scale_with_enchant: false,
        permission: None,
        worlds: Vec::new(),
    });
    let allow = |_: &str| true;
    let ctx = RollContext {
        world: "world",
        enchant_level: 0,
        allow_enchant_scaling: false,
        by_player: true,
        from_spawner: false,
        custom_only_for_players: false,
        has_permission: &allow,
    };
    let mut rng = StdRng::seed_from_u64(99);
    for _ in 0..50 {
        assert!(roll_table(&table, &ctx, &mut rng).items.is_empty());
    }
}

#[test]
fn placed_block_tracker_prevents_farming_and_roundtrips_gzip() {
    let dir = temp_test_dir("tracker");
    let gz_path = dir.join("blockTracker.json.gz");

    let tracker = PlacedBlockTracker::new();
    let pos = TrackedPos {
        x: 10,
        y: 64,
        z: -20,
    };
    tracker.mark_placed("world", pos);
    assert!(tracker.is_placed("world", pos));
    assert_eq!(tracker.len(), 1);

    tracker.save_gzip(&gz_path).expect("save gzip");
    let reloaded = PlacedBlockTracker::new();
    assert_eq!(reloaded.load_gzip(&gz_path).expect("load gzip"), 1);
    assert!(reloaded.consume_if_placed("world", pos));
    assert!(!reloaded.consume_if_placed("world", pos));
    assert!(reloaded.is_empty());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn drops_registry_json_roundtrip() {
    let dir = temp_test_dir("registry");
    let registry = DropRegistry::new();

    registry.edit_or_create("zombie", TargetKind::Mob, |t| {
        t.vanilla_drops = false;
        t.xp_override = 15;
        t.drops.push(DropEntry::new("iron_ingot", 50.0, 1, 3));
    });
    registry.edit_or_create("diamond_ore", TargetKind::Block, |t| {
        t.drops.push(DropEntry::new("diamond", 100.0, 1, 2));
    });
    registry.save_to_dir(&dir).expect("save registry");

    let reloaded = DropRegistry::new();
    let count = reloaded.load_from_dir(&dir).expect("reload registry");
    assert_eq!(count, 2);

    let zombie = reloaded.get("minecraft:zombie").expect("zombie table");
    assert!(!zombie.vanilla_drops);
    assert_eq!(zombie.xp_override, 15);
    assert_eq!(zombie.drops.len(), 1);
    assert_eq!(zombie.drops[0].item_id, "minecraft:iron_ingot");

    let ore = reloaded.get("DIAMOND_ORE").expect("ore table");
    assert_eq!(ore.target_kind, TargetKind::Block);
    assert_eq!(ore.drops[0].max_amount, 2);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn id_and_color_normalization() {
    assert_eq!(normalize_id("ZOMBIE"), "minecraft:zombie");
    assert_eq!(normalize_id("custom:boss"), "custom:boss");
    assert_eq!(normalize_id("  "), "");
    assert_eq!(
        normalize_hex_for_legacy("&#33FF33Saved §eok"),
        "&#33FF33Saved &eok"
    );
    assert_eq!(
        LoadedBundle::resolve_config_dir(Path::new("/srv/plugins/dropeditor")),
        PathBuf::from("/srv/plugins/dropeditor")
    );
}
