//! Comprehensive unit tests for `treefeller`:
//! - Read-only parsing of the real lab `TreeFeller/config.yml` (1.30.2).
//! - Tool/tree overrides, world whitelist/blacklist, message formatting, sibling path resolution.
//! - Natural-tree BFS detection vs player-built log houses (`persistent=true` leaves, horizontal
//!   pillars, vertical-to-horizontal log ratio, cut height, banned blocks, max trunks, leave-stump).
//! - Durability/Unbreaking math, SNBT enchantment parsing, sapling mapping, and runtime state/GUI.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use abi_support::menu::OpenMenuTracker;
use soulshale_plugin::{BlockPos, Uuid};

use crate::TreeFellerState;
use crate::config::{
    FellBehavior, TreeFellerConfig, load_config, normalize_material, parse_yaml_config,
    resolve_config_dir, to_namespaced,
};
use crate::detector::{
    BlockInfo, Pos3, RejectReason, calculate_durability_damage, default_tool_max_damage,
    detect_tree, expected_durability_damage, max_horizontal_pillar_length,
    parse_enchant_level_from_snbt, parse_unbreaking_from_snbt, sapling_for_log,
};
use crate::gui::ConfigMenuSession;

fn make_natural_oak_world() -> HashMap<Pos3, BlockInfo> {
    let mut world = HashMap::new();
    // 5-block vertical oak trunk at (0, 64..=68, 0)
    for y in 64..=68 {
        world.insert(
            Pos3::new(0, y, 0),
            BlockInfo::from_state_text("minecraft:oak_log[axis=y]"),
        );
    }
    // Natural canopy (`persistent=false`) around top logs (y=67..=69)
    for y in 67..=69 {
        for dx in -2i32..=2 {
            for dz in -2i32..=2 {
                if dx == 0 && dz == 0 && y <= 68 {
                    continue;
                }
                if dx.abs() + dz.abs() <= 2 {
                    world.insert(
                        Pos3::new(dx, y, dz),
                        BlockInfo::from_state_text(
                            "minecraft:oak_leaves[distance=1,persistent=false,waterlogged=false]",
                        ),
                    );
                }
            }
        }
    }
    world
}

#[test]
fn parses_real_lab_treefeller_config_readonly() {
    let lab_dir = Path::new(r"test_fixtures/plugins/TreeFeller");
    assert!(
        lab_dir.join("config.yml").is_file(),
        "real lab TreeFeller/config.yml must exist"
    );

    let cfg = load_config(lab_dir);
    assert!(
        cfg.warnings.is_empty(),
        "unexpected parse warnings: {:?}",
        cfg.warnings
    );
    assert!(cfg.startup_logs);
    assert!(cfg.default_enabled);
    assert_eq!(cfg.scan_distance, 256);
    assert_eq!(cfg.leaf_detect_range, 6);
    assert_eq!(cfg.leaf_break_range, 6);
    assert_eq!(cfg.required_logs, 4);
    assert_eq!(cfg.required_leaves, 10);
    assert_eq!(cfg.max_logs, 250);
    assert_eq!(cfg.partial_log_limit, None);
    assert_eq!(cfg.max_height, 5);
    assert!(!cfg.player_leaves);
    assert!(!cfg.diagonal_leaves);
    assert_eq!(cfg.max_horizontal_trunk_pillar_length, Some(6));
    assert_eq!(cfg.max_trunks, None);
    assert_eq!(cfg.min_vertical_log_ratio, Some(0.5));
    assert!(!cfg.replant_saplings);
    assert_eq!(cfg.log_behavior, FellBehavior::Break);
    assert_eq!(cfg.leaf_behavior, FellBehavior::Break);
    assert!(cfg.respect_unbreaking);
    assert!(cfg.respect_unbreakable);
    assert!((cfg.damage_mult - 1.0).abs() < f64::EPSILON);
    assert!(!cfg.prevent_breakage);
    assert!(!cfg.with_sneak);
    assert!(cfg.without_sneak);

    // 7 vanilla axes including COPPER_AXE and NETHERITE_AXE
    assert_eq!(cfg.tools.len(), 7);
    assert!(cfg.match_tool("minecraft:copper_axe").is_some());
    assert!(cfg.match_tool("NETHERITE_AXE").is_some());
    assert!(cfg.match_tool("WOODEN_PICKAXE").is_none());

    // 12 configured trees in TreeFeller 1.30.2 (Oak, Birch, Spruce, Jungle, Dark Oak, Acacia,
    // Azalea, Mangrove, Cherry, Pale Oak, Crimson, Warped)
    assert_eq!(cfg.trees.len(), 12);

    // Oak matches both regular Oak (#0) and Azalea Oak (#6)
    let oak_candidates = cfg.candidate_trees("minecraft:oak_log");
    assert_eq!(oak_candidates.len(), 2);
    assert_eq!(oak_candidates[0].index, 0);
    assert_eq!(oak_candidates[1].index, 6);
    assert_eq!(oak_candidates[1].diagonal_leaves, Some(true));

    // Mangrove (#7) overrides
    let mangrove = &cfg.trees[7];
    assert!(mangrove.trunks.contains("MANGROVE_LOG"));
    assert!(mangrove.roots.contains("MANGROVE_ROOTS"));
    assert_eq!(mangrove.required_logs, Some(3));
    assert_eq!(mangrove.leaf_detect_range, Some(16));
    assert_eq!(mangrove.max_trunks, Some(16));

    // Crimson (#10) custom nylium grass
    let crimson = &cfg.trees[10];
    assert_eq!(crimson.saplings, vec!["CRIMSON_FUNGUS"]);
    assert!(
        crimson
            .grass
            .as_ref()
            .is_some_and(|g| g.contains("CRIMSON_NYLIUM"))
    );

    // Drop & block conversions
    assert_eq!(
        cfg.drop_conversions.get("OAK_WOOD").map(String::as_str),
        Some("OAK_LOG")
    );
    assert_eq!(
        cfg.drop_conversions.get("PALE_OAK_WOOD").map(String::as_str),
        Some("PALE_OAK_LOG")
    );
    assert_eq!(
        cfg.block_conversions
            .get("MUDDY_MANGROVE_ROOTS")
            .map(String::as_str),
        Some("MUD")
    );

    // Translations
    assert_eq!(cfg.format_message("chat-reload", &[]), "Tree Feller reloaded!");
    assert_eq!(
        cfg.format_message("chat-toggle-on", &[]),
        "Tree Feller enabled"
    );
    assert_eq!(
        cfg.format_message("debug-required-logs", &["2", "4"]),
        "Tree has too few logs: 2<4"
    );
}

#[test]
fn resolve_config_dir_prefers_sibling_treefeller_folder() {
    let fake_plugin_data = Path::new(r"test_fixtures/plugins/treefeller");
    let resolved = resolve_config_dir(fake_plugin_data);
    assert_eq!(
        resolved,
        Path::new(r"test_fixtures/plugins/TreeFeller")
    );
}

#[test]
fn parses_custom_tools_effects_and_world_filters() {
    let yaml = r#"
default-enabled: false
replant-saplings: true
prevent-breakage: true
log-behavior: FALL_NATURAL_INVENTORY
worlds:
  - survival
  - resource_world
world-blacklist: false
tools:
  - {type: IRON_AXE, allowed-trees: [0, 2], required-enchantments: {efficiency: 4}, banned-enchantments: {silk_touch: 1}, min-durability: 15, min-durability-percent: 0.1, damage-mult: 0.5, with-sneak: true, without-sneak: false, cooldown: 20}
  - {type: AIR, damage-mult: 0}
trees:
  - SPRUCE_LOG
  - [[OAK_LOG], [OAK_LEAVES], {replant-saplings: false, leave-stump: true}]
effects:
  - {name: chop_sound, chance: 0.75, location: tool, type: sound, sound: block.wood.break, volume: 0.8, pitch: 1.2}
"#;
    let cfg = parse_yaml_config(yaml);
    assert!(!cfg.default_enabled);
    assert!(cfg.replant_saplings);
    assert!(cfg.prevent_breakage);
    assert_eq!(cfg.log_behavior, FellBehavior::Inventory);
    assert!(cfg.is_world_allowed("Survival"));
    assert!(!cfg.is_world_allowed("world_the_end"));

    let iron = cfg.match_tool("iron_axe");
    assert!(iron.is_some());
    if let Some(iron_def) = iron {
        assert_eq!(iron_def.required_enchantments.get("efficiency"), Some(&4));
        assert_eq!(iron_def.banned_enchantments.get("silk_touch"), Some(&1));
        assert_eq!(iron_def.min_durability, Some(15));
        assert_eq!(iron_def.cooldown_ticks, Some(20));
        assert_eq!(iron_def.with_sneak, Some(true));
        assert_eq!(iron_def.without_sneak, Some(false));
        assert!(
            iron_def
                .allowed_trees
                .as_ref()
                .is_some_and(|s| s.contains(&0) && s.contains(&2) && !s.contains(&1))
        );
    }
    // AIR wildcard matches any item
    assert_eq!(
        cfg.match_tool("GOLDEN_SHOVEL").map(|t| t.material.as_str()),
        Some("AIR")
    );
    assert_eq!(cfg.trees.len(), 2);
    assert!(cfg.trees[0].leaves.contains("SPRUCE_LEAVES"));
    assert_eq!(cfg.effects.len(), 1);
    assert_eq!(cfg.effects[0].name, "chop_sound");
}

#[test]
fn detects_natural_oak_tree_and_computes_stump_bases() {
    let world = make_natural_oak_world();
    let cfg = TreeFellerConfig::default();
    let tree = &cfg.trees[0];
    let tool = &cfg.tools[0];
    let params = cfg.effective_scan_params(tree, tool);

    let origin = Pos3::new(0, 64, 0);
    let res = detect_tree(origin, tree, &cfg, &params, |p| world.get(&p).cloned());
    assert!(res.is_ok(), "expected natural oak tree, got {res:?}");
    if let Ok(found) = res {
        assert_eq!(found.logs.len(), 5);
        assert!(found.leaves.len() >= 10);
        assert_eq!(found.min_y, 64);
        assert_eq!(found.max_y, 68);
        assert_eq!(found.base_positions, vec![Pos3::new(0, 64, 0)]);
        assert_eq!(found.vertical_logs, 5);
        assert_eq!(found.horizontal_logs, 0);
    }
}

#[test]
fn rejects_player_house_with_persistent_leaves() {
    let mut world = make_natural_oak_world();
    // Replace natural leaves with player-placed persistent=true leaves
    for info in world.values_mut() {
        if info.material == "OAK_LEAVES" {
            info.persistent = Some(true);
        }
    }
    let cfg = TreeFellerConfig::default();
    let tree = &cfg.trees[0];
    let tool = &cfg.tools[0];
    let params = cfg.effective_scan_params(tree, tool);

    let err = detect_tree(Pos3::new(0, 64, 0), tree, &cfg, &params, |p| {
        world.get(&p).cloned()
    });
    assert_eq!(
        err,
        Err(RejectReason::TooFewLeaves {
            found: 0,
            required: 10,
        })
    );
    if let Err(reason) = err {
        assert_eq!(reason.debug_key(), "debug-required-leaves");
    }
}

#[test]
fn rejects_player_house_horizontal_pillar_and_low_vertical_ratio() {
    let mut world = make_natural_oak_world();
    // Attach a 7-block horizontal log roof beam along +X at y=68
    for x in 1..=6 {
        world.insert(
            Pos3::new(x, 68, 0),
            BlockInfo::from_state_text("minecraft:oak_log[axis=x]"),
        );
    }
    let cfg = TreeFellerConfig::default();
    let tree = &cfg.trees[0];
    let tool = &cfg.tools[0];
    let params = cfg.effective_scan_params(tree, tool);

    // Total contiguous along X at y=68 is x=0..=6 -> length 7 > max 6
    let res = detect_tree(Pos3::new(0, 64, 0), tree, &cfg, &params, |p| {
        world.get(&p).cloned()
    });
    assert_eq!(
        res,
        Err(RejectReason::HorizontalPillarTooLong { length: 7, max: 6 })
    );

    // Now test vertical-to-horizontal ratio rejection (2 vertical logs, 6 horizontal logs scattered)
    let mut cabin = HashMap::new();
    cabin.insert(
        Pos3::new(0, 64, 0),
        BlockInfo::from_state_text("minecraft:oak_log[axis=y]"),
    );
    cabin.insert(
        Pos3::new(0, 65, 0),
        BlockInfo::from_state_text("minecraft:oak_log[axis=y]"),
    );
    for (x, z) in [(1, 0), (2, 0), (0, 1), (0, 2), (1, 1), (2, 2)] {
        cabin.insert(
            Pos3::new(x, 65, z),
            BlockInfo::from_state_text("minecraft:oak_log[axis=x]"),
        );
    }
    let res_ratio = detect_tree(Pos3::new(0, 64, 0), tree, &cfg, &params, |p| {
        cabin.get(&p).cloned()
    });
    assert!(matches!(
        res_ratio,
        Err(RejectReason::VerticalRatioTooLow { .. })
    ));
}

#[test]
fn enforces_cut_height_leave_stump_and_banned_blocks() {
    let mut world = make_natural_oak_world();
    // Extend trunk taller: y=64..=72 (9 blocks)
    for y in 69..=72 {
        world.insert(
            Pos3::new(0, y, 0),
            BlockInfo::from_state_text("minecraft:oak_log[axis=y]"),
        );
    }
    let mut cfg = TreeFellerConfig::default();
    let params = cfg.effective_scan_params(&cfg.trees[0], &cfg.tools[0]);

    // Cutting at y=70 -> height above min_y (64) is 7 > max_height (5)
    let too_high = detect_tree(Pos3::new(0, 70, 0), &cfg.trees[0], &cfg, &params, |p| {
        world.get(&p).cloned()
    });
    assert_eq!(
        too_high,
        Err(RejectReason::CutTooHigh { height: 7, max: 5 })
    );

    // Cutting at y=65 with `leave_stump = true` leaves y=64 intact
    cfg.leave_stump = true;
    let stump_params = cfg.effective_scan_params(&cfg.trees[0], &cfg.tools[0]);
    let with_stump = detect_tree(
        Pos3::new(0, 65, 0),
        &cfg.trees[0],
        &cfg,
        &stump_params,
        |p| world.get(&p).cloned(),
    );
    assert!(with_stump.is_ok());
    if let Ok(found) = with_stump {
        assert!(!found.logs.contains(&Pos3::new(0, 64, 0)));
        assert!(found.logs.contains(&Pos3::new(0, 65, 0)));
    }

    // Banned log check
    cfg.banned_logs.insert("OAK_LOG".to_owned());
    let banned_params = cfg.effective_scan_params(&cfg.trees[0], &cfg.tools[0]);
    let banned = detect_tree(
        Pos3::new(0, 64, 0),
        &cfg.trees[0],
        &cfg,
        &banned_params,
        |p| world.get(&p).cloned(),
    );
    assert_eq!(banned, Err(RejectReason::BannedLog("OAK_LOG".to_owned())));
}

#[test]
fn durability_unbreaking_snbt_and_sapling_helpers() {
    // Deterministic rolls: [0.10, 0.40, 0.20, 0.80] with Unbreaking III (take chance = 0.25)
    let rolls = [0.10, 0.40, 0.20, 0.80];
    let mut idx = 0usize;
    let dmg = calculate_durability_damage(4, 1.0, 3, true, &mut || {
        let r = rolls[idx % rolls.len()];
        idx += 1;
        r
    });
    assert_eq!(dmg, 2);

    // Without respect_unbreaking, full rounded damage is taken
    assert_eq!(calculate_durability_damage(4, 1.5, 3, false, &mut || 0.99), 6);
    assert_eq!(expected_durability_damage(12, 1.0, 3, true), 3);
    assert_eq!(expected_durability_damage(12, 1.0, 0, true), 12);

    // SNBT enchantment parsing
    assert_eq!(
        parse_unbreaking_from_snbt(r#"{levels:{"minecraft:unbreaking":3,"minecraft:efficiency":5}}"#),
        3
    );
    assert_eq!(
        parse_enchant_level_from_snbt(r#"{unbreaking:2,silk_touch:1}"#, "silk_touch"),
        1
    );
    assert_eq!(parse_unbreaking_from_snbt("{}"), 0);

    // Default max durability & sapling fallback mapping
    assert_eq!(default_tool_max_damage("minecraft:copper_axe"), Some(190));
    assert_eq!(default_tool_max_damage("NETHERITE_AXE"), Some(2031));
    assert_eq!(sapling_for_log("minecraft:mangrove_log"), Some("MANGROVE_PROPAGULE"));
    assert_eq!(sapling_for_log("PALE_OAK_WOOD"), Some("PALE_OAK_SAPLING"));
    assert_eq!(sapling_for_log("CRIMSON_STEM"), Some("CRIMSON_FUNGUS"));
    assert_eq!(sapling_for_log("WARPED_HYPHAE"), Some("WARPED_FUNGUS"));
    assert_eq!(normalize_material("minecraft:oak_log"), "OAK_LOG");
    assert_eq!(to_namespaced("OAK_SAPLING"), "minecraft:oak_sapling");

    // Pos3 <-> BlockPos roundtrip and horizontal pillar helper
    let bp = BlockPos { x: -3, y: 70, z: 12 };
    let p3 = Pos3::from(bp);
    let bp_back = BlockPos::from(p3);
    assert_eq!((bp_back.x, bp_back.y, bp_back.z), (-3, 70, 12));
    let pillar: HashSet<Pos3> = (0..5).map(|z| Pos3::new(2, 64, z)).collect();
    assert_eq!(max_horizontal_pillar_length(&pillar), 5);
}

#[test]
fn runtime_state_toggles_cooldown_and_menu_tracker() {
    let state = TreeFellerState::new(
        Path::new(r"test_fixtures/plugins/treefeller").to_path_buf(),
    );
    let player = Uuid::from_u128(0xABCD_1234);
    assert!(state.is_enabled_for(player, true));
    assert!(!state.toggle_player(player, true));
    assert!(!state.is_enabled_for(player, true));
    state.set_enabled_for(player, true);
    assert!(state.is_enabled_for(player, false));

    // Live GUI mutation
    let prev = state.config().replant_saplings;
    state.update_config(|c| c.replant_saplings = !prev);
    assert_eq!(state.config().replant_saplings, !prev);

    // Cooldown lifecycle
    assert!(state.check_cooldown(player, 40).is_none());
    state.start_cooldown(player, 40);
    assert!(state.check_cooldown(player, 40).is_some());
    state.on_player_leave(player);
    assert!(state.check_cooldown(player, 40).is_none());

    // OpenMenuTracker<ConfigMenuSession>
    let menus = OpenMenuTracker::<ConfigMenuSession>::new();
    let _sid = menus.open(
        player,
        7,
        "treefeller_config",
        "minecraft:generic_9x3",
        ConfigMenuSession { size: 27 },
    );
    assert!(menus.matches_menu_type(player, "minecraft:generic_9x3"));
    assert!(menus.close_if_container(player, 99).is_none());
    assert!(menus.close_if_container(player, 7).is_some());
    assert!(menus.is_empty());
}
