//! `nametagdisplay` — 1:1 production native Rust replacement for `UnlimitedNameTags 2.0.1`.
//!
//! Removes the hard dependency on `packetevents` by rendering multi-line `minecraft:text_display`
//! nametags natively via Soulshale's play packet encoder, passenger mounting, entity tracking
//! events, line-of-sight raytracing, and scoreboard team nameplate hiding.
//!
//! Features:
//! - Direct reader for `../UnlimitedNameTags/settings.yml` (fallback `data_dir()/settings.yml`)
//!   supporting schema v1..v7 (`nameTags`, `displayGroups`, `lines`, `background`, `shadowed`,
//!   `seeThrough`, `throughWallMode`, `glowAnimations`, `billboard`, `scale`, `translation`,
//!   `viewDistance`/`viewRange`, `distanceRefreshCulling`, `showCurrentNameTag`/`showOwnNameTag`,
//!   `sneakOpacity`, `disabledWorlds`, `placeholdersReplacements`, `when` conditions)
//! - Multi-line `minecraft:text_display` nametag manager riding players with delta packet updates,
//!   scoreboard team `nametag_visibility = never`, placeholder resolution (`soulshale.services` +
//!   built-in & `%math_...%` fallback), and `corelib-api` + MiniMessage color/gradient rendering
//! - `/unt` (`/unlimitednametags`, `/nametag`) commands & exact `unt.*` permissions
//! - `nametagdisplay.v1` C-ABI service exported via `abi_support::service::provide`

pub mod commands;
pub mod config;
pub mod manager;
pub mod render;
pub mod service;
pub mod visibility;

use std::path::PathBuf;
use std::sync::Arc;

use soulshale_plugin::prelude::*;

use crate::manager::NameTagManager;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "nametagdisplay";

/// Main concurrent plugin state for `nametagdisplay`.
#[derive(Debug)]
pub struct NameTagDisplay {
    pub(crate) manager: Arc<NameTagManager>,
}

impl ConcurrentPlugin for NameTagDisplay {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir = soulshale_plugin::data_dir()
            .unwrap_or_else(|_| PathBuf::from("plugins/nametagdisplay"));
        let manager = Arc::new(NameTagManager::new(data_dir));
        let cfg = manager.settings();

        commands::register_permissions(load, &cfg)?;
        for alias in commands::COMMAND_ALIASES {
            load.command(commands::build_tree(alias))?;
        }

        service::register_all(Arc::clone(&manager));

        load.on::<event::PlayerJoin>().handle(|this, ctx, e| {
            this.manager
                .on_player_join(ctx, e.player(), e.name(), e.world());
            Ok(())
        })?;

        load.on::<event::PlayerLeave>().handle(|this, _ctx, e| {
            this.manager.on_player_leave(e.player());
            Ok(())
        })?;

        load.on::<event::PlayerToggleSneak>()
            .handle(|this, _ctx, e| {
                this.manager.on_toggle_sneak(e.player(), e.on());
                Ok(())
            })?;

        load.on::<event::PlayerDeath>().handle(|this, _ctx, e| {
            this.manager.on_player_death(e.player());
            Ok(())
        })?;

        load.on::<event::PlayerRespawn>().handle(|this, ctx, e| {
            this.manager
                .on_player_world_or_respawn(ctx, e.player(), e.to().world);
            Ok(())
        })?;

        load.on::<event::PlayerChangeWorld>()
            .handle(|this, ctx, e| {
                this.manager
                    .on_player_world_or_respawn(ctx, e.player(), e.to().world);
                Ok(())
            })?;

        load.on::<event::PlayerGameModeChange>()
            .priority(Priority::MONITOR)
            .ignore_cancelled()
            .handle(|this, _ctx, e| {
                this.manager.on_gamemode_change(e.player());
                Ok(())
            })?;

        load.on::<event::PlayerTrackEntity>()
            .priority(Priority::MONITOR)
            .ignore_cancelled()
            .handle(|this, _ctx, e| {
                this.manager
                    .on_track_entity(e.player(), e.entity(), e.network_id());
                Ok(())
            })?;

        load.on::<event::PlayerUntrackEntity>()
            .priority(Priority::MONITOR)
            .handle(|this, _ctx, e| {
                this.manager.on_untrack_entity(e.player(), e.entity());
                Ok(())
            })?;

        Ok(Self { manager })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        abi_support::perms::register_perm_meta("unt.shownametags", "Hiển thị nametag trên đầu người chơi khác", "See nametags above other players", "/ntd", 1);
        abi_support::perms::register_perm_meta("unt.showownnametag", "Hiển thị nametag trên đầu chính mình", "See your own nametag", "/ntd", 2);
        abi_support::perms::register_perm_meta("unt.reload", "Tải lại cấu hình NameTagDisplay", "Reload NameTagDisplay configuration", "/ntd", 2);
        abi_support::perms::register_perm_meta("unt.debug", "Xem thông tin gỡ lỗi NameTagDisplay", "View NameTagDisplay debug information", "/ntd", 2);
        abi_support::perms::register_perm_meta("unt.hide", "Ẩn nametag của người chơi", "Hide player nametags", "/ntd", 2);
        abi_support::perms::register_perm_meta("unt.show", "Hiện lại nametag của người chơi", "Show player nametags", "/ntd", 2);
        abi_support::perms::register_perm_meta("unt.refresh", "Làm mới toàn bộ nametag đang hiển thị", "Refresh all active nametags", "/ntd", 2);
        let cfg = self.manager.settings();
        for warn in &cfg.warnings {
            soulshale_plugin::warn!("{PLUGIN_ID}: {warn}");
        }
        self.manager.bootstrap_online_players();
        self.manager.start_scheduler()?;
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (schema=v{}, profiles={}, glows={}, format={}, billboard={}, throughWall={}, source={})",
            env!("CARGO_PKG_VERSION"),
            cfg.config_version,
            cfg.name_tags.len(),
            cfg.glow_animations.len(),
            cfg.behavior.format.as_str(),
            cfg.behavior.default_billboard.as_str(),
            cfg.visibility.through_wall_mode.as_str(),
            cfg.source_path
                .as_ref()
                .map_or_else(|| "defaults".to_owned(), |p| p.display().to_string()),
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        service::withdraw_all();
        self.manager.shutdown();
        soulshale_plugin::info!("{PLUGIN_ID} disabled cleanly");
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent NameTagDisplay);

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::c_void;
    use std::mem::offset_of;
    use std::ptr;

    use abi_support::service::{ServiceTable as _, validate_table_header};
    use soulshale_abi::{Bool, Uuid, Vec3, status};

    use crate::config::{
        Billboard, DistanceRefreshCullingConfig, GlowKind, NameTagSettings, TextAlignment,
        TextFormat, ThroughWallMode, VisibilityConfig,
    };
    use crate::manager::{
        DisplayPacketState, NameTagManager, build_desired_packet_states,
        build_display_data_packet, set_passengers_packet,
    };
    use crate::render::{
        PlayerPlaceholderContext, evaluate_condition, render_display_group, render_formatted_line,
        resolve_template,
    };
    use crate::service::{
        NAMETAGDISPLAY_SERVICE_V1, NameTagDisplayServiceV1, SERVICE_NAMETAGDISPLAY_V1,
        bind_manager, resolve_placeholder,
    };
    use crate::visibility::{
        ViewerVisibility, ViewerVisibilityInput, can_see_own_nametag, compute_effective_opacity,
        compute_refresh_interval, compute_text_display_flags, evaluate_viewer_visibility,
        is_viewer_looking_at, select_nametag_profile,
    };

    #[test]
    fn plugin_id_and_command_constants_match() {
        assert_eq!(PLUGIN_ID, "nametagdisplay");
        assert_eq!(commands::COMMAND_ALIASES, &["ntd", "nametagdisplay", "nametag"]);
        assert_eq!(manager::PERM_SHOW_NAMETAGS, "unt.shownametags");
        assert_eq!(manager::PERM_SHOW_OWN_NAMETAG, "unt.showownnametag");
        assert_eq!(commands::PERM_RELOAD, "unt.reload");
        assert_eq!(commands::PERM_DEBUG, "unt.debug");
        assert_eq!(commands::PERM_HIDE, "unt.hide");
        assert_eq!(commands::PERM_SHOW, "unt.show");
        assert_eq!(commands::PERM_REFRESH, "unt.refresh");
    }

    #[test]
    fn parse_real_test_server_unlimitednametags_settings_yml_readonly() {
        let path = PathBuf::from(
            r"test_fixtures/plugins/UnlimitedNameTags\settings.yml",
        );
        assert!(
            path.is_file(),
            "expected real UnlimitedNameTags/settings.yml at {}",
            path.display()
        );
        let cfg = NameTagSettings::from_file(&path).expect("parse real test settings.yml");
        assert_eq!(cfg.config_version, 7);
        assert_eq!(cfg.name_tags.len(), 2);
        // Declaration order preserved: staffer before default
        assert_eq!(cfg.name_tags[0].id, "staffer");
        assert_eq!(cfg.name_tags[0].permission.as_deref(), Some("nametag.staffer"));
        assert_eq!(cfg.name_tags[0].display_groups.len(), 1);
        let staffer_bg = cfg.name_tags[0].display_groups[0].background;
        assert!(!staffer_bg.enabled);
        assert_eq!(staffer_bg.color, (255, 0, 0));
        assert_eq!(staffer_bg.opacity, 255);
        assert!(staffer_bg.shadowed);
        assert!(!staffer_bg.see_through);
        assert_eq!(staffer_bg.to_argb(), 0);

        assert_eq!(cfg.name_tags[1].id, "default");
        assert_eq!(cfg.name_tags[1].display_groups.len(), 2);
        assert_eq!(
            cfg.name_tags[1].display_groups[0].when.as_deref(),
            Some("%player_health% > 10")
        );
        assert_eq!(cfg.name_tags[1].display_groups[1].background.color, (255, 255, 255));

        // Glow animations
        assert_eq!(cfg.glow_animations.len(), 3);
        assert_eq!(cfg.glow_animations["rainbow"].kind, GlowKind::Rainbow);
        assert_eq!(cfg.glow_animations["gradient"].kind, GlowKind::Gradient);
        assert_eq!(cfg.glow_animations["gradient"].colors.len(), 3);
        assert_eq!(cfg.glow_animations["gradient"].refresh_interval, 10);
        assert_eq!(
            cfg.glow_animations["gold_pulse"].custom_id.as_deref(),
            Some("default_gold_pulse")
        );

        // Behavior, visibility & performance
        assert_eq!(cfg.behavior.task_interval, 20);
        assert_eq!(cfg.behavior.display_animation_interval, 1);
        assert!((cfg.behavior.y_offset - 0.3).abs() < 0.001);
        assert!((cfg.behavior.view_distance - 60.0).abs() < 0.001);
        assert!((cfg.behavior.effective_view_range() - 0.375).abs() < 0.001);
        assert_eq!(cfg.behavior.default_billboard, Billboard::Center);
        assert_eq!(cfg.behavior.format, TextFormat::MiniMessage);
        assert!(cfg.behavior.disable_default_nametag);
        assert!(cfg.behavior.remove_empty_lines);

        assert_eq!(cfg.visibility.sneak_opacity, 70);
        assert!(!cfg.visibility.show_while_looking);
        assert!(!cfg.visibility.show_own_nametag);
        assert_eq!(cfg.visibility.through_wall_mode, ThroughWallMode::SeeThrough);
        assert_eq!(cfg.visibility.through_wall_settings.opacity, 55);
        assert_eq!(cfg.visibility.through_wall_settings.check_interval, 5);

        let cull = &cfg.performance.distance_refresh_culling;
        assert!(cull.enabled);
        assert!((cull.near_distance - 24.0).abs() < 1e-6);
        assert!((cull.max_distance - 96.0).abs() < 1e-6);
        assert_eq!(cull.max_interval, 100);
        assert!((cull.curve - 2.0).abs() < 1e-6);

        let vanish_rules = cfg
            .placeholder_replacements
            .get("%advancedvanish_is_vanished%")
            .expect("vanish replacement rules");
        assert_eq!(vanish_rules.len(), 2);
        assert_eq!(vanish_rules[0].replacement, " &7[V]&r");
        assert_eq!(vanish_rules[1].replacement, "");
    }

    #[test]
    fn parse_real_production_settings_yml_readonly_and_render_health_bar() {
        let path = PathBuf::from(r"test_fixtures/plugins/UnlimitedNameTags\settings.yml");
        if !path.is_file() {
            return;
        }
        let cfg = NameTagSettings::from_file(&path).expect("parse production settings.yml");
        assert_eq!(cfg.config_version, 7);
        assert_eq!(cfg.behavior.default_billboard, Billboard::Vertical);
        assert_eq!(cfg.behavior.format, TextFormat::Universal);
        assert!(cfg.visibility.show_while_looking);
        assert_eq!(cfg.name_tags[0].display_groups.len(), 12);

        // Render for a player at 18/20 HP -> should activate tag (if non-empty), name, and `>= 17 && < 19` health line!
        let ph_ctx = PlayerPlaceholderContext {
            name: "DemoPlayer".to_owned(),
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
                // Simulate empty alonsotags_tag so removeEmptyLines strips it
                if raw == "%alonsotags_tag%" {
                    Some(String::new())
                } else {
                    None
                }
            }) {
                active_previews.push((rg.plain_preview, rg.text));
            }
        }
        // Only player_name and the single matching health tier (90% ❤) should remain!
        assert_eq!(active_previews.len(), 2);
        assert_eq!(active_previews[0].0, "DemoPlayer");
        assert!(active_previews[1].0.contains("90%"), "got: {}", active_previews[1].0);
        assert!(active_previews[1].0.contains('❤'));
        assert!(active_previews[1].1.as_str().contains("#3FFF40") || active_previews[1].1.as_str().contains("#3fff40"));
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
        assert_eq!(cfg.behavior.task_interval, 15); // 750ms / 50ms = 15 ticks
        assert!(cfg.behavior.is_world_disabled("LOBBY_NETHER", "minecraft:overworld"));
        assert!(cfg.behavior.is_world_disabled("world_the_end", "minecraft:the_end"));
        assert!(!cfg.behavior.is_world_disabled("world", "minecraft:overworld"));

        let vip = &cfg.name_tags[0];
        assert_eq!(vip.id, "vip");
        assert_eq!(vip.display_groups.len(), 1);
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
        // Admin has higher explicit priority (100 > 50)
        assert_eq!(cfg.name_tags[0].id, "admin");

        let p_admin = select_nametag_profile(&cfg, |p| p == "nametag.admin" || p == "nametag.owner")
            .expect("admin selected");
        assert_eq!(p_admin.id, "admin");

        let p_owner = select_nametag_profile(&cfg, |p| p == "nametag.owner").expect("owner selected");
        assert_eq!(p_owner.id, "owner");

        // Fallback to default when player has no matching permission
        let p_def = select_nametag_profile(&cfg, |_| false).expect("default fallback");
        assert_eq!(p_def.id, "default");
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

        // Placeholder replacement for vanished = Yes (or YAML bool true)
        let resolved = resolve_template(
            "%luckperms_prefix% %player_name%%advancedvanish_is_vanished%",
            &ph_ctx,
            &cfg.placeholder_replacements,
            |s| (s == "%advancedvanish_is_vanished%").then(|| "Yes".to_owned()),
        );
        assert_eq!(resolved, "&6[Mod] Alice &7[V]&r");

        // Condition expressions
        assert!(evaluate_condition("14 >= 10 && 14 < 19"));
        assert!(!evaluate_condition("14 >= 19"));
        assert!(evaluate_condition("!(14 < 5) && (14 == 14 || 1 == 2)"));
        assert!(evaluate_condition("SURVIVAL == survival"));

        // Color/gradient rendering (corelib-api + MiniMessage)
        let grad = render_formatted_line("{#ff0000>}Fire{#0000ff<}", TextFormat::Universal);
        assert!(grad.is_json());
        assert!(grad.as_str().contains("#FF0000") || grad.as_str().contains("#ff0000"));
        assert!(grad.as_str().contains("#0000FF") || grad.as_str().contains("#0000ff"));

        let legacy = render_formatted_line("&cRed &#12abefHex", TextFormat::Legacy);
        assert!(legacy.is_json());
        assert!(legacy.as_str().contains("red"));
        assert!(legacy.as_str().contains("#12abef") || legacy.as_str().contains("#12ABEF"));

        // Glow animation renders valid JSON component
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
        // Within near_distance -> base 20t
        assert_eq!(compute_refresh_interval(Some(10.0), 20, &culling), 20);
        assert_eq!(compute_refresh_interval(Some(24.0), 20, &culling), 20);
        // Midpoint (60 blocks -> t = 0.5, quadratic t^2 = 0.25 -> 20 + 80 * 0.25 = 40)
        assert_eq!(compute_refresh_interval(Some(60.0), 20, &culling), 40);
        // Beyond max_distance or no viewers -> max_interval 100t
        assert_eq!(compute_refresh_interval(Some(96.0), 20, &culling), 100);
        assert_eq!(compute_refresh_interval(Some(200.0), 20, &culling), 100);
        assert_eq!(compute_refresh_interval(None, 20, &culling), 100);
        // Disabled -> always base
        let disabled = DistanceRefreshCullingConfig {
            enabled: false,
            ..culling
        };
        assert_eq!(compute_refresh_interval(Some(200.0), 20, &disabled), 20);

        // Opacity math: -1 -> 255 opaque, sneaking -> 70, obscured -> 55, both -> min(70,55) = 55
        assert_eq!(compute_effective_opacity(-1, false, 70, false, 55), 255);
        assert_eq!(compute_effective_opacity(-1, true, 70, false, 55), 70);
        assert_eq!(compute_effective_opacity(-1, false, 70, true, 55), 55);
        assert_eq!(compute_effective_opacity(-1, true, 70, true, 55), 55);

        // Text display flags: see_through suppressed when sneaking or ThroughWallMode::Hide
        assert_eq!(
            compute_text_display_flags(true, true, false, TextAlignment::Center, false, ThroughWallMode::SeeThrough),
            0x03
        );
        assert_eq!(
            compute_text_display_flags(true, true, false, TextAlignment::Center, true, ThroughWallMode::SeeThrough),
            0x01
        );
        assert_eq!(
            compute_text_display_flags(true, true, true, TextAlignment::Left, false, ThroughWallMode::Hide),
            0x01 | 0x04 | 0x08
        );

        // Look-cone math (viewer at origin looking +Z -> yaw = 0, pitch = 0)
        let origin = Vec3 { x: 0.0, y: 1.62, z: 0.0 };
        assert!(is_viewer_looking_at(
            origin,
            0.0,
            0.0,
            Vec3 { x: 0.0, y: 0.62, z: 10.0 },
            48.0
        ));
        assert!(!is_viewer_looking_at(
            origin,
            0.0,
            0.0,
            Vec3 { x: 15.0, y: 0.62, z: 10.0 },
            48.0
        ));

        // Own nametag + throughWallMode evaluation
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
        assert_eq!(
            evaluate_viewer_visibility(
                &vis_cfg,
                ViewerVisibilityInput {
                    owner_spectator: true,
                    ..base_input
                }
            ),
            ViewerVisibility::Hidden
        );
        assert_eq!(
            evaluate_viewer_visibility(
                &vis_cfg,
                ViewerVisibilityInput {
                    owner_invisible: true,
                    ..base_input
                }
            ),
            ViewerVisibility::Hidden
        );
    }

    #[test]
    fn nametagdisplay_v1_ffi_service_and_packet_builders() {
        assert_eq!(offset_of!(NameTagDisplayServiceV1, header), 0);
        assert_eq!(NameTagDisplayServiceV1::NAME, SERVICE_NAMETAGDISPLAY_V1);
        assert_eq!(NameTagDisplayServiceV1::VERSION, 1);

        let mgr = Arc::new(NameTagManager::with_settings(
            PathBuf::new(),
            NameTagSettings::default(),
        ));
        bind_manager(Some(Arc::clone(&mgr)));

        let ptr = (&raw const NAMETAGDISPLAY_SERVICE_V1).cast::<c_void>();
        // SAFETY: `NAMETAGDISPLAY_SERVICE_V1` is a valid `'static` `#[repr(C)]` service table.
        let svc = unsafe { validate_table_header::<NameTagDisplayServiceV1>(ptr, 1, 1) }
            .expect("valid nametagdisplay.v1 table");

        let player = Uuid::from_u128(0x1111_2222_3333_4444_5555_6666_7777_8888);

        // Null pointer rejected cleanly
        assert_eq!(
            (svc.is_hidden)(player, ptr::null_mut()),
            status::INVALID_ARGUMENT
        );

        // Initially not hidden
        let mut hidden_out: Bool = 1;
        assert_eq!((svc.is_hidden)(player, &raw mut hidden_out), status::OK);
        assert_eq!(hidden_out, 0);

        // Hide via FFI (e.g. stealthfilter vanish)
        assert_eq!((svc.set_hidden)(player, 1), status::OK);
        assert_eq!((svc.is_hidden)(player, &raw mut hidden_out), status::OK);
        assert_eq!(hidden_out, 1);
        assert_eq!(
            resolve_placeholder(&mgr, Some(player), "hidden").as_deref(),
            Some("true")
        );

        // Unhide via FFI
        assert_eq!((svc.set_hidden)(player, 0), status::OK);
        assert_eq!((svc.is_hidden)(player, &raw mut hidden_out), status::OK);
        assert_eq!(hidden_out, 0);

        // Refresh, show_own, reload via FFI
        assert_eq!((svc.refresh_player)(player), status::OK);
        assert_eq!((svc.refresh_all)(), status::OK);
        assert_eq!((svc.set_show_own)(player, 1), status::OK);
        assert_eq!(
            resolve_placeholder(&mgr, Some(player), "show_own").as_deref(),
            Some("true")
        );
        assert_eq!((svc.reload)(), status::OK);

        // Verify compact stack state & packet builders
        let mut cfg = NameTagSettings::default();
        cfg.behavior.compact_display_group_stack = true;
        cfg.behavior.y_offset = 0.3;
        let rendered = vec![(
            0usize,
            crate::render::RenderedGroup {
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

        bind_manager(None);
    }
}
