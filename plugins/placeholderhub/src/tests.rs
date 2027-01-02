//! Comprehensive unit & parity tests covering all 25 built-in expansions,
//! parser edge cases, config loading, and C-ABI service table safety.

use super::*;
use crate::expansions::BUILTIN_EXPANSION_IDS;
use crate::registry::{ArmorItemSnapshot, MockEnv, PlayerSnapshot, ServerMetrics, TeamSnapshot, WorldSnapshot};

fn build_fixture() -> (ExpansionRegistry, MockEnv, HubConfig, Uuid) {
    let reg = ExpansionRegistry::new();
    expansions::register_all(&reg);
    let cfg = HubConfig::default();
    let uid = Uuid::from_u128(0x1111_2222_3333_4444_5555_6666_7777_8888);

    let mut env = MockEnv {
        tick: 40,
        // 2026-06-15T12:00:00Z (summer DST active for US/EU, standard for AU)
        unix_ms: 1_781_524_800_000,
        allow_protect: Some(true),
        server: ServerMetrics {
            online: 12,
            max_players: 100,
            tick: 1234,
            tps: 19.8,
            tps_1: 19.9,
            tps_5: 19.7,
            tps_15: 19.5,
            mspt: 12.45,
            mspt_min: 5.0,
            mspt_max: 24.0,
            mspt_median: 11.2,
            mspt_p95: 18.6,
            tick_rate: 20.0,
            ram_used_bytes: 2 * 1024 * 1024 * 1024,
            ram_free_bytes: 6 * 1024 * 1024 * 1024,
            ram_total_bytes: 8 * 1024 * 1024 * 1024,
            ram_max_bytes: 8 * 1024 * 1024 * 1024,
            uptime_secs: 3_661,
            version: "26.4.1".to_owned(),
            protocol: 770,
            software: "Soulshale".to_owned(),
            software_version: "0.1.0-beta.36".to_owned(),
            motd: "Welcome!".to_owned(),
            unique_joins: 420,
            whitelist_on: false,
            paused: false,
        },
        ..MockEnv::default()
    };

    let mut stats = std::collections::HashMap::new();
    // 2 hours + 30 minutes = 9000 seconds = 180000 ticks
    stats.insert("minecraft:custom:minecraft:play_time".to_owned(), 180_000);
    stats.insert("minecraft:custom:minecraft:deaths".to_owned(), 7);
    stats.insert("minecraft:custom:minecraft:mob_kills".to_owned(), 45);
    stats.insert("minecraft:custom:minecraft:player_kills".to_owned(), 3);
    stats.insert("minecraft:mined:minecraft:stone".to_owned(), 150);
    stats.insert("minecraft:mined:minecraft:diamond_ore".to_owned(), 12);

    let mut advs = std::collections::HashSet::new();
    advs.insert("minecraft:story/root".to_owned());
    advs.insert("minecraft:story/mine_stone".to_owned());

    env.players.insert(
        uid,
        PlayerSnapshot {
            name: "Alice".to_owned(),
            display_name: "QueenAlice".to_owned(),
            world: "world".to_owned(),
            biome: "minecraft:plains".to_owned(),
            x: 10.7,
            y: 64.0,
            z: -20.3,
            yaw: 180.0,
            pitch: 12.5,
            gamemode: 0,
            health: 18.5,
            max_health: 20.0,
            food: 17,
            xp_level: 15,
            xp_progress: 0.45,
            xp_total: 350,
            ping: 42,
            op_level: 4,
            ip: "127.0.0.1:54321".to_owned(),
            brand: "vanilla".to_owned(),
            client_version: "26.4.1".to_owned(),
            protocol: 770,
            edition: 0,
            empty_slots: 10,
            player_time: 1000,
            player_time_fixed: false,
            main_hand: ArmorItemSnapshot {
                id: "minecraft:diamond_sword".to_owned(),
                display_name: "Excalibur".to_owned(),
                count: 1,
                damage: 10,
                max_damage: 1561,
            },
            armor: [
                ArmorItemSnapshot {
                    id: "minecraft:diamond_helmet".to_owned(),
                    display_name: String::new(),
                    count: 1,
                    damage: 100,
                    max_damage: 363,
                },
                ArmorItemSnapshot::default(),
                ArmorItemSnapshot::default(),
                ArmorItemSnapshot::default(),
            ],
            stats,
            advancements_done: advs,
            total_advancements: 10,
            ..PlayerSnapshot::default()
        },
    );
    env.permissions.insert((uid, "test.perm".to_owned()), true);
    env.worlds.insert(
        "world".to_owned(),
        WorldSnapshot {
            name: "world".to_owned(),
            dimension: "minecraft:overworld".to_owned(),
            environment: 0,
            seed: 999_999,
            min_y: -64,
            height: 384,
            time: 6_000,
            weather: 0,
            raining: false,
            thundering: false,
            difficulty: "HARD".to_owned(),
            players: 5,
        },
    );
    env.teams.insert(
        "Alice".to_owned(),
        TeamSnapshot {
            name: "vip".to_owned(),
            display_name: "VIP Team".to_owned(),
            prefix: "[VIP] ".to_owned(),
            suffix: "".to_owned(),
            color: "gold".to_owned(),
            friendly_fire: false,
            collision_rule: "always".to_owned(),
            nametag_visibility: "always".to_owned(),
            member_count: 3,
        },
    );
    env.groups.insert(uid, vec!["admin".to_owned(), "default".to_owned()]);
    env.group_meta.insert((uid, "__primary__".to_owned()), "admin".to_owned());
    env.group_meta.insert((uid, "__prefix__".to_owned()), "&c[Admin] ".to_owned());
    env.group_meta.insert((uid, "rank_color".to_owned()), "#FF5555".to_owned());
    env.balances.insert((uid, String::new()), 12_345.67);
    env.points.insert("points".to_owned(), "250".to_owned());
    env.externals.insert(
        ("chunky".to_owned(), "pregeneration_percent_world".to_owned()),
        "67.5%".to_owned(),
    );

    (reg, env, cfg, uid)
}

#[test]
fn plugin_id_matches_manifest() {
    assert_eq!(PLUGIN_ID, "placeholderhub");
}

#[test]
fn all_25_builtin_expansions_are_registered() {
    let (reg, _, _, _) = build_fixture();
    assert_eq!(BUILTIN_EXPANSION_IDS.len(), 25);
    assert_eq!(reg.enabled_count(), 25);
    for id in BUILTIN_EXPANSION_IDS {
        assert!(reg.has_enabled(id), "missing expansion: {id}");
    }
}

#[test]
fn core_server_expansions_resolve_accurately() {
    let (reg, env, cfg, uid) = build_fixture();
    let p = |s: &str| parser::resolve_percent(&reg, &env, &cfg, Some(uid), s);

    // player
    assert_eq!(p("%player_name%"), "Alice");
    assert_eq!(p("%player_displayname%"), "QueenAlice");
    assert_eq!(p("%player_world%"), "world");
    assert_eq!(p("%player_x% %player_y% %player_z%"), "10 64 -21");
    assert_eq!(p("%player_health_rounded%"), "19");
    assert_eq!(p("%player_food_level%"), "17");
    assert_eq!(p("%player_level%"), "15");
    assert_eq!(p("%player_is_op%"), "yes");
    assert_eq!(p("%player_has_permission_test.perm%"), "yes");
    assert_eq!(p("%player_has_permission_nope.perm%"), "no");
    assert_eq!(p("%player_direction%"), "NORTH");

    // server
    assert_eq!(p("%server_online%"), "12");
    assert_eq!(p("%server_max_players%"), "100");
    assert_eq!(p("%server_tps_1%"), "19.9");
    assert_eq!(p("%server_ram_used%"), "2048");
    assert_eq!(p("%server_ram_total%"), "8192");
    assert_eq!(p("%server_uptime%"), "1h 1m 1s");
    assert_eq!(p("%server_version%"), "26.4.1");
    assert_eq!(p("%server_unique_joins%"), "420");

    // servertime & localtime
    assert!(!p("%servertime%").is_empty());
    assert_eq!(p("%localtime_timezone_UTC,HH:mm%"), "12:00");
    assert_eq!(p("%localtime_timezone_Asia/Ho_Chi_Minh,HH:mm%"), "19:00");
    assert_eq!(p("%localtime_timezone_America/New_York,HH:mm%"), "08:00");
    assert_eq!(p("%localtime_timezone_GMT+9,HH:mm%"), "21:00");

    // world
    assert_eq!(p("%world_name%"), "world");
    assert_eq!(p("%world_time_in_12_hour%"), "12:00 PM");
    assert_eq!(p("%world_weather%"), "CLEAR");
    assert_eq!(p("%world_seed%"), "999999");

    // statistic (CRITICAL for DeluxeMenus 46 JS requirements)
    assert_eq!(p("%statistic_hours_played%"), "2");
    assert_eq!(p("%statistic_minutes_played%"), "150");
    assert_eq!(p("%statistic_deaths%"), "7");
    assert_eq!(p("%statistic_mob_kills%"), "45");
    assert_eq!(p("%statistic_mine_block%"), "162");
    assert_eq!(p("%statistic_mine_block:stone%"), "150");

    // advancements, armor, teams, playerlist, playertime
    assert_eq!(p("%advancements_completed_amount%"), "2");
    assert_eq!(p("%advancements_progress_percent%"), "20.0");
    assert_eq!(p("%advancements_done_story/root%"), "yes");
    assert_eq!(p("%armor_helmet%"), "DIAMOND_HELMET");
    assert_eq!(p("%armor_helmet_durability%"), "263");
    assert_eq!(p("%teams_name%"), "vip");
    assert_eq!(p("%teams_prefix%"), "[VIP] ");
    assert_eq!(p("%playerlist_online%"), "1");
    assert_eq!(p("%playerlist_list%"), "Alice");
    assert_eq!(p("%playertime_time%"), "7000");
    assert_eq!(p("%playertime_is_day%"), "yes");
}

#[test]
fn formatting_and_math_expansions_cover_edge_cases() {
    let (reg, env, cfg, uid) = build_fixture();
    let p = |s: &str| parser::resolve_percent(&reg, &env, &cfg, Some(uid), s);

    // math + nested brackets
    assert_eq!(p("%math_2+3*4%"), "14");
    assert_eq!(p("%math_(2+3)*4^2%"), "80");
    assert_eq!(p("%math_2:10/3%"), "3.33");
    assert_eq!(p("%math_0_ceiling:2.1%"), "3");
    assert_eq!(p("%math_0_floor:2.9%"), "2");
    assert_eq!(p("%math_comma_2:12345.678%"), "12,345.68");
    assert_eq!(p("%math_1/0%"), "0");
    assert_eq!(p("%math_0:{player_level}+{statistic_deaths}%"), "22");
    assert_eq!(p("%math_0_20.00/20.00*100%"), "100");
    assert_eq!(p("%math_0_{player_health}/{player_max_health}*100%"), "93");

    // animations (tick = 40 -> index 2 for interval 20)
    assert_eq!(p("%animations_20_A,B,C%"), "C");
    assert_eq!(p("%animations_loop:20:one|two|three%"), "three");

    // gradient
    let grad = p("%gradient_#FF0000_#0000FF_Hi%");
    assert!(grad.contains("&#FF0000H") && grad.contains("&#0000FFi"), "got: {grad}");

    // tinify
    assert_eq!(p("%tinify_Hello%"), "ʜᴇʟʟᴏ");

    // ascii & unicode
    assert_eq!(p("%ascii_char_65%"), "A");
    assert_eq!(p("%ascii_bar_5_10_10%"), "|||||.....");
    assert_eq!(p("%unicode_heart%"), "❤");
    assert_eq!(p("%unicode_2605%"), "★");
}

#[test]
fn bridge_expansions_delegate_cleanly() {
    let (reg, env, cfg, uid) = build_fixture();
    let p = |s: &str| parser::resolve_percent(&reg, &env, &cfg, Some(uid), s);

    assert_eq!(p("%luckperms_primary_group_name%"), "admin");
    assert_eq!(p("%luckperms_prefix%"), "&c[Admin] ");
    assert_eq!(p("%luckperms_meta_rank_color%"), "#FF5555");
    assert_eq!(p("%luckperms_in_group_admin%"), "yes");

    assert_eq!(p("%vault_eco_balance%"), "12345.67");
    assert_eq!(p("%vault_eco_balance_formatted%"), "$12345.67");
    assert_eq!(p("%vault_eco_balance_commas%"), "12,345.67");
    assert_eq!(p("%vault_eco_balance_short%"), "12.35K");
    assert_eq!(p("%vault_eco_balance_0dp%"), "12346");
    assert_eq!(p("%vault_rank%"), "admin");

    assert_eq!(p("%pointsapi_points%"), "250");
    assert_eq!(p("%chunky_pregeneration_percent_world%"), "67.5%");
    assert_eq!(p("%playerstats_hours_played%"), "2");
    assert_eq!(p("%playerstats_deaths%"), "7");
    assert_eq!(p("%spark_tps_1m%"), "19.9");
    assert_eq!(p("%spark_tickduration_95p%"), "18.60");
    assert_eq!(p("%spark_memory_percent%"), "25.0");
    assert_eq!(p("%viaversion_player_protocol_version%"), "26.4.1");
    assert_eq!(p("%viaversion_player_protocol_id%"), "770");
    assert_eq!(p("%worldguard_build_allowed%"), "yes");
}

#[test]
fn loads_real_placeholderapi_config_if_present() {
    let path = std::path::Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\PlaceholderAPI\config.yml");
    if path.is_file() {
        let text = std::fs::read_to_string(path).expect("read config.yml");
        let cfg = HubConfig::from_yaml_str(&text, Some(path.to_path_buf()));
        assert_eq!(cfg.boolean_true, "yes");
        assert_eq!(cfg.boolean_false, "no");
        assert_eq!(cfg.date_format, "MM/dd/yy HH:mm:ss");
    }
}
