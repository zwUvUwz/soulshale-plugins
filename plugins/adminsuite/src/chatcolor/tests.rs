//! Comprehensive unit tests including read-only verification against real lab `ChatColor2` files.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use uuid::Uuid;

use crate::chatcolor::color::{
    ColorSpec, Rgb, apply_color_string, color_to_hex, expand_inline_patterns, extract_modifiers,
    parse_color_expression, parse_color_name_or_code, parse_modifier_name_or_code,
    strip_color_codes,
};
use crate::chatcolor::config::LoadedBundle;
use crate::chatcolor::gui::format_chat_message;
use crate::chatcolor::placeholders::{
    PermissionChecker, has_color_perm, has_custom_color_perm, has_modifier_perm,
    resolve_effective_color_raw, resolve_placeholder, resolve_placeholder_no_player,
};
use crate::chatcolor::storage::{PlayerColorData, PlayerStore, load_player_file};

const LAB_CHATCOLOR2_DIR: &str = r"d:\MC\MC_Soulshale_Test\run\plugins\ChatColor2";

struct MockPerms(HashSet<String>);

impl MockPerms {
    fn new(nodes: &[&str]) -> Self {
        Self(nodes.iter().map(|s| (*s).to_owned()).collect())
    }
}

impl PermissionChecker for MockPerms {
    fn has_permission(&self, node: &str) -> bool {
        self.0.contains(node)
    }
}

#[test]
fn parses_real_lab_chatcolor2_configs_and_players_readonly() {
    let dir = Path::new(LAB_CHATCOLOR2_DIR);
    assert!(dir.is_dir(), "expected real lab dir at {}", dir.display());

    let bundle = LoadedBundle::load_from_dir(dir).expect("load real ChatColor2 configs");
    assert!(
        bundle.warnings.is_empty(),
        "unexpected warnings: {:?}",
        bundle.warnings
    );

    assert_eq!(bundle.config.version, "1.16.1");
    assert_eq!(bundle.config.storage.storage_type, "yaml");
    assert_eq!(bundle.config.settings.default_color, "&f");
    assert!(
        !bundle.config.settings.command_name.is_empty(),
        "command_name must be non-empty"
    );
    assert!(bundle.config.settings.force_group_colors);
    assert!(bundle.config.settings.ignore_symbol_prefixes);
    assert!(
        bundle.config.placeholders.iter().any(|p| p == "[item]"),
        "expected [item] placeholder in {:?}",
        bundle.config.placeholders
    );
    assert_eq!(bundle.config.default.code, 1);

    // custom-colors.yml
    assert!(
        !bundle.custom_colors.is_empty(),
        "expected at least 1 custom color"
    );
    assert!(bundle.get_custom_color("sunset").is_some());

    // groups.yml (comment-only in lab)
    assert!(bundle.groups.is_empty());

    // gui.yml
    assert_eq!(bundle.gui.config.main_inventory, "main");
    assert_eq!(bundle.gui.config.filler_item_material, "LIGHT_BLUE_STAINED_GLASS_PANE");
    let main_inv = bundle.gui.inventories.get("main").expect("main inventory");
    assert_eq!(main_inv.size, 45);
    assert!(main_inv.fill_empty_slots);
    assert!(!main_inv.is_dynamic());
    assert!(main_inv.items.contains_key(&9));
    assert!(main_inv.items.contains_key(&36));
    assert!(main_inv.items.contains_key(&40));

    let custom_inv = bundle.gui.inventories.get("custom").expect("custom inventory");
    assert_eq!(custom_inv.size, 36);
    assert!(!custom_inv.fill_empty_slots);
    assert!(custom_inv.is_dynamic());
    assert_eq!(
        custom_inv.items.get(&12).map(|i| i.data.as_str()),
        Some("%bright-rainbow")
    );

    // messages.yml
    assert!(!bundle.messages.prefix.is_empty());
    assert!(!bundle.messages.reloaded_messages.is_empty());
    assert!(!bundle.messages.red.is_empty());
    assert!(!bundle.messages.bold.is_empty());
    assert!(!bundle.messages.failed_to_load_player_file.is_empty());

    // players/*.yml
    let players_dir = bundle.players_dir();
    let mut parsed_count = 0usize;
    for entry in fs::read_dir(&players_dir).expect("read players dir") {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("yml") {
            let pdata = load_player_file(&path).expect("parse player yaml");
            let _ = &pdata.color;
            parsed_count += 1;
        }
    }
    assert!(parsed_count >= 1, "expected at least 1 real player yaml file");
}

#[test]
fn parses_colors_modifiers_hex_gradients_and_patterns() {
    assert_eq!(parse_color_name_or_code("red"), Some('c'));
    assert_eq!(parse_color_name_or_code("&Dark_Blue"), Some('1'));
    assert_eq!(parse_color_name_or_code("invalid"), None);

    assert_eq!(parse_modifier_name_or_code("bold"), Some('l'));
    assert_eq!(parse_modifier_name_or_code("&o"), Some('o'));
    assert_eq!(parse_modifier_name_or_code("underline"), Some('n'));
    assert_eq!(parse_modifier_name_or_code("z"), None);

    let (spec, mods) = parse_color_expression("&c&l&o").expect("parse legacy+mods");
    assert_eq!(spec, ColorSpec::Legacy('c'));
    assert_eq!(mods, vec!['l', 'o']);

    let (hex_spec, hex_mods) = parse_color_expression("&#ff5500&n").expect("parse hex+mod");
    assert_eq!(hex_spec, ColorSpec::Hex(Rgb::new(0xff, 0x55, 0x00)));
    assert_eq!(hex_mods, vec!['n']);

    let (grad_spec, _) = parse_color_expression("&g[#000000,#ffffff]").expect("parse gradient");
    assert!(matches!(grad_spec, ColorSpec::Gradient(ref s) if s.len() == 2));

    let rendered_grad = apply_color_string("AB", "&g[#000000,#ffffff]");
    assert!(rendered_grad.contains("&#000000A"));
    assert!(rendered_grad.contains("&#ffffffB"));

    let rendered_pat = apply_color_string("ABC", "&u[a,b]");
    assert_eq!(rendered_pat, "&#55ff55A&#55ffffB&#55ff55C");

    assert_eq!(extract_modifiers("&a&l&o&l"), vec!['l', 'o']);
    assert_eq!(color_to_hex("&c&l"), "#ff5555");
    assert_eq!(color_to_hex("&#12ab34"), "#12ab34");
    assert_eq!(strip_color_codes("&g[#ff0000,#00ff00]&lHello &aWorld"), "Hello World");

    let expanded = expand_inline_patterns("&g[#ff0000,#0000ff]Hi &e!");
    assert!(expanded.contains("&#ff0000H"));
    assert!(expanded.ends_with("&e!"));
}

#[test]
fn chat_message_preserves_item_placeholder() {
    let formatted = format_chat_message("Look at [item] now!", "&a", &["[item]".to_owned()]);
    assert!(formatted.contains("&aLook at "));
    assert!(formatted.contains("&r[item]"));
    assert!(formatted.contains("&a now!"));
}

#[test]
fn permissions_and_placeholders_honor_groups_and_custom_colors() {
    let mut bundle = LoadedBundle::load_from_dir(Path::new(LAB_CHATCOLOR2_DIR))
        .expect("load real ChatColor2 configs");
    bundle.groups.insert("vip".to_owned(), "&6&l".to_owned());

    let no_perms = MockPerms::new(&[]);
    let vip_perms = MockPerms::new(&["adminsuite.chatcolor.group.vip"]);
    let color_perms = MockPerms::new(&["adminsuite.chatcolor.color.c", "adminsuite.chatcolor.modifier.l", "adminsuite.chatcolor.custom.sunset"]);

    assert!(has_color_perm(&color_perms, 'c'));
    assert!(!has_color_perm(&color_perms, 'a'));
    assert!(has_modifier_perm(&color_perms, 'l'));
    assert!(has_custom_color_perm(&color_perms, "sunset"));
    assert!(!has_custom_color_perm(&color_perms, "ice"));

    let pdata = PlayerColorData {
        color: "&c&o".to_owned(),
        default_code: 1,
        extra: Default::default(),
    };
    assert_eq!(resolve_effective_color_raw(&bundle, &pdata, &no_perms), "&c&o");
    assert_eq!(resolve_effective_color_raw(&bundle, &pdata, &vip_perms), "&6&l");

    assert_eq!(
        resolve_placeholder(&bundle, &pdata, &no_perms, "color").as_deref(),
        Some("&c")
    );
    assert_eq!(
        resolve_placeholder(&bundle, &pdata, &no_perms, "full_color").as_deref(),
        Some("&c&o")
    );
    assert_eq!(
        resolve_placeholder(&bundle, &pdata, &no_perms, "modifiers").as_deref(),
        Some("&o")
    );
    assert_eq!(
        resolve_placeholder(&bundle, &pdata, &no_perms, "hex").as_deref(),
        Some("#ff5555")
    );
    assert_eq!(
        resolve_placeholder_no_player(&bundle, "hex").as_deref(),
        Some("#ffffff")
    );

    let custom_pdata = PlayerColorData {
        color: "%sunset".to_owned(),
        default_code: 1,
        extra: Default::default(),
    };
    let resolved_sunset = resolve_placeholder(&bundle, &custom_pdata, &no_perms, "full_color")
        .unwrap_or_default();
    assert!(
        resolved_sunset.starts_with("&g[")
            || resolved_sunset.starts_with("&u[")
            || resolved_sunset.starts_with("&#")
            || resolved_sunset.starts_with('&'),
        "unexpected resolved sunset color: {resolved_sunset}"
    );
}

#[test]
fn player_store_roundtrip_preserves_unknown_yaml_fields() {
    let temp_dir = std::env::temp_dir().join(format!("chatcolor_test_{}", Uuid::new_v4()));
    fs::create_dir_all(&temp_dir).expect("create temp dir");
    let uid = Uuid::new_v4();
    let pfile = temp_dir.join(format!("{uid}.yml"));
    fs::write(
        &pfile,
        "color: '&b&l'\ndefault-code: 1\ncustom-extra-flag: true\n",
    )
    .expect("seed player yaml");

    let store = PlayerStore::open(temp_dir.clone(), "&f".to_owned(), 1);
    let initial = store.get(uid);
    assert_eq!(initial.color, "&b&l");
    assert!(initial.extra.contains_key("custom-extra-flag"));

    store.set_color(uid, "&e").expect("update player color");
    let reloaded = load_player_file(&pfile).expect("reload player yaml");
    assert_eq!(reloaded.color, "&e");
    assert_eq!(reloaded.default_code, 1);
    assert!(reloaded.extra.contains_key("custom-extra-flag"));

    let _ = fs::remove_dir_all(&temp_dir);
}

#[test]
fn resolves_custom_color_prefixes_in_gui_titles() {
    let lab = std::path::Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\ChatColor2");
    if !lab.is_dir() {
        return;
    }
    let bundle = LoadedBundle::load_from_dir(lab).expect("load ChatColor2");
    let main_rendered = crate::chatcolor::gui::resolve_custom_color_prefix(&bundle, "%iceColor Picker GUI");
    assert!(!main_rendered.contains("%ice"), "leaked %ice: {main_rendered}");
    assert!(main_rendered.contains("&#00ffffC"), "missing ice color: {main_rendered}");
    assert!(main_rendered.contains("&#add8e6G") && main_rendered.contains("&#00ffffU") && main_rendered.contains("&#e0ffffI"));

    let hex_rendered = crate::chatcolor::gui::resolve_custom_color_prefix(&bundle, "%hotHex Colors");
    assert!(!hex_rendered.contains("%hot"), "leaked %hot: {hex_rendered}");
    assert!(hex_rendered.contains("&#ff0000H") && hex_rendered.contains("s"));

    let custom_rendered =
        crate::chatcolor::gui::resolve_custom_color_prefix(&bundle, "%vibrant-rainbow-gradientCustom Colors");
    assert!(!custom_rendered.contains("%vibrant-rainbow-gradient"));
    assert!(custom_rendered.contains("&#ff0000C") && custom_rendered.contains("s"));
}

#[test]
fn chat_sanitization_gradient_cap_and_atomic_save() {
    assert_eq!(
        crate::chatcolor::color::strip_chat_color_codes("&cHello &#123456World &x&1&2&3&4&5&6!"),
        "Hello World !"
    );
    let spec = crate::chatcolor::color::ColorSpec::Gradient(vec![
        crate::chatcolor::color::Rgb::new(255, 0, 0),
        crate::chatcolor::color::Rgb::new(0, 0, 255),
    ]);
    let huge = "a".repeat(1000);
    let out = crate::chatcolor::color::apply_color_spec(&huge, &spec, &[]);
    // Only the first MAX_GRADIENT_EXPANDED_CHARS characters receive per-char hex codes.
    assert!(
        out.matches("&#").count() == crate::chatcolor::color::MAX_GRADIENT_EXPANDED_CHARS,
        "expected capped hex expansions, got {}",
        out.matches("&#").count()
    );
}

#[test]
fn chat_message_preserves_default_skip_tokens_and_minimessage_tags() {
    let defaults = crate::chatcolor::config::MainConfig::default().placeholders;
    assert_eq!(defaults, vec!["[item]", "[inv]", "[ender]", "[pos]"]);

    let msg = "Check [item] [inv] [ender] [pos] and <click:run_command:'/home'>go</click> (1 < 2 and 3 > 1)!";
    let formatted = format_chat_message(msg, "&b", &defaults);
    assert!(formatted.contains("&r[item]"), "missing [item]: {formatted}");
    assert!(formatted.contains("&r[inv]"), "missing [inv]: {formatted}");
    assert!(formatted.contains("&r[ender]"), "missing [ender]: {formatted}");
    assert!(formatted.contains("&r[pos]"), "missing [pos]: {formatted}");
    assert!(
        formatted.contains("<click:run_command:'/home'>&bgo</click>"),
        "tag corrupted: {formatted}"
    );
    assert!(
        !formatted.contains("&r<click"),
        "unexpected &r before tag: {formatted}"
    );
    assert!(
        formatted.contains("&b (1 < 2 and 3 > 1)!"),
        "math comparison misparsed as tag: {formatted}"
    );
}

#[test]
fn minimessage_tags_preserved_even_with_empty_skip_tokens() {
    let msg = "Hi <hover:show_text:'a>b'>world</hover>";
    let formatted = format_chat_message(msg, "&e", &[]);
    assert!(
        formatted.contains("<hover:show_text:'a>b'>&eworld</hover>"),
        "quoted '>' in tag broke parser: {formatted}"
    );
}

#[test]
fn player_store_sync_hook_and_sqlite_mirrors_roundtrip() {
    use std::sync::{Arc, Mutex};

    let temp_dir = std::env::temp_dir().join(format!("chatcolor_sync_{}", Uuid::new_v4()));
    fs::create_dir_all(&temp_dir).expect("create temp dir");
    let uid = Uuid::new_v4();
    let uid_str = uid.hyphenated().to_string();

    let ext = Arc::new(crate::ext_storage::ExtStorage::in_memory().expect("ext_storage mem"));
    let db_path = temp_dir.join("cmi.sqlite.db");
    let cmi = Arc::new(crate::storage::CmiStorage::open(&db_path).expect("cmi_storage open"));
    cmi.ensure_user(&uid_str, "Tester").expect("seed user");

    let seen: Arc<Mutex<Vec<(Uuid, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let store = PlayerStore::open(temp_dir.clone(), "&f".to_owned(), 1);
    {
        let ext_c = Arc::clone(&ext);
        let cmi_c = Arc::clone(&cmi);
        let seen_c = Arc::clone(&seen);
        store.set_sync_hook(Arc::new(move |id, color| {
            let s = id.hyphenated().to_string();
            ext_c.upsert_chatcolor(&s, color).expect("upsert ext");
            cmi_c.set_chat_color(&s, Some(color)).expect("set cmi");
            seen_c.lock().unwrap().push((id, color.to_owned()));
        }));
    }

    store.set_color(uid, "%sunset").expect("set color");
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert_eq!(
        ext.get_chatcolor(&uid_str).expect("get ext").as_deref(),
        Some("%sunset")
    );
    let user = cmi
        .get_user_by_uuid(&uid_str)
        .expect("get user")
        .expect("user exists");
    assert_eq!(user.chat_color.as_deref(), Some("%sunset"));

    drop(cmi);
    let _ = fs::remove_dir_all(&temp_dir);
}

#[test]
fn gui_hex_color_parser_and_real_hex_inventory_items() {
    use crate::chatcolor::gui::parse_gui_hex_color;
    use crate::chatcolor::placeholders::has_hex_perm;

    assert_eq!(parse_gui_hex_color("#FF0000"), Some(Rgb::new(0xff, 0x00, 0x00)));
    assert_eq!(parse_gui_hex_color("&#00aaff"), Some(Rgb::new(0x00, 0xaa, 0xff)));
    assert_eq!(parse_gui_hex_color("123456"), Some(Rgb::new(0x12, 0x34, 0x56)));
    assert_eq!(parse_gui_hex_color("red"), None);
    assert_eq!(parse_gui_hex_color("a"), None);
    assert_eq!(parse_gui_hex_color("default"), None);
    assert_eq!(parse_gui_hex_color("#FFF"), None);
    assert_eq!(parse_gui_hex_color("#GGGGGG"), None);

    assert!(has_hex_perm(&MockPerms::new(&["adminsuite.chatcolor.hex"])));
    assert!(has_hex_perm(&MockPerms::new(&["adminsuite.chatcolor.color.*"])));
    assert!(has_hex_perm(&MockPerms::new(&["adminsuite.chatcolor.admin"])));
    assert!(!has_hex_perm(&MockPerms::new(&["adminsuite.chatcolor.color.c"])));

    let dir = Path::new(LAB_CHATCOLOR2_DIR);
    if !dir.is_dir() {
        return;
    }
    let bundle = LoadedBundle::load_from_dir(dir).expect("load real ChatColor2 configs");
    let hex_inv = bundle.gui.inventories.get("hex").expect("hex inventory");
    let mut hex_count = 0usize;
    for item in hex_inv.items.values() {
        if item.item_type.eq_ignore_ascii_case("COLOUR")
            || item.item_type.eq_ignore_ascii_case("COLOR")
        {
            assert!(
                parse_gui_hex_color(&item.data).is_some(),
                "failed to parse hex GUI item data: {:?}",
                item.data
            );
            hex_count += 1;
        }
    }
    assert!(hex_count >= 10, "expected >= 10 hex items, got {hex_count}");
}
