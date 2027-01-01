//! `/ntd` (`/nametagdisplay`, `/nametag`) command tree and `tablistpro.nametags.*` permission registration.

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Invocation, Sender};

use super::config::NameTagSettings;
use super::manager::{PERM_SHOW_NAMETAGS, PERM_SHOW_OWN_NAMETAG};
use crate::{PLUGIN_ID, TabListPro};

/// Command aliases for `nametagdisplay`.
pub const COMMAND_ALIASES: &[&str] = &["ntd", "nametagdisplay", "nametag"];

/// Exact `tablistpro.nametags.*` permission nodes.
pub const PERM_RELOAD: &str = "tablistpro.nametags.reload";
pub const PERM_DEBUG: &str = "tablistpro.nametags.debug";
pub const PERM_HIDE: &str = "tablistpro.nametags.hide";
pub const PERM_SHOW: &str = "tablistpro.nametags.show";
pub const PERM_REFRESH: &str = "tablistpro.nametags.refresh";

/// Registers all `tablistpro.nametags.*` permissions and profile permission nodes from `settings.yml`.
pub fn register_permissions(
    load: &mut Load<TabListPro, soulshale_plugin::Concurrent>,
    settings: &NameTagSettings,
) -> Result<()> {
    load.permission(PERM_SHOW_NAMETAGS, PermissionDefault::True)?;
    load.permission(PERM_SHOW_OWN_NAMETAG, PermissionDefault::Op)?;
    load.permission(PERM_RELOAD, PermissionDefault::Op)?;
    load.permission(PERM_DEBUG, PermissionDefault::Op)?;
    load.permission(PERM_HIDE, PermissionDefault::Op)?;
    load.permission(PERM_SHOW, PermissionDefault::Op)?;
    load.permission(PERM_REFRESH, PermissionDefault::Op)?;

    for profile in &settings.name_tags {
        if let Some(perm) = &profile.permission
            && !perm.is_empty()
        {
            let default = if profile.id.eq_ignore_ascii_case("default") {
                PermissionDefault::True
            } else {
                PermissionDefault::Op
            };
            load.permission(perm, default)?;
        }
    }
    Ok(())
}

/// Builds the `/ntd` (or alias / `/tlp nametag` subcommand) command tree.
pub fn build_tree(alias: &str) -> Command<TabListPro, soulshale_plugin::Concurrent> {
    type Cmd = Command<TabListPro, soulshale_plugin::Concurrent>;

    Cmd::literal(alias)
        .executes(|plugin, _ctx, inv| handle_help(plugin, inv))
        .then(Cmd::literal("help").executes(|plugin, _ctx, inv| handle_help(plugin, inv)))
        .then(Cmd::literal("info").executes(|plugin, _ctx, inv| handle_info(plugin, inv)))
        .then(
            Cmd::literal("reload")
                .requires(PERM_RELOAD)
                .executes(|plugin, _ctx, inv| handle_reload(plugin, inv)),
        )
        .then(
            Cmd::literal("hide")
                .requires(PERM_HIDE)
                .executes(|plugin, _ctx, inv| handle_set_hidden(plugin, inv, true, None))
                .then(
                    Cmd::argument("player", ArgType::Player)
                        .requires(PERM_HIDE)
                        .executes(|plugin, _ctx, inv| {
                            let target = inv.players("player").into_iter().next();
                            handle_set_hidden(plugin, inv, true, target)
                        }),
                ),
        )
        .then(
            Cmd::literal("show")
                .requires(PERM_SHOW)
                .executes(|plugin, _ctx, inv| handle_set_hidden(plugin, inv, false, None))
                .then(
                    Cmd::argument("player", ArgType::Player)
                        .requires(PERM_SHOW)
                        .executes(|plugin, _ctx, inv| {
                            let target = inv.players("player").into_iter().next();
                            handle_set_hidden(plugin, inv, false, target)
                        }),
                ),
        )
        .then(
            Cmd::literal("refresh")
                .requires(PERM_REFRESH)
                .executes(|plugin, _ctx, inv| handle_refresh(plugin, inv, None))
                .then(
                    Cmd::argument("player", ArgType::Player)
                        .requires(PERM_REFRESH)
                        .executes(|plugin, _ctx, inv| {
                            let target = inv.players("player").into_iter().next();
                            handle_refresh(plugin, inv, target)
                        }),
                ),
        )
        .then(
            Cmd::literal("toggleown")
                .requires(PERM_SHOW_OWN_NAMETAG)
                .executes(|plugin, _ctx, inv| handle_toggle_own(plugin, inv)),
        )
        .then(
            Cmd::literal("debug")
                .requires(PERM_DEBUG)
                .executes(|plugin, _ctx, inv| handle_debug(plugin, inv)),
        )
        .then(
            Cmd::literal("bubbles")
                .requires(PERM_RELOAD)
                .executes(|plugin, _ctx, inv| handle_bubbles(plugin, inv, None))
                .then(
                    Cmd::literal("on")
                        .executes(|plugin, _ctx, inv| handle_bubbles(plugin, inv, Some(true))),
                )
                .then(
                    Cmd::literal("off")
                        .executes(|plugin, _ctx, inv| handle_bubbles(plugin, inv, Some(false))),
                )
                .then(
                    Cmd::literal("status")
                        .executes(|plugin, _ctx, inv| handle_bubbles(plugin, inv, None)),
                ),
        )
}

fn handle_help(plugin: &TabListPro, inv: &Invocation<'_>) -> Result<i32> {
    let i18n = &plugin.nametag.i18n;
    let text = [
        i18n.raw("help.header"),
        i18n.raw("help.reload"),
        i18n.raw("help.hide"),
        i18n.raw("help.show"),
        i18n.raw("help.refresh"),
        i18n.raw("help.toggleown"),
        i18n.raw("help.debug"),
        i18n.raw("help.bubbles"),
        i18n.raw("help.info"),
    ]
    .join("\n");
    inv.reply(&Text::mini(&text))?;
    Ok(1)
}

fn handle_info(plugin: &TabListPro, inv: &Invocation<'_>) -> Result<i32> {
    let i18n = &plugin.nametag.i18n;
    let cfg = plugin.nametag.settings();
    let stats = plugin.nametag.stats();
    let src_fb = i18n.raw("cmd.info.source_default");
    let src = cfg
        .source_path
        .as_ref()
        .map_or(src_fb, |p| p.display().to_string());
    let schema_s = cfg.config_version.to_string();
    let profiles_s = cfg.name_tags.len().to_string();
    let glows_s = cfg.glow_animations.len().to_string();
    let owners_s = stats.tracked_owners.to_string();
    let displays_s = stats.spawned_displays.to_string();
    let msg = [
        i18n.get(
            "cmd.info.line1",
            &[("plugin", PLUGIN_ID), ("version", env!("CARGO_PKG_VERSION"))],
        ),
        i18n.get(
            "cmd.info.line2",
            &[
                ("schema", &schema_s),
                ("format", cfg.behavior.format.as_str()),
                ("billboard", cfg.behavior.default_billboard.as_str()),
            ],
        ),
        i18n.get("cmd.info.line3", &[("source", &src)]),
        i18n.get(
            "cmd.info.line4",
            &[
                ("profiles", &profiles_s),
                ("glows", &glows_s),
                ("owners", &owners_s),
                ("displays", &displays_s),
            ],
        ),
    ]
    .join("\n");
    inv.reply(&Text::mini(&msg))?;
    Ok(1)
}

fn handle_reload(plugin: &TabListPro, inv: &Invocation<'_>) -> Result<i32> {
    let i18n = &plugin.nametag.i18n;
    let cfg = plugin.nametag.reload();
    plugin.bubbles.set_config(cfg.chat_bubbles.clone());
    plugin
        .engine
        .set_hide_nametags_override(plugin.nametag.should_hide_vanilla_nametag());
    let src_fb = i18n.raw("cmd.reload.source_default");
    let src = cfg
        .source_path
        .as_ref()
        .map_or(src_fb, |p| p.display().to_string());
    let schema_s = cfg.config_version.to_string();
    let profiles_s = cfg.name_tags.len().to_string();
    let glows_s = cfg.glow_animations.len().to_string();
    let msg = i18n.get(
        "cmd.reload.ok",
        &[
            ("schema", &schema_s),
            ("profiles", &profiles_s),
            ("glows", &glows_s),
            ("source", &src),
        ],
    );
    inv.reply(&Text::mini(&msg))?;
    for warn in &cfg.warnings {
        let wmsg = i18n.get("cmd.reload.warning", &[("warning", warn)]);
        inv.reply(&Text::mini(&wmsg))?;
    }
    Ok(1)
}

fn handle_bubbles(
    plugin: &TabListPro,
    inv: &Invocation<'_>,
    toggle: Option<bool>,
) -> Result<i32> {
    let i18n = &plugin.nametag.i18n;
    let mut cfg = plugin.bubbles.config();
    if let Some(en) = toggle {
        cfg.enabled = en;
        plugin.bubbles.set_config(cfg.clone());
        if !en {
            let pass_map = plugin.nametag.passenger_snapshot();
            plugin.bubbles.shutdown_and_restore(&pass_map);
            plugin.nametag.clear_all_active_bubble_ids();
        }
    }
    let state = if cfg.enabled {
        i18n.raw("cmd.bubbles.on")
    } else {
        i18n.raw("cmd.bubbles.off")
    };
    let bg = if cfg.background.is_empty() {
        "default"
    } else {
        &cfg.background
    };
    let stay_s = cfg.stay_ticks.to_string();
    let dist_s = cfg.max_distance.to_string();
    inv.reply(&Text::mini(&i18n.get(
        "cmd.bubbles.status",
        &[
            ("state", &state),
            ("bg", bg),
            ("stay", &stay_s),
            ("dist", &dist_s),
        ],
    )))?;
    Ok(1)
}

fn handle_set_hidden(
    plugin: &TabListPro,
    inv: &Invocation<'_>,
    hidden: bool,
    target_opt: Option<Uuid>,
) -> Result<i32> {
    let i18n = &plugin.nametag.i18n;
    let target = match target_opt {
        Some(u) => u,
        None => match inv.sender() {
            Sender::Player(u) => u,
            _ => {
                inv.reply(&Text::mini(&i18n.raw("errors.hide_console_usage")))?;
                return Ok(0);
            }
        },
    };
    plugin.nametag.set_hidden_cmd(target, hidden);
    let target_name = Player::new(target)
        .name()
        .unwrap_or_else(|_| format!("{:032x}", target.to_u128()));
    let key = if hidden {
        "cmd.hide.done"
    } else {
        "cmd.show.done"
    };
    inv.reply(&Text::mini(&i18n.get(key, &[("player", &target_name)])))?;
    Ok(1)
}

fn handle_refresh(
    plugin: &TabListPro,
    inv: &Invocation<'_>,
    target_opt: Option<Uuid>,
) -> Result<i32> {
    let i18n = &plugin.nametag.i18n;
    if let Some(target) = target_opt {
        plugin.nametag.mark_refresh_player(target);
        let name = Player::new(target)
            .name()
            .unwrap_or_else(|_| format!("{:032x}", target.to_u128()));
        inv.reply(&Text::mini(
            &i18n.get("cmd.refresh.player", &[("player", &name)]),
        ))?;
    } else {
        plugin.nametag.mark_refresh_all();
        let count_s = plugin.nametag.stats().tracked_owners.to_string();
        inv.reply(&Text::mini(
            &i18n.get("cmd.refresh.all", &[("count", &count_s)]),
        ))?;
    }
    Ok(1)
}

fn handle_toggle_own(plugin: &TabListPro, inv: &Invocation<'_>) -> Result<i32> {
    let i18n = &plugin.nametag.i18n;
    let Sender::Player(uuid) = inv.sender() else {
        inv.reply(&Text::mini(&i18n.raw("errors.toggleown_players_only")))?;
        return Ok(0);
    };
    let enabled = plugin.nametag.toggle_show_own(uuid);
    let cfg = plugin.nametag.settings();
    let note = if enabled
        && !cfg.visibility.show_own_nametag
        && !cfg.visibility.allow_per_player_show_own_when_global_disabled
    {
        i18n.raw("cmd.toggleown.global_disabled_note")
    } else {
        String::new()
    };
    let state_word = if enabled {
        i18n.raw("cmd.toggleown.enabled")
    } else {
        i18n.raw("cmd.toggleown.disabled")
    };
    inv.reply(&Text::mini(&i18n.get(
        "cmd.toggleown.line",
        &[("state", &state_word), ("note", &note)],
    )))?;
    Ok(1)
}

fn handle_debug(plugin: &TabListPro, inv: &Invocation<'_>) -> Result<i32> {
    let i18n = &plugin.nametag.i18n;
    let cfg = plugin.nametag.settings();
    let stats = plugin.nametag.stats();
    let cull = &cfg.performance.distance_refresh_culling;
    let profile_names: Vec<&str> = cfg.name_tags.iter().map(|p| p.id.as_str()).collect();
    let profiles_joined = profile_names.join(", ");

    let tick_s = stats.tick.to_string();
    let owners_s = stats.tracked_owners.to_string();
    let hidden_s = stats.hidden_owners.to_string();
    let links_s = stats.active_viewer_links.to_string();
    let displays_s = stats.spawned_displays.to_string();
    let interval_s = cfg.behavior.task_interval.to_string();
    let vr_s = format!("{:.3}", cfg.behavior.effective_view_range());
    let sneak_s = cfg.visibility.sneak_opacity.to_string();
    let en_s = cull.enabled.to_string();
    let near_s = cull.near_distance.to_string();
    let max_s = cull.max_distance.to_string();
    let max_int_s = cull.max_interval.to_string();
    let curve_s = cull.curve.to_string();

    let mut lines = vec![
        i18n.raw("cmd.debug.header"),
        i18n.get(
            "cmd.debug.line1",
            &[
                ("tick", &tick_s),
                ("owners", &owners_s),
                ("hidden", &hidden_s),
                ("links", &links_s),
                ("displays", &displays_s),
            ],
        ),
        i18n.get("cmd.debug.line2", &[("profiles", &profiles_joined)]),
        i18n.get(
            "cmd.debug.line3",
            &[
                ("interval", &interval_s),
                ("view_range", &vr_s),
                ("through_wall", cfg.visibility.through_wall_mode.as_str()),
                ("sneak_opacity", &sneak_s),
            ],
        ),
        i18n.get(
            "cmd.debug.line4",
            &[
                ("enabled", &en_s),
                ("near", &near_s),
                ("max", &max_s),
                ("max_int", &max_int_s),
                ("curve", &curve_s),
            ],
        ),
    ];

    if let Sender::Player(uuid) = inv.sender()
        && let Some(snap) = plugin.nametag.owner_snapshot(uuid)
    {
        let net_id_s = snap.network_id.to_string();
        let is_hidden_s = snap.is_hidden().to_string();
        let sneaking_s = snap.sneaking.to_string();
        let groups_s = snap.last_preview.len().to_string();
        lines.push(i18n.get(
            "cmd.debug.self",
            &[
                ("profile", &snap.selected_profile_id),
                ("net_id", &net_id_s),
                ("hidden", &is_hidden_s),
                ("sneaking", &sneaking_s),
                ("groups", &groups_s),
            ],
        ));
    }

    inv.reply(&Text::mini(&lines.join("\n")))?;
    Ok(1)
}
