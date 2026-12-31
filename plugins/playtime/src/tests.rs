//! Unit tests for `playtime`, including read-only verification of all real lab YAML files
//! in `d:\MC\MC_Soulshale_Test\run\plugins\PlayTime\`.

use std::collections::HashSet;
use std::path::Path;

use uuid::Uuid;

use crate::config::{LoadedBundle, RewardType};
use crate::placeholders::resolve_placeholder;
use crate::rewards::{
    PermissionChecker, RewardStatus, evaluate_reward, update_streaks_for_player,
};
use crate::storage::{PlayTimeStorage, StreakProgress};
use crate::text::{format_duration, format_join_date};

struct MockPerms {
    allowed: HashSet<String>,
}

impl MockPerms {
    fn allow_all(perms: &[&str]) -> Self {
        Self {
            allowed: perms.iter().map(|s| (*s).to_owned()).collect(),
        }
    }
}

impl PermissionChecker for MockPerms {
    fn has_permission(&self, node: &str) -> bool {
        self.allowed.contains(node)
    }
}

fn lab_dir() -> &'static Path {
    Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\PlayTime")
}

#[test]
fn parses_all_real_lab_yaml_files_readonly() {
    let dir = lab_dir();
    if !dir.is_dir() {
        return;
    }
    let bundle = LoadedBundle::load_from_dir(dir).expect("load real PlayTime configs");
    assert!(
        bundle.warnings.is_empty(),
        "unexpected warnings: {:?}",
        bundle.warnings
    );

    // Config & messages parity
    assert_eq!(bundle.config.settings.join_date_format, "dd-MM-yyyy");
    assert!(bundle.config.settings.afk.enabled);
    assert_eq!(bundle.config.settings.afk.threshold_seconds, 300);
    assert!(bundle.config.settings.rewards.enabled);
    assert!(bundle.config.settings.rewards.auto_claim_enabled);
    assert_eq!(bundle.config.guis.top.display_count, 10);
    assert_eq!(bundle.config.guis.rewards_main.size, 27);
    assert_eq!(bundle.config.guis.rewards_type.size, 54);
    assert!(bundle.messages.prefix.contains("ᴘʟᴀʏᴛɪᴍᴇ"));
    assert!(!bundle.messages.playtime_self.is_empty());
    assert!(!bundle.messages.help.is_empty());

    // All 5 reward categories present
    for rt in RewardType::ALL {
        let cat = bundle.rewards.get(&rt).expect("reward category exists");
        assert!(
            !cat.rewards.is_empty(),
            "expected at least 1 reward in {}",
            rt.as_str()
        );
    }

    // Read-only data.yml + daily-playtime.yml + streaks-data.yml + achieved-rewards.yml + exclusions.yml
    let storage = PlayTimeStorage::open(dir).expect("open real PlayTime storage");
    assert!(storage.player_count() >= 1);
    assert!(storage.daily_date_count() >= 1);

    let top = storage.top_overall(5);
    assert!(!top.is_empty());
    assert!(!top[0].name.is_empty());
    assert!(top[0].seconds > 0);
}

#[test]
fn duration_and_date_formatting() {
    let settings = crate::config::PlayTimeSettings::default();
    assert_eq!(format_duration(0, &settings), "0s");
    assert_eq!(format_duration(511, &settings), "8m 31s");
    assert_eq!(format_duration(90_061, &settings), "1d 1h 1m 1s");

    let formatted = format_join_date(1_766_448_000_000, "dd-MM-yyyy");
    assert_eq!(formatted.len(), 10);
}

#[test]
fn reward_evaluation_and_streaks() {
    let dir = lab_dir();
    let bundle = if dir.is_dir() {
        LoadedBundle::load_from_dir(dir).expect("load bundle")
    } else {
        return;
    };

    let tmp = std::env::temp_dir().join(format!("playtime_test_{}", Uuid::new_v4()));
    let storage = PlayTimeStorage::open(&tmp).expect("open temp storage");
    let u = Uuid::new_v4();
    storage.seed_player(u, "Tester", 7_200, 3_600);
    let snap = storage.snapshot(u).expect("snapshot");

    // Constant reward: two_hours (no permissions required, eligible at 7200s)
    let constant = bundle
        .find_reward(RewardType::Constant, "two_hours")
        .expect("two_hours");
    let eval_c = evaluate_reward(&bundle, &storage, &snap, constant, &MockPerms::allow_all(&[]));
    assert_eq!(eval_c.status, RewardStatus::Eligible);
    storage.set_constant_claim_count(u, "two_hours", 1);
    let eval_c2 = evaluate_reward(&bundle, &storage, &snap, constant, &MockPerms::allow_all(&[]));
    assert_eq!(eval_c2.status, RewardStatus::NotEligible);

    // Daily reward: half_hour (900s, requires perms)
    let daily = bundle
        .find_reward(RewardType::Daily, "half_hour")
        .expect("half_hour");
    let eval_d_noperm = evaluate_reward(&bundle, &storage, &snap, daily, &MockPerms::allow_all(&[]));
    assert_eq!(eval_d_noperm.status, RewardStatus::MissingPermission);
    let eval_d_ok = evaluate_reward(
        &bundle,
        &storage,
        &snap,
        daily,
        &MockPerms::allow_all(&["playtime.rewards.daily1", "playtime.rewards.rank1"]),
    );
    assert_eq!(eval_d_ok.status, RewardStatus::Eligible);

    // Streak progression
    storage.set_streak_progress(
        u,
        "example1",
        StreakProgress {
            days_played: 6,
            last_date: String::from("2026-12-24"),
            last_claimed_date: String::new(),
        },
    );
    update_streaks_for_player(&bundle, &storage, &snap, "2026-12-25");
    assert_eq!(storage.streak_progress(u, "example1").days_played, 7);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn top_sorting_and_yaml_roundtrip() {
    let tmp = std::env::temp_dir().join(format!("playtime_rt_{}", Uuid::new_v4()));
    let storage = PlayTimeStorage::open(&tmp).expect("open temp storage");
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    storage.seed_player(a, "Alice", 120, 60);
    storage.seed_player(b, "Bob", 3_725, 900);
    storage.mark_achieved(b, RewardType::Daily, "half_hour");
    storage.set_streak_progress(
        b,
        "example1",
        StreakProgress {
            days_played: 3,
            last_date: String::from("2026-12-25"),
            last_claimed_date: String::new(),
        },
    );
    storage.save_all().expect("save yaml");

    let reloaded = PlayTimeStorage::open(&tmp).expect("reload yaml");
    assert_eq!(reloaded.player_count(), 2);
    let top = reloaded.top_overall(2);
    assert_eq!(top[0].name, "Bob");
    assert_eq!(top[0].seconds, 3_725);
    assert_eq!(top[1].name, "Alice");
    assert!(reloaded.has_achieved(b, RewardType::Daily, "half_hour"));
    assert_eq!(reloaded.streak_progress(b, "example1").days_played, 3);

    // Regression: constant_counts must survive save/reload (no infinite reward dupe).
    reloaded.set_constant_claim_count(b, "two_hours", 4);
    reloaded.save_all().expect("save constant_counts");
    let reloaded2 = PlayTimeStorage::open(&tmp).expect("reload constant_counts");
    assert_eq!(reloaded2.constant_claim_count(b, "two_hours"), 4);

    // Regression: atomic try_claim_reward blocks double claim.
    assert!(
        reloaded2
            .try_claim_reward(b, RewardType::Unique, "one_hour", 4000, 3600, 0, false, "2026-12-25")
            .is_ok()
    );
    assert_eq!(
        reloaded2.try_claim_reward(
            b,
            RewardType::Unique,
            "one_hour",
            4000,
            3600,
            0,
            false,
            "2026-12-25"
        ),
        Err("claimed")
    );
    assert_eq!(
        reloaded2.try_claim_reward(b, RewardType::Constant, "two_hours", 7200, 3600, 0, false, "2026-12-25"),
        Err("not-eligible")
    );

    // Placeholder checks
    let bundle = LoadedBundle::load_from_dir(&tmp).expect("default bundle");
    let bob_snap = reloaded2.snapshot(b).expect("bob snap");
    assert_eq!(
        resolve_placeholder(&bundle, &reloaded2, Some(&bob_snap), "hours"),
        Some(String::from("1"))
    );
    assert_eq!(
        resolve_placeholder(&bundle, &reloaded2, Some(&bob_snap), "minutes"),
        Some(String::from("62"))
    );
    assert_eq!(
        resolve_placeholder(&bundle, &reloaded2, Some(&bob_snap), "seconds"),
        Some(String::from("3725"))
    );
    assert_eq!(
        resolve_placeholder(&bundle, &reloaded2, None, "top_1_name"),
        Some(String::from("Bob"))
    );
    assert_eq!(
        resolve_placeholder(&bundle, &reloaded2, None, "top_9_name"),
        Some(String::from("---"))
    );
    assert_eq!(
        resolve_placeholder(&bundle, &reloaded2, Some(&bob_snap), "streak"),
        Some(String::from("3"))
    );

    let _ = std::fs::remove_dir_all(&tmp);
}
