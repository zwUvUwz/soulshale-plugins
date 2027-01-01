//! Unit tests for the merged `tablistpro::nametag` module (migrated from `nametagdisplay`).

use std::ffi::c_void;
use std::mem::offset_of;
use std::path::PathBuf;
use std::ptr;
use std::sync::Arc;

use abi_support::service::{ServiceTable as _, validate_table_header};
use soulshale_abi::{Bool, Uuid, Vec3, status};
use soulshale_plugin::Text;

use super::commands;
use super::config::{
    Billboard, DistanceRefreshCullingConfig, GlowKind, NameTagSettings, TextAlignment, TextFormat,
    ThroughWallMode, VisibilityConfig,
};
use super::manager::{
    DisplayPacketState, NameTagManager, PERM_SHOW_NAMETAGS, PERM_SHOW_OWN_NAMETAG,
    build_desired_packet_states, build_display_data_packet, set_passengers_packet,
};
use super::render::{
    PlayerPlaceholderContext, RenderedGroup, evaluate_condition, render_display_group,
    render_formatted_line, resolve_template,
};
use super::service::{
    NAMETAGDISPLAY_SERVICE_V1, NameTagDisplayServiceV1, SERVICE_NAMETAGDISPLAY_V1, bind_manager,
    bind_on_reload, resolve_placeholder,
};
use super::visibility::{
    ViewerVisibility, ViewerVisibilityInput, can_see_own_nametag, compute_effective_opacity,
    compute_refresh_interval, compute_text_display_flags, evaluate_viewer_visibility,
    is_viewer_looking_at, select_nametag_profile,
};

#[test]
fn nametag_constants_and_permissions_match_legacy() {
    assert_eq!(commands::COMMAND_ALIASES, &["ntd", "nametagdisplay", "nametag"]);
    assert_eq!(PERM_SHOW_NAMETAGS, "tablistpro.nametags.shownametags");
    assert_eq!(PERM_SHOW_OWN_NAMETAG, "tablistpro.nametags.showownnametag");
    assert_eq!(commands::PERM_RELOAD, "tablistpro.nametags.reload");
    assert_eq!(commands::PERM_DEBUG, "tablistpro.nametags.debug");
    assert_eq!(commands::PERM_HIDE, "tablistpro.nametags.hide");
    assert_eq!(commands::PERM_SHOW, "tablistpro.nametags.show");
    assert_eq!(commands::PERM_REFRESH, "tablistpro.nametags.refresh");
}

#[test]
fn parse_real_test_server_unlimitednametags_settings_yml_readonly() {
    let path = PathBuf::from(r"d:\MC\MC_Soulshale_Test\run\plugins\UnlimitedNameTags\settings.yml");
    if !path.is_file() {
        return;
    }
    let cfg = NameTagSettings::from_file(&path).expect("parse real test settings.yml");
    assert_eq!(cfg.config_version, 7);
    assert!(!cfg.name_tags.is_empty());
    assert!(cfg.behavior.disable_default_nametag);
    assert!(cfg.behavior.remove_empty_lines);
    assert_eq!(cfg.visibility.sneak_opacity, 70);
    assert_eq!(cfg.glow_animations.len(), 3);
    assert_eq!(cfg.glow_animations["rainbow"].kind, GlowKind::Rainbow);
    assert_eq!(cfg.glow_animations["gradient"].kind, GlowKind::Gradient);
    assert_eq!(
        cfg.glow_animations["gold_pulse"].custom_id.as_deref(),
        Some("default_gold_pulse")
    );
    let cull = &cfg.performance.distance_refresh_culling;
    assert!(cull.enabled);
    assert!((cull.near_distance - 24.0).abs() < 1e-6);
    assert!((cull.max_distance - 96.0).abs() < 1e-6);
    assert_eq!(cull.max_interval, 100);
    assert!((cull.curve - 2.0).abs() < 1e-6);
}

#[test]
fn parse_real_production_settings_yml_readonly_and_render_health_bar() {
    let path = PathBuf::from(r"d:\MC\MC Toka_BEOS\plugins\UnlimitedNameTags\settings.yml");
    if !path.is_file() {
        return;
    }
    let cfg = NameTagSettings::from_file(&path).expect("parse production settings.yml");
    assert_eq!(cfg.config_version, 7);
    assert_eq!(cfg.behavior.default_billboard, Billboard::Vertical);
    assert_eq!(cfg.behavior.format, TextFormat::Universal);
    assert!(cfg.visibility.show_while_looking);
    assert_eq!(cfg.name_tags[0].display_groups.len(), 12);

    let ph_ctx = PlayerPlaceholderContext {
        name: "TokaPlayer".to_owned(),
        world_name: "world".to_owned(),
        health: 18.0,
        max_health: 20.0,
        ping: 25,
        game_mode: "SURVIVAL".to_owned(),
        sneaking: false,
        prefix: "&6[VIP]".to_owned(),
        suffix: String::new(),
    };

    let mut active_previews = Vec::new();
    for g in &cfg.name_tags[0].display_groups {
        if let Some(rg) = render_display_group(g, &cfg, &ph_ctx, 1, |raw| {
            if raw == "%alonsotags_tag%" {
                Some(String::new())
            } else {
                None
            }
        }) {
            active_previews.push((rg.plain_preview, rg.text));
        }
    }
    assert_eq!(active_previews.len(), 2);
    assert_eq!(active_previews[0].0, "TokaPlayer");
    assert!(active_previews[1].0.contains("90%"));
    assert!(active_previews[1].0.contains('❤'));
    assert!(
        active_previews[1].1.as_str().contains("#3FFF40")
            || active_previews[1].1.as_str().contains("#3fff40")
    );
}

#[test]
fn parse_legacy_schema_v1_v2_and_disabled_worlds_and_refresh_millis() {
    let yaml = r##"
configVersion: 1
refreshMillis: 750
disabledWorlds:
  - lobby_nether
  - minecraft:the_end
nameTags:
  vip:
    permission: nametag.vip
    priority: 100
    lines:
      - "&e[VIP] %player_name%"
      - "{#ff0000>}Star{#0000ff<}"
    background:
      type: COLOR
      color: "#112233"
      opacity: 180
    shadowed: true
    seeThrough: true
    scale: [1.5, 1.5, 1.5]
    translation: [0.0, 0.15, 0.0]
    viewRange: 0.75
  default:
    permission: nametag.default
    priority: 10
    displayGroups:
      - lines:
          - "%player_name%"
"##;
    let cfg = NameTagSettings::from_yaml_str(yaml).expect("parse v1/v2 hybrid");
    assert_eq!(cfg.config_version, 1);
    assert_eq!(cfg.behavior.task_interval, 15);
    assert!(cfg.behavior.is_world_disabled("LOBBY_NETHER", "minecraft:overworld"));
    assert!(cfg.behavior.is_world_disabled("world_the_end", "minecraft:the_end"));
    assert!(!cfg.behavior.is_world_disabled("world", "minecraft:overworld"));

    let vip = &cfg.name_tags[0];
    assert_eq!(vip.id, "vip");
    let g = &vip.display_groups[0];
    assert_eq!(g.lines.len(), 2);
    assert!(g.background.enabled);
    assert_eq!(g.background.color, (0x11, 0x22, 0x33));
    assert_eq!(g.background.opacity, 180);
    assert_eq!(g.background.to_argb(), 0xB411_2233u32.cast_signed());
    assert_eq!(g.scale, [1.5, 1.5, 1.5]);
    assert_eq!(g.translation, [0.0, 0.15, 0.0]);
    assert_eq!(g.view_range, Some(0.75));
}

#[test]
fn group_permission_selection_respects_order_and_explicit_priority() {
    let yaml = r#"
configVersion: 7
nameTags:
  owner:
    permission: nametag.owner
    priority: 50
    displayGroups:
      - lines: [{ text: "Owner" }]
  admin:
    permission: nametag.admin
    priority: 100
    displayGroups:
      - lines: [{ text: "Admin" }]
  default:
    permission: nametag.default
    priority: 1
    displayGroups:
      - lines: [{ text: "Default" }]
"#;
    let cfg = NameTagSettings::from_yaml_str(yaml).expect("parse priority yaml");
    assert_eq!(cfg.name_tags[0].id, "admin");
    assert_eq!(
        select_nametag_profile(&cfg, |p| p == "nametag.admin" || p == "nametag.owner")
            .unwrap()
            .id,
        "admin"
    );
    assert_eq!(
        select_nametag_profile(&cfg, |p| p == "nametag.owner")
            .unwrap()
            .id,
        "owner"
    );
    assert_eq!(
        select_nametag_profile(&cfg, |_| false).unwrap().id,
        "default"
    );
}

#[test]
fn placeholder_replacement_conditions_and_color_gradient_formatting() {
    let yaml = r#"
configVersion: 7
nameTags:
  default:
    displayGroups:
      - lines:
          - text: "%luckperms_prefix% %player_name%%advancedvanish_is_vanished%"
            glow:
              type: reference
              id: gold_pulse
glowAnimations:
  gold_pulse:
    type: custom
    enabled: true
    speed: 1.0
    id: default_gold_pulse
behavior:
  format: UNIVERSAL
placeholdersReplacements:
  '%advancedvanish_is_vanished%':
    - placeholder: Yes
      replacement: ' &7[V]&r'
    - placeholder: No
      replacement: ''
"#;
    let cfg = NameTagSettings::from_yaml_str(yaml).expect("parse yaml");
    let ph_ctx = PlayerPlaceholderContext {
        name: "Alice".to_owned(),
        prefix: "&6[Mod]".to_owned(),
        health: 14.0,
        max_health: 20.0,
        ..PlayerPlaceholderContext::default()
    };

    let resolved = resolve_template(
        "%luckperms_prefix% %player_name%%advancedvanish_is_vanished%",
        &ph_ctx,
        &cfg.placeholder_replacements,
        |s| (s == "%advancedvanish_is_vanished%").then(|| "Yes".to_owned()),
    );
    assert_eq!(resolved, "&6[Mod] Alice &7[V]&r");
    assert!(evaluate_condition("14 >= 10 && 14 < 19"));
    assert!(!evaluate_condition("14 >= 19"));
    assert!(evaluate_condition("!(14 < 5) && (14 == 14 || 1 == 2)"));
    assert!(evaluate_condition("SURVIVAL == survival"));

    let grad = render_formatted_line("{#ff0000>}Fire{#0000ff<}", TextFormat::Universal);
    assert!(grad.is_json());
    assert!(grad.as_str().contains("#FF0000") || grad.as_str().contains("#ff0000"));
    assert!(grad.as_str().contains("#0000FF") || grad.as_str().contains("#0000ff"));

    let legacy = render_formatted_line("&cRed &#12abefHex", TextFormat::Legacy);
    assert!(legacy.is_json());
    assert!(legacy.as_str().contains("red"));
    assert!(legacy.as_str().contains("#12abef") || legacy.as_str().contains("#12ABEF"));

    let rg = render_display_group(&cfg.name_tags[0].display_groups[0], &cfg, &ph_ctx, 5, |s| {
        (s == "%advancedvanish_is_vanished%").then(|| "No".to_owned())
    })
    .expect("group rendered");
    assert!(rg.text.is_json());
    assert!(rg.plain_preview.contains("Alice"));
}

#[test]
fn distance_culling_sneak_opacity_through_wall_and_visibility_math() {
    let culling = DistanceRefreshCullingConfig {
        enabled: true,
        near_distance: 24.0,
        max_distance: 96.0,
        max_interval: 100,
        curve: 2.0,
    };
    assert_eq!(compute_refresh_interval(Some(10.0), 20, &culling), 20);
    assert_eq!(compute_refresh_interval(Some(24.0), 20, &culling), 20);
    assert_eq!(compute_refresh_interval(Some(60.0), 20, &culling), 40);
    assert_eq!(compute_refresh_interval(Some(96.0), 20, &culling), 100);
    assert_eq!(compute_refresh_interval(None, 20, &culling), 100);
    assert_eq!(
        compute_refresh_interval(
            Some(200.0),
            20,
            &DistanceRefreshCullingConfig {
                enabled: false,
                ..culling
            }
        ),
        20
    );

    assert_eq!(compute_effective_opacity(-1, false, 70, false, 55), 255);
    assert_eq!(compute_effective_opacity(-1, true, 70, false, 55), 70);
    assert_eq!(compute_effective_opacity(-1, false, 70, true, 55), 55);
    assert_eq!(compute_effective_opacity(-1, true, 70, true, 55), 55);

    assert_eq!(
        compute_text_display_flags(
            true,
            true,
            false,
            TextAlignment::Center,
            false,
            ThroughWallMode::SeeThrough
        ),
        0x03
    );
    assert_eq!(
        compute_text_display_flags(
            true,
            true,
            false,
            TextAlignment::Center,
            true,
            ThroughWallMode::SeeThrough
        ),
        0x01
    );
    assert_eq!(
        compute_text_display_flags(
            true,
            true,
            true,
            TextAlignment::Left,
            false,
            ThroughWallMode::Hide
        ),
        0x01 | 0x04 | 0x08
    );

    let origin = Vec3 {
        x: 0.0,
        y: 1.62,
        z: 0.0,
    };
    assert!(is_viewer_looking_at(
        origin,
        0.0,
        0.0,
        Vec3 {
            x: 0.0,
            y: 0.62,
            z: 10.0
        },
        48.0
    ));
    assert!(!is_viewer_looking_at(
        origin,
        0.0,
        0.0,
        Vec3 {
            x: 15.0,
            y: 0.62,
            z: 10.0
        },
        48.0
    ));

    let vis_cfg = VisibilityConfig {
        show_own_nametag: false,
        allow_per_player_show_own_when_global_disabled: true,
        through_wall_mode: ThroughWallMode::Obscured,
        ..VisibilityConfig::default()
    };
    assert!(!can_see_own_nametag(&vis_cfg, true, None));
    assert!(can_see_own_nametag(&vis_cfg, true, Some(true)));
    assert!(!can_see_own_nametag(&vis_cfg, false, Some(true)));

    let base_input = ViewerVisibilityInput {
        is_self: false,
        owner_hidden_by_api: false,
        owner_hidden_by_cmd: false,
        owner_hidden_by_default: false,
        owner_in_disabled_world: false,
        owner_spectator: false,
        owner_dead: false,
        owner_invisible: false,
        viewer_has_show_perm: true,
        viewer_has_own_perm: false,
        owner_show_own_override: None,
        within_view_distance: true,
        looking_at_owner: true,
        line_of_sight_blocked: true,
        owner_disguised: false,
        viewer_has_disguise_seethrough: false,
    };
    assert_eq!(
        evaluate_viewer_visibility(&vis_cfg, base_input),
        ViewerVisibility::Obscured
    );
    assert_eq!(
        evaluate_viewer_visibility(
            &vis_cfg,
            ViewerVisibilityInput {
                owner_hidden_by_api: true,
                ..base_input
            }
        ),
        ViewerVisibility::Hidden
    );
    // Disguised owner: hidden for regular viewer, visible for seethrough viewer, or visible if disabled.
    assert_eq!(
        evaluate_viewer_visibility(
            &vis_cfg,
            ViewerVisibilityInput {
                owner_disguised: true,
                ..base_input
            }
        ),
        ViewerVisibility::Hidden
    );
    assert_eq!(
        evaluate_viewer_visibility(
            &vis_cfg,
            ViewerVisibilityInput {
                owner_disguised: true,
                viewer_has_disguise_seethrough: true,
                ..base_input
            }
        ),
        ViewerVisibility::Obscured
    );
    let show_disguised_cfg = VisibilityConfig {
        hide_when_disguised: false,
        ..vis_cfg.clone()
    };
    assert_eq!(
        evaluate_viewer_visibility(
            &show_disguised_cfg,
            ViewerVisibilityInput {
                owner_disguised: true,
                ..base_input
            }
        ),
        ViewerVisibility::Obscured
    );
}

#[test]
fn nametagdisplay_v1_ffi_service_reload_hook_and_packet_builders() {
    assert_eq!(offset_of!(NameTagDisplayServiceV1, header), 0);
    assert_eq!(NameTagDisplayServiceV1::NAME, SERVICE_NAMETAGDISPLAY_V1);
    assert_eq!(NameTagDisplayServiceV1::VERSION, 1);

    let mgr = Arc::new(NameTagManager::with_settings(
        PathBuf::new(),
        NameTagSettings::default(),
    ));
    let reload_called = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let rc_clone = Arc::clone(&reload_called);
    bind_manager(Some(Arc::clone(&mgr)));
    bind_on_reload(Some(Arc::new(move |_| {
        rc_clone.store(true, std::sync::atomic::Ordering::Relaxed);
    })));

    let ptr = (&raw const NAMETAGDISPLAY_SERVICE_V1).cast::<c_void>();
    // SAFETY: `NAMETAGDISPLAY_SERVICE_V1` is a valid `'static` `#[repr(C)]` service table.
    let svc = unsafe { validate_table_header::<NameTagDisplayServiceV1>(ptr, 1, 1) }
        .expect("valid nametagdisplay.v1 table");

    let player = Uuid::from_u128(0x1111_2222_3333_4444_5555_6666_7777_8888);
    assert_eq!(
        (svc.is_hidden)(player, ptr::null_mut()),
        status::INVALID_ARGUMENT
    );

    let mut hidden_out: Bool = 1;
    assert_eq!((svc.is_hidden)(player, &raw mut hidden_out), status::OK);
    assert_eq!(hidden_out, 0);

    assert_eq!((svc.set_hidden)(player, 1), status::OK);
    assert_eq!((svc.is_hidden)(player, &raw mut hidden_out), status::OK);
    assert_eq!(hidden_out, 1);
    assert_eq!(
        resolve_placeholder(&mgr, Some(player), "hidden").as_deref(),
        Some("true")
    );

    assert_eq!((svc.set_hidden)(player, 0), status::OK);
    assert_eq!((svc.refresh_player)(player), status::OK);
    assert_eq!((svc.refresh_all)(), status::OK);
    assert_eq!((svc.set_show_own)(player, 1), status::OK);
    assert_eq!(
        resolve_placeholder(&mgr, Some(player), "show_own").as_deref(),
        Some("true")
    );
    assert_eq!((svc.reload)(), status::OK);
    assert!(reload_called.load(std::sync::atomic::Ordering::Relaxed));

    let mut cfg = NameTagSettings::default();
    cfg.behavior.compact_display_group_stack = true;
    cfg.behavior.y_offset = 0.3;
    let rendered = vec![(
        0usize,
        RenderedGroup {
            text: Text::json(r#"{"text":"Test"}"#),
            line_count: 2,
            plain_preview: "Test".to_owned(),
        },
    )];
    let states = build_desired_packet_states(&cfg.name_tags[0], &rendered, &cfg, true, false);
    assert_eq!(states.len(), 1);
    assert_eq!(states[0].opacity, 70);
    assert!((states[0].translation[1] - 0.3).abs() < 1e-5);

    let data_pkt = build_display_data_packet(1_900_000_001, &states[0]).expect("entity_data");
    assert_eq!(data_pkt.name(), "minecraft:set_entity_data");
    let pass_pkt = set_passengers_packet(42, &[1_900_000_001, 1_900_000_002]);
    assert_eq!(pass_pkt.name(), "minecraft:set_passengers");
    let _ = DisplayPacketState { ..states[0].clone() };

    bind_on_reload(None);
    bind_manager(None);
}

#[test]
fn parses_chat_bubbles_and_display_group_background_image() {
    let yaml = r#"
configVersion: 7
chatBubbles:
  enabled: true
  background: dark_pill
  yOffset: 1.4
  stayTicks: 90
  ticksPerChar: 3
  maxStayTicks: 240
  maxChars: 80
  maxDistance: 40.0
nameTags:
  default:
    displayGroups:
      - backgroundImage: dark_pill
        lines:
          - text: "%player_name%"
"#;
    let cfg = NameTagSettings::from_yaml_str(yaml).expect("parse bubbles + bg yaml");
    assert!(cfg.chat_bubbles.enabled);
    assert_eq!(cfg.chat_bubbles.background, "dark_pill");
    assert!((cfg.chat_bubbles.y_offset - 1.4).abs() < 1e-4);
    assert_eq!(cfg.chat_bubbles.stay_ticks, 90);
    assert_eq!(cfg.chat_bubbles.ticks_per_char, 3);
    assert_eq!(cfg.chat_bubbles.max_stay_ticks, 240);
    assert_eq!(cfg.chat_bubbles.max_chars, 80);
    assert!((cfg.chat_bubbles.max_distance - 40.0).abs() < 1e-4);
    assert_eq!(
        cfg.name_tags[0].display_groups[0].background_image.as_deref(),
        Some("dark_pill")
    );
}
