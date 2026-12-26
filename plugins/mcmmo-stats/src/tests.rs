//! Comprehensive unit tests for `mcmmo-stats`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use soulshale_plugin::abi::Uuid;

use crate::config::{ALL_SKILLS, ALL_STATS, LoadedBundle};
use crate::engine::{AllocateResult, StatsEngine};
use crate::placeholders::resolve_placeholder;
use crate::service::RpgSkillsProvider;
use crate::storage::{StatsStore, uuid_to_dashed};

#[derive(Debug, Default)]
struct MockRpgSkills {
    available: bool,
    levels: BTreeMap<String, i32>,
}

impl MockRpgSkills {
    fn with_levels(levels: &[(&str, i32)]) -> Self {
        let mut map = BTreeMap::new();
        for (k, v) in levels {
            map.insert((*k).to_ascii_uppercase(), *v);
        }
        Self {
            available: true,
            levels: map,
        }
    }

    fn unavailable() -> Self {
        Self {
            available: false,
            levels: BTreeMap::new(),
        }
    }
}

impl RpgSkillsProvider for MockRpgSkills {
    fn is_available(&self) -> bool {
        self.available
    }

    fn get_skill_level(&self, _player: Uuid, skill: &str) -> i32 {
        self.levels
            .get(&skill.to_ascii_uppercase())
            .copied()
            .unwrap_or(0)
    }

    fn get_skill_xp(&self, _player: Uuid, skill: &str) -> f64 {
        f64::from(self.get_skill_level(_player, skill)) * 100.0
    }

    fn get_power_level(&self, _player: Uuid) -> i32 {
        self.levels.values().copied().sum()
    }

    fn add_skill_xp(&self, _player: Uuid, _skill: &str, _xp: f64) -> bool {
        self.available
    }

    fn set_skill_level(&self, _player: Uuid, _skill: &str, _level: i32) -> bool {
        self.available
    }

    fn get_top_json(&self, _skill: &str, _limit: i32) -> Option<String> {
        if self.available {
            Some("[]".to_owned())
        } else {
            None
        }
    }

    fn get_party_name(&self, _player: Uuid) -> Option<String> {
        if self.available {
            Some("TestParty".to_owned())
        } else {
            None
        }
    }
}

fn temp_test_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "mcmmo_stats_test_{label}_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("lang")).expect("mkdir lang");
    dir
}

fn write_sample_config(dir: &Path) {
    std::fs::write(
        dir.join("config.yml"),
        "language: \"en-us\"\nstorage:\n  sqlite:\n    file: \"data/player_stats.db\"\nmcmmo:\n  level-cap: 300\n  mode: \"STANDARD\"\n  formula:\n    level-interval: 10\n    points-per-milestone: 1\n    multiplier: 1.0\n",
    )
    .expect("write config.yml");

    let mut stats_yml = String::from("stats:\n");
    for (idx, stat_id) in ALL_STATS.iter().enumerate() {
        let attr = match *stat_id {
            "HEALTH" => "GENERIC_MAX_HEALTH",
            "ATTACK_DAMAGE" => "GENERIC_ATTACK_DAMAGE",
            "ARMOR" => "GENERIC_ARMOR",
            _ => "NONE",
        };
        let slot = 10 + idx;
        stats_yml.push_str(&format!(
            "  {stat_id}:\n    enabled: true\n    attribute: \"{attr}\"\n    name: \"{stat_id}\"\n    icon: \"PAPER\"\n    slot: {slot}\n    value-per-point: 1.0\n    max-points-cap: 50\n    max-total-bonus: 100.0\n    bonus-format: \"+{{value}}\"\n"
        ));
    }
    std::fs::write(dir.join("stats.yml"), stats_yml).expect("write stats.yml");

    let mut hybrid_yml = String::from("hybrid:\n  enabled: true\npassive_scaling:\n");
    for skill in ALL_SKILLS {
        let (stat, per_level) = if *skill == "SWORDS" {
            ("ATTACK_DAMAGE", 0.02)
        } else {
            ("HEALTH", 0.01)
        };
        hybrid_yml.push_str(&format!(
            "  {skill}:\n    stats:\n      {stat}: {per_level}\n"
        ));
    }
    hybrid_yml.push_str(
        "milestones:\n  enabled: true\n  rewards:\n    50: 5\n    100: 10\n    300: 50\n",
    );
    std::fs::write(dir.join("hybrid.yml"), hybrid_yml).expect("write hybrid.yml");

    std::fs::write(
        dir.join("gui.yml"),
        "main-gui:\n  title: \"RPG Stats\"\n  rows: 6\nreset-confirm-gui:\n  title: \"Confirm Reset\"\n  rows: 3\n",
    )
    .expect("write gui.yml");

    std::fs::write(
        dir.join("lang").join("en-us.yml"),
        "prefix: \"[McMmoStats] \"\nreload-ok: \"Reloaded.\"\n",
    )
    .expect("write en-us.yml");
}

#[test]
fn sample_yaml_and_sqlite_schema_roundtrip() {
    let dir = temp_test_dir("schema");
    write_sample_config(&dir);

    let bundle = LoadedBundle::load_from_dir(&dir);
    assert!(
        bundle.warnings.is_empty(),
        "unexpected warnings loading YAML: {:?}",
        bundle.warnings
    );
    assert_eq!(bundle.stats.len(), 12, "expected 12 stat definitions");
    for stat_id in ALL_STATS {
        assert!(bundle.stat(stat_id).is_some(), "missing stat {stat_id}");
    }
    assert_eq!(bundle.hybrid.passive_scaling.len(), 19, "expected 19 skills");
    assert_eq!(bundle.hybrid.milestone_rewards.get(&50), Some(&5));
    assert_eq!(bundle.hybrid.milestone_rewards.get(&300), Some(&50));
    assert!(!bundle.messages.is_empty(), "expected loaded locale messages");

    let db_path = dir.join("data").join("player_stats.db");
    let store = StatsStore::open(&db_path).expect("open temp db");
    let engine = StatsEngine::with_components(&dir, &db_path, Arc::new(MockRpgSkills::unavailable()))
        .expect("init engine");
    let player = Uuid { hi: 1, lo: 2 };
    engine.give_points(player, Some("TestPlayer"), 5).expect("give");

    assert_eq!(store.count_players().expect("count players"), 1);
    assert_eq!(store.count_stats().expect("count stats"), 12);
    assert_eq!(store.count_milestones().expect("count milestones"), 0);

    let uuid = store
        .find_uuid_by_name("TestPlayer")
        .expect("query TestPlayer")
        .expect("TestPlayer exists");
    let rec = store
        .load_player(&uuid)
        .expect("load TestPlayer")
        .expect("TestPlayer record");
    assert_eq!(rec.player_name, "TestPlayer");
    assert_eq!(rec.allocated.len(), 12);

    drop(engine);
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn allocation_reset_and_milestone_roundtrip() {
    let dir = temp_test_dir("roundtrip");
    write_sample_config(&dir);
    let db_path = dir.join("data").join("player_stats.db");

    let skills = Arc::new(MockRpgSkills::with_levels(&[
        ("SWORDS", 120),
        ("MINING", 55),
    ]));
    let engine = StatsEngine::with_components(&dir, &db_path, skills).expect("init engine");
    let player = Uuid {
        hi: 0x0102_0304_0506_0708,
        lo: 0x1112_1314_1516_1718,
    };

    // Claim milestones: SWORDS >= 50 (+5) & >= 100 (+10), MINING >= 50 (+5) => total 20
    let claimed = engine
        .claim_milestones(player, Some("Tester"))
        .expect("claim milestones");
    assert_eq!(claimed.len(), 3);
    assert_eq!(engine.get_available_points(player), 20);
    assert_eq!(engine.get_total_points(player), 20);

    // Re-claiming must be blocked (anti-exploit)
    let reclaimed = engine
        .claim_milestones(player, Some("Tester"))
        .expect("reclaim milestones");
    assert!(reclaimed.is_empty());
    assert_eq!(engine.get_available_points(player), 20);

    // Give extra points and allocate
    engine.give_points(player, Some("Tester"), 10).expect("give");
    assert_eq!(engine.get_available_points(player), 30);

    let res = engine
        .allocate(player, Some("Tester"), "health", 12)
        .expect("allocate health");
    assert_eq!(
        res,
        AllocateResult::Ok {
            stat_id: "HEALTH".to_owned(),
            allocated: 12,
            new_stat_points: 12,
            available_remaining: 18,
        }
    );

    // Hybrid passive bonus check: SWORDS 120 * 0.02 = 2.4 attack damage
    let atk_bonus = engine.get_total_bonus(player, "ATTACK_DAMAGE");
    assert!((atk_bonus - 2.4).abs() < 0.001, "got {atk_bonus}");

    // Placeholders
    assert_eq!(
        resolve_placeholder(&engine, Some(player), "points").as_deref(),
        Some("18")
    );
    assert_eq!(
        resolve_placeholder(&engine, Some(player), "total_points").as_deref(),
        Some("30")
    );
    assert_eq!(
        resolve_placeholder(&engine, Some(player), "stat_health").as_deref(),
        Some("12")
    );
    assert_eq!(
        resolve_placeholder(&engine, Some(player), "power_level").as_deref(),
        Some("175")
    );

    // Reset refunds all 12 allocated points
    let refunded = engine.reset_stats(player, Some("Tester")).expect("reset");
    assert_eq!(refunded, 12);
    assert_eq!(engine.get_available_points(player), 30);
    assert_eq!(engine.get_allocated_stat(player, "HEALTH"), 0);

    // Verify persistence via fresh read
    let persisted = engine
        .store()
        .load_player(&uuid_to_dashed(player))
        .expect("reload")
        .expect("record exists");
    assert_eq!(persisted.available_points, 30);
    assert_eq!(persisted.claimed_milestones.len(), 3);

    drop(engine);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn graceful_degradation_without_rpgskills() {
    let dir = temp_test_dir("no_rpgskills");
    write_sample_config(&dir);
    let db_path = dir.join("data").join("player_stats.db");

    let engine = StatsEngine::with_components(
        &dir,
        &db_path,
        Arc::new(MockRpgSkills::unavailable()),
    )
    .expect("init engine");
    let player = Uuid { hi: 42, lo: 99 };

    assert_eq!(engine.power_level(player), 0);
    assert!(engine.read_skill_levels(player).is_empty());
    assert!(
        engine
            .claim_milestones(player, Some("Offline"))
            .expect("claim ok")
            .is_empty()
    );
    assert_eq!(engine.expected_formula_points(player), 0);

    // Manual admin points still work even without rpgskills.v1
    engine
        .give_points(player, Some("Offline"), 5)
        .expect("give works");
    assert_eq!(
        engine
            .allocate(player, Some("Offline"), "armor", 3)
            .expect("alloc works"),
        AllocateResult::Ok {
            stat_id: "ARMOR".to_owned(),
            allocated: 3,
            new_stat_points: 3,
            available_remaining: 2,
        }
    );

    drop(engine);
    let _ = std::fs::remove_dir_all(&dir);
}
