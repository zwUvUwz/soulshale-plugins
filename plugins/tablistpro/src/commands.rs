//! `/tab` command tree, `/sb` (`/scoreboard`) toggle aliases, and exact `tab.*` permissions.

use soulshale_plugin::Sender;
use soulshale_plugin::prelude::*;

use crate::config::VALID_PROPERTIES;
use crate::engine::{ToggleMode, uuid_to_dashed};
use crate::render::render_text;
use crate::{PLUGIN_ID, TabListPro};

/// Exact TAB permission nodes.
pub const PERM_ADMIN: &str = "tablistpro.admin";
pub const PERM_RELOAD: &str = "tablistpro.reload";
pub const PERM_CPU: &str = "tablistpro.cpu";
pub const PERM_DUMP: &str = "tablistpro.dump";
pub const PERM_PARSE: &str = "tablistpro.parse";
pub const PERM_GROUP: &str = "tablistpro.change.group";
pub const PERM_PLAYER: &str = "tablistpro.change.player";
pub const PERM_DEBUG: &str = "tablistpro.debug";
pub const PERM_SB_TOGGLE: &str = "tablistpro.scoreboard.toggle";
pub const PERM_SB_TOGGLE_OTHER: &str = "tablistpro.scoreboard.toggle.other";
pub const PERM_SB_SHOW: &str = "tablistpro.scoreboard.show";
pub const PERM_BB_TOGGLE: &str = "tablistpro.bossbar.toggle";
pub const PERM_BB_TOGGLE_OTHER: &str = "tablistpro.bossbar.toggle.other";
pub const PERM_STAFF: &str = "tablistpro.staff";

/// Registers all `tab.*` permission nodes with TAB's standard defaults.
pub fn register_permissions(
    load: &mut Load<TabListPro, soulshale_plugin::Concurrent>,
) -> Result<()> {
    load.permission(PERM_ADMIN, PermissionDefault::Op)?;
    load.permission(PERM_RELOAD, PermissionDefault::Op)?;
    load.permission(PERM_CPU, PermissionDefault::Op)?;
    load.permission(PERM_DUMP, PermissionDefault::Op)?;
    load.permission(PERM_PARSE, PermissionDefault::Op)?;
    load.permission(PERM_GROUP, PermissionDefault::Op)?;
    load.permission(PERM_PLAYER, PermissionDefault::Op)?;
    load.permission(PERM_DEBUG, PermissionDefault::Op)?;
    load.permission(PERM_SB_TOGGLE, PermissionDefault::True)?;
    load.permission(PERM_SB_TOGGLE_OTHER, PermissionDefault::Op)?;
    load.permission(PERM_SB_SHOW, PermissionDefault::Op)?;
    load.permission(PERM_BB_TOGGLE, PermissionDefault::True)?;
    load.permission(PERM_BB_TOGGLE_OTHER, PermissionDefault::Op)?;
    load.permission(PERM_STAFF, PermissionDefault::Op)?;
    Ok(())
}

type Cmd = Command<TabListPro, soulshale_plugin::Concurrent>;

/// Builds the complete `/tlp` (or `/tablistpro`) command tree.
pub fn build_tab_tree(literal: &str) -> Cmd {
    Cmd::literal(literal)
        .executes(|plugin, _ctx, inv| handle_help(plugin, inv))
        .then(Cmd::literal("help").executes(|plugin, _ctx, inv| handle_help(plugin, inv)))
        .then(Cmd::literal("status").executes(|plugin, _ctx, inv| handle_status(plugin, inv)))
        .then(Cmd::literal("info").executes(|plugin, _ctx, inv| handle_status(plugin, inv)))
        .then(Cmd::literal("reload").executes(|plugin, _ctx, inv| handle_reload(plugin, inv)))
        .then(Cmd::literal("cpu").executes(|plugin, _ctx, inv| handle_cpu(plugin, inv)))
        .then(
            Cmd::literal("dump")
                .executes(|plugin, _ctx, inv| handle_dump(plugin, inv, None))
                .then(
                    Cmd::argument("target", ArgType::Word)
                        .suggests(|_, _, _| online_names())
                        .executes(|plugin, _ctx, inv| {
                            let target = inv.string("target");
                            handle_dump(plugin, inv, target)
                        }),
                ),
        )
        .then(
            Cmd::literal("parse")
                .executes(|plugin, _ctx, inv| {
                    let bundle = plugin.engine.bundle();
                    reply_tab(inv, &bundle.state.messages.parse_command_usage)?;
                    Ok(1)
                })
                .then(
                    Cmd::argument("target", ArgType::Word)
                        .suggests(|_, _, _| {
                            let mut names = online_names()?;
                            names.insert(0, "me".to_owned());
                            Ok(names)
                        })
                        .then(
                            Cmd::argument("text", ArgType::GreedyString).executes(
                                |plugin, _ctx, inv| {
                                    let target = inv.string("target").unwrap_or("me");
                                    let text = inv.string("text").unwrap_or("");
                                    handle_parse(plugin, inv, target, text)
                                },
                            ),
                        ),
                ),
        )
        .then(build_group_branch())
        .then(build_player_branch())
        .then(build_scoreboard_branch())
        .then(build_bossbar_branch())
        .then(crate::nametag::commands::build_tree("nametag"))
        .then(
            Cmd::literal("debug")
                .executes(|plugin, _ctx, inv| handle_debug(plugin, inv, None))
                .then(
                    Cmd::argument("target", ArgType::Word)
                        .suggests(|_, _, _| online_names())
                        .executes(|plugin, _ctx, inv| {
                            let target = inv.string("target");
                            handle_debug(plugin, inv, target)
                        }),
                ),
        )
}

/// Builds a standalone scoreboard toggle alias command (`/sb`, `/scoreboard`, etc.).
pub fn build_sb_alias_tree(literal: &str) -> Cmd {
    Cmd::literal(literal)
        .executes(|plugin, _ctx, inv| handle_scoreboard_toggle(plugin, inv, ToggleMode::Toggle, None))
        .then(Cmd::literal("toggle").executes(|plugin, _ctx, inv| {
            handle_scoreboard_toggle(plugin, inv, ToggleMode::Toggle, None)
        }))
        .then(Cmd::literal("on").executes(|plugin, _ctx, inv| {
            handle_scoreboard_toggle(plugin, inv, ToggleMode::On, None)
        }))
        .then(Cmd::literal("off").executes(|plugin, _ctx, inv| {
            handle_scoreboard_toggle(plugin, inv, ToggleMode::Off, None)
        }))
}

fn build_group_branch() -> Cmd {
    Cmd::literal("group")
        .executes(|_, _, inv| {
            reply_tab(
                inv,
                &format!(
                    "&3Usage: /tab group <group> <property> [value...]\n&7Properties: &f{}",
                    VALID_PROPERTIES.join(", ")
                ),
            )?;
            Ok(1)
        })
        .then(
            Cmd::argument("group", ArgType::Word)
                .then(Cmd::literal("remove").executes(|plugin, _ctx, inv| {
                    let group = inv.string("group").unwrap_or("");
                    handle_group_remove(plugin, inv, group)
                }))
                .then(
                    Cmd::argument("property", ArgType::Word)
                        .suggests(|_, _, _| {
                            Ok(VALID_PROPERTIES.iter().map(|s| (*s).to_owned()).collect())
                        })
                        .executes(|plugin, _ctx, inv| {
                            let group = inv.string("group").unwrap_or("");
                            let prop = inv.string("property").unwrap_or("");
                            handle_group_set(plugin, inv, group, prop, None)
                        })
                        .then(
                            Cmd::argument("value", ArgType::GreedyString).executes(
                                |plugin, _ctx, inv| {
                                    let group = inv.string("group").unwrap_or("");
                                    let prop = inv.string("property").unwrap_or("");
                                    let value = inv.string("value").map(str::to_owned);
                                    handle_group_set(plugin, inv, group, prop, value)
                                },
                            ),
                        ),
                ),
        )
}

fn build_player_branch() -> Cmd {
    Cmd::literal("player")
        .executes(|_, _, inv| {
            reply_tab(
                inv,
                &format!(
                    "&3Usage: /tab player <player> <property> [value...]\n&7Properties: &f{}",
                    VALID_PROPERTIES.join(", ")
                ),
            )?;
            Ok(1)
        })
        .then(
            Cmd::argument("target", ArgType::Word)
                .suggests(|_, _, _| online_names())
                .then(Cmd::literal("remove").executes(|plugin, _ctx, inv| {
                    let target = inv.string("target").unwrap_or("");
                    handle_player_remove(plugin, inv, target)
                }))
                .then(
                    Cmd::argument("property", ArgType::Word)
                        .suggests(|_, _, _| {
                            Ok(VALID_PROPERTIES.iter().map(|s| (*s).to_owned()).collect())
                        })
                        .executes(|plugin, _ctx, inv| {
                            let target = inv.string("target").unwrap_or("");
                            let prop = inv.string("property").unwrap_or("");
                            handle_player_set(plugin, inv, target, prop, None)
                        })
                        .then(
                            Cmd::argument("value", ArgType::GreedyString).executes(
                                |plugin, _ctx, inv| {
                                    let target = inv.string("target").unwrap_or("");
                                    let prop = inv.string("property").unwrap_or("");
                                    let value = inv.string("value").map(str::to_owned);
                                    handle_player_set(plugin, inv, target, prop, value)
                                },
                            ),
                        ),
                ),
        )
}

fn build_scoreboard_branch() -> Cmd {
    Cmd::literal("scoreboard")
        .executes(|plugin, _ctx, inv| {
            handle_scoreboard_toggle(plugin, inv, ToggleMode::Toggle, None)
        })
        .then(
            Cmd::literal("toggle")
                .executes(|plugin, _ctx, inv| {
                    handle_scoreboard_toggle(plugin, inv, ToggleMode::Toggle, None)
                })
                .then(
                    Cmd::argument("target", ArgType::Word)
                        .suggests(|_, _, _| online_names())
                        .executes(|plugin, _ctx, inv| {
                            handle_scoreboard_toggle(
                                plugin,
                                inv,
                                ToggleMode::Toggle,
                                inv.string("target"),
                            )
                        }),
                ),
        )
        .then(
            Cmd::literal("on")
                .executes(|plugin, _ctx, inv| {
                    handle_scoreboard_toggle(plugin, inv, ToggleMode::On, None)
                })
                .then(
                    Cmd::argument("target", ArgType::Word)
                        .suggests(|_, _, _| online_names())
                        .executes(|plugin, _ctx, inv| {
                            handle_scoreboard_toggle(
                                plugin,
                                inv,
                                ToggleMode::On,
                                inv.string("target"),
                            )
                        }),
                ),
        )
        .then(
            Cmd::literal("off")
                .executes(|plugin, _ctx, inv| {
                    handle_scoreboard_toggle(plugin, inv, ToggleMode::Off, None)
                })
                .then(
                    Cmd::argument("target", ArgType::Word)
                        .suggests(|_, _, _| online_names())
                        .executes(|plugin, _ctx, inv| {
                            handle_scoreboard_toggle(
                                plugin,
                                inv,
                                ToggleMode::Off,
                                inv.string("target"),
                            )
                        }),
                ),
        )
        .then(
            Cmd::literal("show")
                .executes(|plugin, _ctx, inv| {
                    let bundle = plugin.engine.bundle();
                    reply_tab(inv, &bundle.state.messages.scoreboard_show_usage)?;
                    Ok(1)
                })
                .then(
                    Cmd::argument("name", ArgType::Word)
                        .suggests(|plugin, _, _| {
                            Ok(plugin
                                .engine
                                .bundle()
                                .state
                                .config
                                .scoreboard
                                .scoreboards
                                .iter()
                                .map(|(n, _)| n.clone())
                                .collect())
                        })
                        .executes(|plugin, _ctx, inv| {
                            let name = inv.string("name").unwrap_or("");
                            handle_scoreboard_show(plugin, inv, name, None)
                        })
                        .then(
                            Cmd::argument("target", ArgType::Word)
                                .suggests(|_, _, _| online_names())
                                .executes(|plugin, _ctx, inv| {
                                    let name = inv.string("name").unwrap_or("");
                                    handle_scoreboard_show(plugin, inv, name, inv.string("target"))
                                }),
                        ),
                ),
        )
}

fn build_bossbar_branch() -> Cmd {
    Cmd::literal("bossbar")
        .executes(|plugin, _ctx, inv| handle_bossbar_toggle(plugin, inv, ToggleMode::Toggle, None))
        .then(
            Cmd::literal("toggle")
                .executes(|plugin, _ctx, inv| {
                    handle_bossbar_toggle(plugin, inv, ToggleMode::Toggle, None)
                })
                .then(
                    Cmd::argument("target", ArgType::Word)
                        .suggests(|_, _, _| online_names())
                        .executes(|plugin, _ctx, inv| {
                            handle_bossbar_toggle(
                                plugin,
                                inv,
                                ToggleMode::Toggle,
                                inv.string("target"),
                            )
                        }),
                ),
        )
        .then(
            Cmd::literal("on")
                .executes(|plugin, _ctx, inv| {
                    handle_bossbar_toggle(plugin, inv, ToggleMode::On, None)
                })
                .then(
                    Cmd::argument("target", ArgType::Word)
                        .suggests(|_, _, _| online_names())
                        .executes(|plugin, _ctx, inv| {
                            handle_bossbar_toggle(plugin, inv, ToggleMode::On, inv.string("target"))
                        }),
                ),
        )
        .then(
            Cmd::literal("off")
                .executes(|plugin, _ctx, inv| {
                    handle_bossbar_toggle(plugin, inv, ToggleMode::Off, None)
                })
                .then(
                    Cmd::argument("target", ArgType::Word)
                        .suggests(|_, _, _| online_names())
                        .executes(|plugin, _ctx, inv| {
                            handle_bossbar_toggle(
                                plugin,
                                inv,
                                ToggleMode::Off,
                                inv.string("target"),
                            )
                        }),
                ),
        )
}

fn has_perm(inv: &soulshale_plugin::Invocation<'_>, perm: &str) -> bool {
    match inv.sender() {
        Sender::Player(uuid) => {
            let p = Player::new(uuid);
            p.has_permission(PERM_ADMIN).unwrap_or(false)
                || p.has_permission(perm).unwrap_or(false)
        }
        _ => true,
    }
}

fn check_perm(plugin: &TabListPro, inv: &soulshale_plugin::Invocation<'_>, perm: &str) -> Result<bool> {
    if has_perm(inv, perm) {
        return Ok(true);
    }
    let bundle = plugin.engine.bundle();
    reply_tab(inv, &bundle.state.messages.no_permission)?;
    Ok(false)
}

fn reply_tab(inv: &soulshale_plugin::Invocation<'_>, text: &str) -> Result<()> {
    inv.reply(&render_text(text, true))
}

fn online_names() -> Result<Vec<String>> {
    Ok(Player::online()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| p.name().ok())
        .collect())
}

fn resolve_target_uuid(
    plugin: &TabListPro,
    inv: &soulshale_plugin::Invocation<'_>,
    target: Option<&str>,
) -> Result<Option<Uuid>> {
    match target {
        None | Some("me") => match inv.sender() {
            Sender::Player(uuid) => Ok(Some(uuid)),
            _ => {
                let bundle = plugin.engine.bundle();
                reply_tab(inv, &bundle.state.messages.command_only_from_game)?;
                Ok(None)
            }
        },
        Some(name) => match Player::find(name) {
            Ok(p) => Ok(Some(p.uuid())),
            Err(_) => {
                let bundle = plugin.engine.bundle();
                let msg = bundle
                    .state
                    .messages
                    .player_not_online
                    .replace("%player%", name);
                reply_tab(inv, &msg)?;
                Ok(None)
            }
        },
    }
}

fn handle_help(plugin: &TabListPro, inv: &soulshale_plugin::Invocation<'_>) -> Result<i32> {
    let bundle = plugin.engine.bundle();
    for line in &bundle.state.messages.help_menu {
        reply_tab(inv, line)?;
    }
    Ok(1)
}

fn handle_status(plugin: &TabListPro, inv: &soulshale_plugin::Invocation<'_>) -> Result<i32> {
    let snap = plugin.engine.metrics.snapshot();
    let hit_rate = if snap.packets_sent + snap.cache_hits > 0 {
        (snap.cache_hits as f64 / (snap.packets_sent + snap.cache_hits) as f64) * 100.0
    } else {
        100.0
    };
    let report = format!(
        "&3&l{PLUGIN_ID} v{} &7| ticks=&f{} &7| avg=&a{:.3}ms &7| cache=&a{:.1}% &7| nametag_groups=&f{} &7| hide_vanilla=&f{} &7| bubbles=&f{}",
        env!("CARGO_PKG_VERSION"),
        snap.ticks,
        snap.avg_tick_ms,
        hit_rate,
        plugin.nametag.settings().name_tags.len(),
        plugin.nametag.should_hide_vanilla_nametag(),
        plugin.bubbles.config().enabled,
    );
    reply_tab(inv, &report)?;
    Ok(1)
}

fn handle_reload(plugin: &TabListPro, inv: &soulshale_plugin::Invocation<'_>) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_RELOAD)? {
        return Ok(0);
    }
    let fresh = plugin.engine.reload();
    let nt_cfg = plugin.nametag.reload();
    plugin.bubbles.set_config(nt_cfg.chat_bubbles.clone());
    plugin
        .engine
        .set_hide_nametags_override(plugin.nametag.should_hide_vanilla_nametag());
    reply_tab(inv, &fresh.messages.reload_success)?;
    for warn in &fresh.warnings {
        reply_tab(inv, &format!("&e[TAB Warning] &7{warn}"))?;
    }
    for warn in &nt_cfg.warnings {
        reply_tab(inv, &format!("&e[NameTag Warning] &7{warn}"))?;
    }
    Ok(1)
}

fn handle_cpu(plugin: &TabListPro, inv: &soulshale_plugin::Invocation<'_>) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CPU)? {
        return Ok(0);
    }
    let snap = plugin.engine.metrics.snapshot();
    let hit_rate = if snap.packets_sent + snap.cache_hits > 0 {
        (snap.cache_hits as f64 / (snap.packets_sent + snap.cache_hits) as f64) * 100.0
    } else {
        100.0
    };
    let report = format!(
        "&3&l{PLUGIN_ID} CPU Telemetry &7(native Rust, v{})\n\
         &7Ticks: &f{} &7| Total: &e{:.2}ms &7| Avg/tick: &a{:.3}ms\n\
         &7Breakdown: &fsnap={:.2}ms hf={:.2}ms names={:.2}ms teams={:.2}ms sb={:.2}ms bb={:.2}ms\n\
         &7Diff-cache: &a{:.1}% hit rate &7(hits=&f{}&7, updates=&f{}&7)",
        env!("CARGO_PKG_VERSION"),
        snap.ticks,
        snap.total_ms,
        snap.avg_tick_ms,
        snap.snapshot_ms,
        snap.header_footer_ms,
        snap.tablist_names_ms,
        snap.teams_ms,
        snap.scoreboard_ms,
        snap.bossbar_ms,
        hit_rate,
        snap.cache_hits,
        snap.packets_sent,
    );
    reply_tab(inv, &report)?;
    Ok(1)
}

fn handle_dump(
    plugin: &TabListPro,
    inv: &soulshale_plugin::Invocation<'_>,
    target: Option<&str>,
) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_DUMP)? {
        return Ok(0);
    }
    let Some(uuid) = resolve_target_uuid(plugin, inv, target)? else {
        return Ok(0);
    };
    let bundle = plugin.engine.bundle();
    let Some(snap) = plugin.engine.snapshot_single(uuid) else {
        reply_tab(inv, "&cFailed to capture player snapshot.")?;
        return Ok(0);
    };
    let tabprefix = bundle
        .state
        .resolve_property(&snap.uuid_str, &snap.name, &snap.group, &snap.world, "tabprefix")
        .unwrap_or("");
    let tabsuffix = bundle
        .state
        .resolve_property(&snap.uuid_str, &snap.name, &snap.group, &snap.world, "tabsuffix")
        .unwrap_or("");
    let tagprefix = bundle
        .state
        .resolve_property(&snap.uuid_str, &snap.name, &snap.group, &snap.world, "tagprefix")
        .unwrap_or("");
    let tagsuffix = bundle
        .state
        .resolve_property(&snap.uuid_str, &snap.name, &snap.group, &snap.world, "tagsuffix")
        .unwrap_or("");

    let dump = format!(
        "&3&l=== TAB Dump: &e{} &3&l===\n\
         &7UUID: &f{}\n\
         &7World: &f{} &7| Ping: &f{}ms &7| Protocol: &f{} &7(Bedrock={})\n\
         &7Primary group: &a{} &7| All groups: &f{}\n\
         &7LP/Vault Prefix: &r{} &7| Suffix: &r{}\n\
         &7tabprefix: &f'{}' &7| tabsuffix: &f'{}'\n\
         &7tagprefix: &f'{}' &7| tagsuffix: &f'{}'\n\
         &7Config dir: &f{} &7| Animations: &f{} &7| Designs: &f{} &7| Scoreboards: &f{} &7| Bossbars: &f{}",
        snap.name,
        uuid_to_dashed(uuid),
        snap.world,
        snap.ping,
        snap.protocol,
        snap.bedrock,
        snap.group,
        snap.groups.join(", "),
        snap.prefix,
        snap.suffix,
        tabprefix,
        tabsuffix,
        tagprefix,
        tagsuffix,
        bundle.state.config_dir.display(),
        bundle.state.animations.len(),
        bundle.state.config.header_footer.designs.len(),
        bundle.state.config.scoreboard.scoreboards.len(),
        bundle.state.config.bossbar.bars.len(),
    );
    reply_tab(inv, &dump)?;
    Ok(1)
}

fn handle_parse(
    plugin: &TabListPro,
    inv: &soulshale_plugin::Invocation<'_>,
    target: &str,
    text: &str,
) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_PARSE)? {
        return Ok(0);
    }
    let Some(uuid) = resolve_target_uuid(plugin, inv, Some(target))? else {
        return Ok(0);
    };
    let parsed = plugin.engine.parse_for_player(uuid, text);
    reply_tab(inv, &format!("&3[TAB Parse] &7Input: &f{text}"))?;
    reply_tab(inv, &format!("&3[TAB Parse] &7Result: &r{parsed}"))?;
    Ok(1)
}

fn handle_group_set(
    plugin: &TabListPro,
    inv: &soulshale_plugin::Invocation<'_>,
    group: &str,
    prop: &str,
    value: Option<String>,
) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_GROUP)? {
        return Ok(0);
    }
    let prop_lc = prop.to_ascii_lowercase();
    if !VALID_PROPERTIES.contains(&prop_lc.as_str()) {
        reply_tab(
            inv,
            &format!(
                "&cUnknown property '{prop}'. Valid: {}",
                VALID_PROPERTIES.join(", ")
            ),
        )?;
        return Ok(0);
    }
    let bundle = plugin.engine.bundle();
    plugin
        .engine
        .set_group_property(group, &prop_lc, value.clone())?;
    let msg = match value {
        Some(v) => bundle
            .state
            .messages
            .group_value_assigned
            .replace("%property%", &prop_lc)
            .replace("%value%", &v)
            .replace("%group%", group),
        None => bundle
            .state
            .messages
            .group_value_removed
            .replace("%property%", &prop_lc)
            .replace("%group%", group),
    };
    reply_tab(inv, &msg)?;
    Ok(1)
}

fn handle_group_remove(
    plugin: &TabListPro,
    inv: &soulshale_plugin::Invocation<'_>,
    group: &str,
) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_GROUP)? {
        return Ok(0);
    }
    let bundle = plugin.engine.bundle();
    plugin.engine.remove_group(group)?;
    let msg = bundle
        .state
        .messages
        .group_data_removed
        .replace("%group%", group);
    reply_tab(inv, &msg)?;
    Ok(1)
}

fn handle_player_set(
    plugin: &TabListPro,
    inv: &soulshale_plugin::Invocation<'_>,
    player: &str,
    prop: &str,
    value: Option<String>,
) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_PLAYER)? {
        return Ok(0);
    }
    let prop_lc = prop.to_ascii_lowercase();
    if !VALID_PROPERTIES.contains(&prop_lc.as_str()) {
        reply_tab(
            inv,
            &format!(
                "&cUnknown property '{prop}'. Valid: {}",
                VALID_PROPERTIES.join(", ")
            ),
        )?;
        return Ok(0);
    }
    let bundle = plugin.engine.bundle();
    plugin
        .engine
        .set_user_property(player, &prop_lc, value.clone())?;
    let msg = match value {
        Some(v) => bundle
            .state
            .messages
            .user_value_assigned
            .replace("%property%", &prop_lc)
            .replace("%value%", &v)
            .replace("%player%", player),
        None => bundle
            .state
            .messages
            .user_value_removed
            .replace("%property%", &prop_lc)
            .replace("%player%", player),
    };
    reply_tab(inv, &msg)?;
    Ok(1)
}

fn handle_player_remove(
    plugin: &TabListPro,
    inv: &soulshale_plugin::Invocation<'_>,
    player: &str,
) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_PLAYER)? {
        return Ok(0);
    }
    let bundle = plugin.engine.bundle();
    plugin.engine.remove_user(player)?;
    let msg = bundle
        .state
        .messages
        .user_data_removed
        .replace("%player%", player);
    reply_tab(inv, &msg)?;
    Ok(1)
}

fn handle_scoreboard_toggle(
    plugin: &TabListPro,
    inv: &soulshale_plugin::Invocation<'_>,
    mode: ToggleMode,
    target: Option<&str>,
) -> Result<i32> {
    let required = if target.is_some() {
        PERM_SB_TOGGLE_OTHER
    } else {
        PERM_SB_TOGGLE
    };
    if !check_perm(plugin, inv, required)? {
        return Ok(0);
    }
    let bundle = plugin.engine.bundle();
    if !bundle.state.config.scoreboard.enabled {
        reply_tab(inv, &bundle.state.messages.scoreboard_feature_not_enabled)?;
        return Ok(0);
    }
    let Some(uuid) = resolve_target_uuid(plugin, inv, target)? else {
        return Ok(0);
    };
    let visible = plugin.engine.set_scoreboard_visibility(uuid, mode);
    let msg = if visible {
        &bundle.state.messages.scoreboard_toggle_on
    } else {
        &bundle.state.messages.scoreboard_toggle_off
    };
    reply_tab(inv, msg)?;
    Ok(1)
}

fn handle_scoreboard_show(
    plugin: &TabListPro,
    inv: &soulshale_plugin::Invocation<'_>,
    name: &str,
    target: Option<&str>,
) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_SB_SHOW)? {
        return Ok(0);
    }
    let bundle = plugin.engine.bundle();
    if !bundle.state.config.scoreboard.enabled {
        reply_tab(inv, &bundle.state.messages.scoreboard_feature_not_enabled)?;
        return Ok(0);
    }
    let Some(uuid) = resolve_target_uuid(plugin, inv, target)? else {
        return Ok(0);
    };
    if !plugin.engine.force_scoreboard(uuid, name) {
        let msg = bundle
            .state
            .messages
            .scoreboard_not_found
            .replace("%name%", name);
        reply_tab(inv, &msg)?;
        return Ok(0);
    }
    reply_tab(inv, &format!("&aShowing scoreboard &e{name}&a."))?;
    Ok(1)
}

fn handle_bossbar_toggle(
    plugin: &TabListPro,
    inv: &soulshale_plugin::Invocation<'_>,
    mode: ToggleMode,
    target: Option<&str>,
) -> Result<i32> {
    let required = if target.is_some() {
        PERM_BB_TOGGLE_OTHER
    } else {
        PERM_BB_TOGGLE
    };
    if !check_perm(plugin, inv, required)? {
        return Ok(0);
    }
    let bundle = plugin.engine.bundle();
    if !bundle.state.config.bossbar.enabled {
        reply_tab(inv, &bundle.state.messages.bossbar_feature_not_enabled)?;
        return Ok(0);
    }
    let Some(uuid) = resolve_target_uuid(plugin, inv, target)? else {
        return Ok(0);
    };
    let visible = plugin.engine.set_bossbar_visibility(uuid, mode);
    let msg = if visible {
        &bundle.state.messages.bossbar_toggle_on
    } else {
        &bundle.state.messages.bossbar_toggle_off
    };
    reply_tab(inv, msg)?;
    Ok(1)
}

fn handle_debug(
    plugin: &TabListPro,
    inv: &soulshale_plugin::Invocation<'_>,
    target: Option<&str>,
) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_DEBUG)? {
        return Ok(0);
    }
    let bundle = plugin.engine.bundle();
    let cfg = &bundle.state.config;
    let status = format!(
        "&3&l=== TabListPro Debug ===\n\
         &7HeaderFooter: &f{} ({} designs) | &7TabNames: &f{} | &7Teams: &f{}\n\
         &7Scoreboard: &f{} ({} boards) | &7Bossbar: &f{} ({} bars) | &7Animations: &f{}\n\
         &7Period: &f{} ticks | &7Sorting: &f{}",
        cfg.header_footer.enabled,
        cfg.header_footer.designs.len(),
        cfg.tablist_name_formatting.enabled,
        cfg.scoreboard_teams.enabled,
        cfg.scoreboard.enabled,
        cfg.scoreboard.scoreboards.len(),
        cfg.bossbar.enabled,
        cfg.bossbar.bars.len(),
        bundle.state.animations.len(),
        plugin.engine.recommended_period_ticks(),
        cfg.scoreboard_teams.sorting_types.join(", "),
    );
    reply_tab(inv, &status)?;
    if let Some(t) = target {
        return handle_dump(plugin, inv, Some(t));
    }
    Ok(1)
}
