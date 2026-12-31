//! Unit tests for `xpclumps`, including read-only parsing of the real lab `Clumps/config.yml`.

use std::path::Path;

use abi_support::PlayerKey;

use crate::config::{ClumpsConfig, LoadedBundle, world_alias};
use crate::merge::{
    DuplicationGuard, MergeParams, OrbSnapshot, apply_xp_boost, format_snbt_orb_value,
    parse_snbt_orb_value, plan_merges,
};

fn key(id: u64) -> PlayerKey {
    PlayerKey { hi: 0, lo: id }
}

fn orb(id: u64, x: f64, y: f64, z: f64, value: i32) -> OrbSnapshot {
    OrbSnapshot {
        id: key(id),
        x,
        y,
        z,
        value,
    }
}

#[test]
fn parses_real_lab_clumps_config_readonly() {
    let lab_dir = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\Clumps");
    let bundle = LoadedBundle::load_from_dir(lab_dir);
    assert!(
        bundle.warnings.is_empty(),
        "unexpected warnings loading real lab config: {:?}",
        bundle.warnings
    );
    let cfg = &bundle.config;
    assert_eq!(cfg.merge_radius, 2.0);
    assert_eq!(cfg.min_xp_to_merge, 5);
    assert_eq!(cfg.merge_interval_seconds, 10);
    assert_eq!(cfg.instant_collect_radius, 1.5);
    assert!(cfg.enable_instant_collect);
    assert!(cfg.enable_merging);
    assert_eq!(cfg.xp_boost_multiplier, 1.1);
    assert!(cfg.enable_xp_boost);
    assert!(cfg.enable_merge_animations);
    assert!(cfg.prevent_orb_duplication);
    assert!(cfg.world_settings.contains_key("overworld"));
    assert!(cfg.world_settings.contains_key("nether"));

    let overworld = cfg.effective_for("world");
    assert_eq!(overworld.merge_radius, 2.0);
    assert_eq!(overworld.min_xp_to_merge, 5);
    assert_eq!(overworld.merge_interval_seconds, 10);
    assert!(overworld.enable_instant_collect);
    assert!(overworld.enable_merge_animations);
    assert_eq!(overworld.xp_boost_multiplier, 1.1);

    let nether = cfg.effective_for("world_nether");
    assert_eq!(nether.merge_radius, 3.0);
    assert_eq!(nether.min_xp_to_merge, 10);
    assert_eq!(nether.merge_interval_seconds, 15);
    assert!(!nether.enable_instant_collect);
    assert!(!nether.enable_merge_animations);
    assert_eq!(nether.xp_boost_multiplier, 1.2);
}

#[test]
fn world_alias_and_blacklist() {
    assert_eq!(world_alias("world"), "overworld");
    assert_eq!(world_alias("minecraft:the_nether"), "nether");
    assert_eq!(world_alias("world_the_end"), "end");
    assert_eq!(world_alias("arena"), "custom");

    let cfg = ClumpsConfig::from_yaml_str(
        r#"
merge-radius: 2.5
enable-merging: true
enable-instant-collect: true
world-blacklist:
  - nether
  - event_arena
"#,
    )
    .expect("valid yaml");

    let eff_nether = cfg.effective_for("world_nether");
    assert!(eff_nether.blacklisted);
    assert!(!eff_nether.enable_merging);
    assert!(!eff_nether.enable_instant_collect);

    let eff_arena = cfg.effective_for("Event_Arena");
    assert!(eff_arena.blacklisted);
    assert!(!eff_arena.enable_merging);

    let eff_ok = cfg.effective_for("world");
    assert!(!eff_ok.blacklisted);
    assert!(eff_ok.enable_merging);
    assert!(eff_ok.enable_instant_collect);
}

#[test]
fn sanitize_clamps_invalid_values() {
    let mut cfg = ClumpsConfig {
        merge_radius: -5.0,
        instant_collect_radius: f64::NAN,
        xp_boost_multiplier: -1.0,
        min_xp_to_merge: -3,
        merge_interval_seconds: 0,
        max_orb_value: 0,
        pickup_delay_ticks: -10,
        ..ClumpsConfig::default()
    };
    cfg.sanitize();
    assert_eq!(cfg.merge_radius, 2.0);
    assert_eq!(cfg.instant_collect_radius, 1.5);
    assert_eq!(cfg.xp_boost_multiplier, 1.0);
    assert_eq!(cfg.min_xp_to_merge, 0);
    assert_eq!(cfg.merge_interval_seconds, 1);
    assert_eq!(cfg.max_orb_value, 32_767);
    assert_eq!(cfg.pickup_delay_ticks, 0);
}

#[test]
fn merge_radius_and_min_xp_filtering() {
    let orbs = vec![
        orb(1, 0.0, 64.0, 0.0, 10),
        orb(2, 1.5, 64.0, 0.0, 12), // inside radius 2.0
        orb(3, 2.0, 64.0, 0.0, 8),  // exactly on boundary radius 2.0
        orb(4, 2.1, 64.0, 0.0, 20), // outside radius 2.0
        orb(5, 0.2, 64.0, 0.0, 4),  // below min_xp 5
    ];
    let actions = plan_merges(
        &orbs,
        MergeParams {
            radius: 2.0,
            min_xp: 5,
            max_orb_value: 100,
        },
    );
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].target, key(1));
    assert_eq!(actions[0].new_value, 30);
    assert_eq!(actions[0].absorbed, vec![key(2), key(3)]);
}

#[test]
fn merge_respects_max_orb_value_cap_without_losing_xp() {
    let orbs = vec![
        orb(1, 0.0, 64.0, 0.0, 60),
        orb(2, 0.5, 64.0, 0.0, 50), // 60+50=110 > cap 100 -> skip
        orb(3, 0.5, 64.0, 0.0, 40), // 60+40=100 == cap 100 -> merge
        orb(4, 0.5, 64.0, 0.0, 10), // 100+10 > cap 100 -> skip
    ];
    let actions = plan_merges(
        &orbs,
        MergeParams {
            radius: 2.0,
            min_xp: 5,
            max_orb_value: 100,
        },
    );
    assert_eq!(actions.len(), 2);
    assert_eq!(actions[0].target, key(1));
    assert_eq!(actions[0].new_value, 100);
    assert_eq!(actions[0].absorbed, vec![key(3)]);
    assert_eq!(actions[1].target, key(2));
    assert_eq!(actions[1].new_value, 60);
    assert_eq!(actions[1].absorbed, vec![key(4)]);
    let total_xp: i32 = actions.iter().map(|a| a.new_value).sum();
    assert_eq!(total_xp, 160);
}

#[test]
fn boost_and_snbt_helpers() {
    assert_eq!(apply_xp_boost(10, 1.1, true), 11);
    assert_eq!(apply_xp_boost(10, 1.2, true), 12);
    assert_eq!(apply_xp_boost(10, 1.5, false), 10);
    assert_eq!(apply_xp_boost(0, 1.5, true), 0);

    assert_eq!(parse_snbt_orb_value("{Age:12s,Value:42s,Health:5s}"), Some(42));
    assert_eq!(parse_snbt_orb_value("{Value: 32767}"), Some(32_767));
    assert_eq!(parse_snbt_orb_value("{Health:5s}"), None);
    assert_eq!(format_snbt_orb_value(250), "{Value:250s}");
    assert_eq!(format_snbt_orb_value(99_999), "{Value:32767s}");
}

#[test]
fn duplication_guard_tracks_consumed_orbs() {
    let mut guard = DuplicationGuard::new();
    let id = key(42);
    assert!(!guard.is_consumed(id));
    assert!(guard.mark_consumed(id));
    assert!(guard.is_consumed(id));
    assert!(!guard.mark_consumed(id));
    assert_eq!(guard.len(), 1);
    guard.clear();
    assert!(guard.is_empty());
}
