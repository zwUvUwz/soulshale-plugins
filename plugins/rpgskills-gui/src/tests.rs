//! Comprehensive unit tests for `rpgskills-gui`.

use std::ffi::c_void;
use std::mem::{offset_of, size_of};
use std::path::Path;
use std::slice;

use abi_support::service::ServiceHeader;
use soulshale_plugin::abi::Uuid;
use uuid::Uuid as StdUuid;

use crate::config::{DataFile, LoadedBundle};
use crate::gui::{FISHING_TREASURES, paginate_total};
use crate::service::{
    RpgSkillsServiceV1, get_party_name_from, get_power_level_from, get_skill_level_from,
    get_skill_xp_from, get_top_from, parse_top_json, uuid_to_bytes,
};
use crate::text::{
    minimessage_to_legacy, normalize_material_id, render_progress_bar, skill_display_name,
    to_small_caps,
};

const LAB_DIR: &str = r"test_fixtures/plugins/McmmoGuiV2";

#[test]
fn parses_all_real_lab_mcmmo_gui_v2_templates() {
    let lab = Path::new(LAB_DIR);
    assert!(lab.is_dir(), "expected lab directory {LAB_DIR} to exist");

    let bundle = LoadedBundle::load_from_dir(lab, lab).expect("load real McmmoGuiV2 bundle");
    assert!(
        bundle.warnings.is_empty(),
        "unexpected load warnings: {:?}",
        bundle.warnings
    );
    assert_eq!(bundle.settings.config_version, 1);
    assert_eq!(bundle.settings.settings.ranking_update_delay, 5);
    assert!(
        !bundle.default_locale().is_empty(),
        "default_locale must be non-empty"
    );

    // All 5 top-level gui/*.yml files
    assert_eq!(bundle.skill_overview.gui.rows, 6);
    assert!(bundle.skill_overview.gui.feature_buttons.contains_key("Mining"));
    assert!(bundle.skill_overview.gui.feature_buttons.contains_key("PlayerTop"));
    assert_eq!(bundle.player_ranking.gui.rows, 6);
    assert!(bundle.player_ranking.gui.feature_buttons.contains_key("Top1"));
    assert!(bundle.player_ranking.gui.feature_buttons.contains_key("Top24"));
    assert!(bundle.ranking_categories().len() >= 15);
    assert_eq!(bundle.fishing_treasure.gui.rows, 6);
    assert!(
        bundle
            .fishing_treasure
            .gui
            .treasure_button
            .as_ref()
            .is_some_and(|t| t.slots.len() == 28)
    );
    assert_eq!(bundle.language_selector.gui.rows, 4);
    assert!(
        bundle
            .language_selector
            .gui
            .feature_buttons
            .contains_key("Language_English")
    );
    assert!(
        bundle
            .party_creation_dialog
            .dialog
            .components
            .contains_key("PartyNameInput")
    );

    // All 19 gui/abilities/*.yml files
    assert_eq!(bundle.abilities.len(), 19, "expected 19 ability templates");
    for expected in [
        "ACROBATICS",
        "ALCHEMY",
        "ARCHERY",
        "AXES",
        "CROSSBOWS",
        "EXCAVATION",
        "FISHING",
        "HERBALISM",
        "MACES",
        "MINING",
        "REPAIR",
        "SALVAGE",
        "SMELTING",
        "SPEARS",
        "SWORDS",
        "TAMING",
        "TRIDENTS",
        "UNARMED",
        "WOODCUTTING",
    ] {
        assert!(
            bundle.abilities.contains_key(expected),
            "missing ability template {expected}"
        );
    }

    // All 4 lang/*.yml files
    assert_eq!(bundle.langs.len(), 4, "expected 4 language files");
    for loc in ["en-us", "vn-vi", "zh-tw", "ru-ru"] {
        assert!(bundle.langs.contains_key(loc), "missing language {loc}");
    }

    let en = bundle.lang(Some("en-us")).expect("en-us language");
    assert_eq!(en.skill_name("MINING"), "Mining");
    assert!(!en.skill_description("MINING").is_empty());
    assert!(!en.ability_name("MINING", "SUPER_BREAKER").is_empty());
    assert!(en.gui_title("PlayerRanking", "").contains("ʀᴀɴᴋɪɴɢ"));
}

#[test]
fn language_preference_persists_to_data_yml() {
    let dir = std::env::temp_dir().join(format!("rpgskills_gui_test_{}", StdUuid::new_v4()));
    let path = dir.join("data.yml");
    let player_a = StdUuid::new_v4();
    let player_b = StdUuid::new_v4();

    let mut data = DataFile::default();
    data.set_language(player_a, "VN-VI");
    data.save(&path).expect("save data.yml");

    let reloaded = DataFile::load(&path).expect("reload data.yml");
    assert_eq!(reloaded.language_for(player_a), Some("vn-vi"));
    assert_eq!(reloaded.language_for(player_b), None);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rpgskills_service_v1_abi_layout_and_mock_callbacks() {
    assert_eq!(offset_of!(RpgSkillsServiceV1, header), 0);
    assert_eq!(size_of::<ServiceHeader>(), 16);
    assert_eq!(
        size_of::<RpgSkillsServiceV1>(),
        size_of::<ServiceHeader>() + (8 * size_of::<*const c_void>())
    );

    extern "C" fn mock_level(
        _ctx: *const c_void,
        _uuid_bytes: *const u8,
        skill_ptr: *const u8,
        skill_len: usize,
    ) -> i32 {
        // SAFETY: test passes valid UTF-8 pointer + length.
        let s = unsafe { std::str::from_utf8_unchecked(slice::from_raw_parts(skill_ptr, skill_len)) };
        if s == "MINING" { 42 } else { 7 }
    }

    extern "C" fn mock_xp(
        _ctx: *const c_void,
        _uuid_bytes: *const u8,
        _skill_ptr: *const u8,
        _skill_len: usize,
    ) -> i64 {
        1337
    }

    extern "C" fn mock_power(_ctx: *const c_void, _uuid_bytes: *const u8) -> i32 {
        250
    }

    extern "C" fn mock_add_xp(
        _ctx: *const c_void,
        _uuid_bytes: *const u8,
        _skill_ptr: *const u8,
        _skill_len: usize,
        _xp: i64,
    ) -> u8 {
        1
    }

    extern "C" fn mock_set_level(
        _ctx: *const c_void,
        _uuid_bytes: *const u8,
        _skill_ptr: *const u8,
        _skill_len: usize,
        _level: i32,
    ) -> u8 {
        1
    }

    extern "C" fn mock_top(
        _ctx: *const c_void,
        _skill_ptr: *const u8,
        _skill_len: usize,
        _limit: u32,
        out_buf: *mut u8,
        out_cap: usize,
    ) -> usize {
        let json = br#"[{"name":"Alice","level":99,"xp":10000},{"name":"Bob","level":55,"xp":4000}]"#;
        let n = json.len().min(out_cap);
        // SAFETY: test passes writable `out_buf` of capacity `out_cap`.
        unsafe { std::ptr::copy_nonoverlapping(json.as_ptr(), out_buf, n) };
        n
    }

    extern "C" fn mock_party(
        _ctx: *const c_void,
        _uuid_bytes: *const u8,
        out_buf: *mut u8,
        out_cap: usize,
    ) -> usize {
        let name = b"Dragons";
        let n = name.len().min(out_cap);
        // SAFETY: test passes writable `out_buf` of capacity `out_cap`.
        unsafe { std::ptr::copy_nonoverlapping(name.as_ptr(), out_buf, n) };
        n
    }

    let svc = RpgSkillsServiceV1 {
        header: ServiceHeader::for_table::<RpgSkillsServiceV1>(1),
        get_skill_level: mock_level,
        get_skill_xp: mock_xp,
        get_power_level: mock_power,
        add_skill_xp: mock_add_xp,
        set_skill_level: mock_set_level,
        get_top_json: mock_top,
        get_party_name: mock_party,
        ctx: std::ptr::null(),
    };

    let player = Uuid { hi: 1, lo: 2 };
    assert_eq!(uuid_to_bytes(player).len(), 16);
    assert_eq!(get_skill_level_from(&svc, player, "mining"), 42);
    assert_eq!(get_skill_level_from(&svc, player, "swords"), 7);
    assert_eq!(get_skill_xp_from(&svc, player, "mining"), 1337);
    assert_eq!(get_power_level_from(&svc, player), 250);
    assert_eq!(get_party_name_from(&svc, player).as_deref(), Some("Dragons"));

    let top = get_top_from(&svc, "overall", 10);
    assert_eq!(top.len(), 2);
    assert_eq!(top[0].name, "Alice");
    assert_eq!(top[0].level, 99);
    assert_eq!(top[1].name, "Bob");
    assert!(parse_top_json("not-json").is_empty());
}

#[test]
fn formatting_and_pagination_helpers() {
    assert_eq!(
        minimessage_to_legacy("<#ff793f><bold>Mining<reset>"),
        "&#ff793f&lMining&r"
    );
    assert_eq!(to_small_caps("abc"), "ᴀʙᴄ");
    assert_eq!(normalize_material_id("IRON_PICKAXE"), "minecraft:iron_pickaxe");
    assert_eq!(normalize_material_id("head-eyJ0"), "minecraft:player_head");
    assert_eq!(skill_display_name("SUPER_BREAKER"), "Super Breaker");
    assert!(render_progress_bar(500, 1000, 10).contains("■■■■■"));
    assert_eq!(paginate_total(0, 3, 24), (0, 1, 0));
    assert_eq!(paginate_total(50, 1, 24), (1, 3, 24));
    assert!(!FISHING_TREASURES.is_empty());
}
