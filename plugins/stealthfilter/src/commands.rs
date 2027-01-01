//! Integrated StealthGuard 1.5.0 command suite, aliases, and permission nodes.
//!
//! Commands & aliases registered:
//! - `/hide` (`sg-hide`, `stealthhide`)
//! - `/blind` (`sg-blind`)
//! - `/show` (`sg-show`, `unhide`)
//! - `/unblind` (`sg-unblind`)
//! - `/hidelist` (`stealthlist`, `dsan`, `sg-hidelist`)
//! - `/hidemenu` (`stealthmenu`, `sg-menu`, `sg-gui`)
//! - `/trapsafety` (`ts`, `antigrieftrap`, `safetrap`, `sg-trapsafety`)

use std::sync::Arc;
use std::time::Duration;

use soulshale_plugin::prelude::*;

use crate::StealthFilter;
use crate::config::legacy_to_minimessage;
use crate::gui;
use crate::matrix::AbuseCheck;

/// Member personal stealth permission (`default: true`).
pub const PERM_USER: &str = "stealthfilter.user";
/// Member personal `/hide all` permission (`default: false`).
pub const PERM_USER_ALL: &str = "stealthfilter.user.all";
/// Full admin permission (`default: op`).
pub const PERM_ADMIN: &str = "stealthfilter.admin";
/// Bypass vision & immunity permission (`default: op`).
pub const PERM_BYPASS: &str = "stealthfilter.bypass";
/// Alias bypass vision permission (`default: op`).
pub const PERM_SEE: &str = "stealthfilter.see";
/// Admin `/hide` permission (`default: op`).
pub const PERM_CMD_HIDE: &str = "stealthfilter.command.hide";
/// Admin `/blind` permission (`default: op`).
pub const PERM_CMD_BLIND: &str = "stealthfilter.command.blind";
/// Admin `/show` permission (`default: op`).
pub const PERM_CMD_SHOW: &str = "stealthfilter.command.show";
/// Admin `/unblind` permission (`default: op`).
pub const PERM_CMD_UNBLIND: &str = "stealthfilter.command.unblind";
/// Admin `/hidelist` permission (`default: op`).
pub const PERM_CMD_HIDELIST: &str = "stealthfilter.command.hidelist";
/// Admin `/hidemenu` permission (`default: op`).
pub const PERM_CMD_HIDEMENU: &str = "stealthfilter.command.hidemenu";
/// Admin `/trapsafety` permission (`default: op`).
pub const PERM_CMD_TRAPSAFETY: &str = "stealthfilter.command.trapsafety";
/// Hot-reload permission (`default: op`).
pub const PERM_CMD_RELOAD: &str = "stealthfilter.command.reload";

type Cmd = Command<StealthFilter, soulshale_plugin::Concurrent>;

/// Registers all StealthGuard 1.5.0 permission nodes.
pub fn register_permissions(
    load: &mut Load<StealthFilter, soulshale_plugin::Concurrent>,
) -> Result<()> {
    load.permission(PERM_USER, PermissionDefault::True)?;
    load.permission(PERM_USER_ALL, PermissionDefault::False)?;
    load.permission(PERM_ADMIN, PermissionDefault::Op)?;
    load.permission(PERM_BYPASS, PermissionDefault::Op)?;
    load.permission(PERM_SEE, PermissionDefault::Op)?;
    load.permission(PERM_CMD_HIDE, PermissionDefault::Op)?;
    load.permission(PERM_CMD_BLIND, PermissionDefault::Op)?;
    load.permission(PERM_CMD_SHOW, PermissionDefault::Op)?;
    load.permission(PERM_CMD_UNBLIND, PermissionDefault::Op)?;
    load.permission(PERM_CMD_HIDELIST, PermissionDefault::Op)?;
    load.permission(PERM_CMD_HIDEMENU, PermissionDefault::Op)?;
    load.permission(PERM_CMD_TRAPSAFETY, PermissionDefault::Op)?;
    load.permission(PERM_CMD_RELOAD, PermissionDefault::Op)?;
    Ok(())
}

/// Registers every command and alias for `stealthfilter`.
pub fn register_commands(
    load: &mut Load<StealthFilter, soulshale_plugin::Concurrent>,
) -> Result<()> {
    for alias in ["sf", "stealthfilter", "hide", "sf-hide", "sg-hide", "stealthhide"] {
        load.command(build_hide_tree(alias))?;
    }
    for alias in ["blind", "sf-blind", "sg-blind"] {
        load.command(build_blind_tree(alias))?;
    }
    for alias in ["show", "sf-show", "sg-show", "unhide"] {
        load.command(build_show_tree(alias))?;
    }
    for alias in ["unblind", "sf-unblind", "sg-unblind"] {
        load.command(build_unblind_tree(alias))?;
    }
    for alias in ["hidelist", "stealthlist", "dsan", "sf-hidelist", "sg-hidelist"] {
        load.command(build_hidelist_tree(alias))?;
    }
    for alias in ["hidemenu", "stealthmenu", "sf-menu", "sg-menu", "sf-gui", "sg-gui"] {
        load.command(build_hidemenu_tree(alias))?;
    }
    for alias in [
        "trapsafety",
        "ts",
        "antigrieftrap",
        "safetrap",
        "sf-trapsafety",
        "sg-trapsafety",
    ] {
        load.command(build_trapsafety_tree(alias))?;
    }
    Ok(())
}

fn is_mutual_flag(s: &str) -> bool {
    matches!(
        s.to_ascii_lowercase().as_str(),
        "mutual" | "-m" | "--mutual" | "both" | "2way"
    )
}

fn sender_is_admin(inv: &soulshale_plugin::Invocation<'_>, specific_perm: &str) -> bool {
    match inv.sender() {
        soulshale_plugin::Sender::Console | soulshale_plugin::Sender::CommandBlock(_, _) => true,
        soulshale_plugin::Sender::Player(uuid) => {
            let p = Player::new(uuid);
            p.has_permission(PERM_ADMIN).unwrap_or(false)
                || p.has_permission(specific_perm).unwrap_or(false)
        }
        _ => false,
    }
}

fn sender_has_perm(inv: &soulshale_plugin::Invocation<'_>, perm: &str) -> bool {
    match inv.sender() {
        soulshale_plugin::Sender::Console | soulshale_plugin::Sender::CommandBlock(_, _) => true,
        soulshale_plugin::Sender::Player(uuid) => {
            let p = Player::new(uuid);
            p.has_permission(PERM_ADMIN).unwrap_or(false) || p.has_permission(perm).unwrap_or(false)
        }
        _ => false,
    }
}

fn reply_vis(plugin: &StealthFilter, inv: &soulshale_plugin::Invocation<'_>, body_mini: &str) -> Result<i32> {
    let prefix = legacy_to_minimessage(&plugin.config().messages.prefix.visibility);
    inv.reply(&Text::mini(&format!("{prefix}{body_mini}")))?;
    Ok(1)
}

fn reply_ts(plugin: &StealthFilter, inv: &soulshale_plugin::Invocation<'_>, body_mini: &str) -> Result<i32> {
    let prefix = legacy_to_minimessage(&plugin.config().messages.prefix.trap_safety);
    inv.reply(&Text::mini(&format!("{prefix}{body_mini}")))?;
    Ok(1)
}

fn suggest_players(plugin: &StealthFilter, include_all: bool) -> Vec<String> {
    let mut list: Vec<String> = plugin
        .matrix
        .online_players()
        .into_iter()
        .map(|(_, n)| n)
        .collect();
    list.sort();
    list.dedup();
    if include_all {
        list.push("all".to_owned());
    }
    list
}

fn build_hide_tree(root: &str) -> Cmd {
    Cmd::literal(root)
        .executes(|plugin, _ctx, inv| send_hide_help(plugin, inv))
        .then(Cmd::literal("help").executes(|plugin, _ctx, inv| send_hide_help(plugin, inv)))
        .then(Cmd::literal("toggle").executes(|plugin, _ctx, inv| {
            if !sender_is_admin(inv, PERM_CMD_HIDE) {
                return reply_vis(plugin, inv, &plugin.i18n.raw("errors.no_perm"));
            }
            let next = !plugin.matrix.is_enabled();
            plugin.matrix.set_enabled(next);
            plugin.matrix.schedule_sync_all(0);
            reply_vis(
                plugin,
                inv,
                &plugin.i18n.raw(if next {
                    "cmd.vis_enabled"
                } else {
                    "cmd.vis_disabled"
                }),
            )
        }))
        .then(Cmd::literal("bypass").executes(|plugin, ctx, inv| {
            let Ok(player) = inv.player() else {
                return reply_vis(plugin, inv, &plugin.i18n.raw("errors.only_player_bypass"));
            };
            if !sender_has_perm(inv, PERM_BYPASS) && !sender_has_perm(inv, PERM_SEE) {
                return reply_vis(plugin, inv, &plugin.i18n.raw("errors.no_perm"));
            }
            let on = plugin.matrix.toggle_bypass(player.uuid());
            plugin.matrix.sync_viewer_on_ctx(ctx, player.uuid());
            reply_vis(
                plugin,
                inv,
                &plugin.i18n.raw(if on {
                    "cmd.bypass_enabled"
                } else {
                    "cmd.bypass_disabled"
                }),
            )
        }))
        .then(Cmd::literal("clear").executes(|plugin, _ctx, inv| {
            if !sender_is_admin(inv, PERM_CMD_HIDE) {
                return reply_vis(plugin, inv, &plugin.i18n.raw("errors.no_perm"));
            }
            plugin.matrix.clear_all_rules();
            plugin.persist_and_sync_all();
            reply_vis(plugin, inv, &plugin.i18n.raw("cmd.cleared_all"))
        }))
        .then(Cmd::literal("applyall").executes(|plugin, _ctx, inv| {
            if !sender_is_admin(inv, PERM_CMD_HIDE) {
                return reply_vis(plugin, inv, &plugin.i18n.raw("errors.no_perm"));
            }
            plugin.matrix.schedule_sync_all(0);
            reply_vis(plugin, inv, &plugin.i18n.raw("cmd.applied_all"))
        }))
        .then(Cmd::literal("reload").executes(|plugin, _ctx, inv| {
            if !sender_has_perm(inv, PERM_CMD_RELOAD) {
                return reply_vis(plugin, inv, &plugin.i18n.raw("errors.no_perm"));
            }
            let warnings = plugin.reload_from_disk();
            let pairs = plugin.matrix.list_pairs().len().to_string();
            let all_hidden = plugin.matrix.list_all_hidden().len().to_string();
            let blind = plugin.matrix.list_blinded().len().to_string();
            let warns = warnings.len().to_string();
            reply_vis(
                plugin,
                inv,
                &plugin.i18n.get(
                    "cmd.reload_ok",
                    &[
                        ("pairs", &pairs),
                        ("all_hidden", &all_hidden),
                        ("blind", &blind),
                        ("warnings", &warns),
                    ],
                ),
            )
        }))
        .then(Cmd::literal("gui").executes(open_gui_cmd))
        .then(Cmd::literal("list").executes(|plugin, _ctx, inv| send_hidelist(plugin, inv)))
        .then(Cmd::literal("status").executes(|plugin, _ctx, inv| send_status(plugin, inv)))
        .then(
            Cmd::argument("target", ArgType::Word)
                .suggests(|plugin, _ctx, _req| Ok(suggest_players(plugin, true)))
                .executes(|plugin, _ctx, inv| handle_self_hide(plugin, inv))
                .then(
                    Cmd::argument("viewer", ArgType::Word)
                        .suggests(|plugin, _ctx, _req| Ok(suggest_players(plugin, true)))
                        .executes(|plugin, _ctx, inv| handle_admin_hide(plugin, inv, false))
                        .then(
                            Cmd::argument("flag", ArgType::Word)
                                .suggests(|_plugin, _ctx, _req| {
                                    Ok(vec!["mutual".to_owned(), "-m".to_owned()])
                                })
                                .executes(|plugin, _ctx, inv| {
                                    let mutual = inv
                                        .string("flag")
                                        .is_some_and(is_mutual_flag);
                                    handle_admin_hide(plugin, inv, mutual)
                                }),
                        ),
                ),
        )
}

fn build_blind_tree(root: &str) -> Cmd {
    Cmd::literal(root)
        .requires(PERM_CMD_BLIND)
        .executes(|plugin, _ctx, inv| reply_vis(plugin, inv, &plugin.i18n.raw("cmd.blind_usage")))
        .then(
            Cmd::argument("target", ArgType::Word)
                .suggests(|plugin, _ctx, _req| Ok(suggest_players(plugin, false)))
                .executes(|plugin, _ctx, inv| handle_blind(plugin, inv))
                .then(
                    Cmd::literal("all").executes(|plugin, _ctx, inv| handle_blind(plugin, inv)),
                ),
        )
}

fn build_show_tree(root: &str) -> Cmd {
    Cmd::literal(root)
        .executes(|plugin, _ctx, inv| reply_vis(plugin, inv, &plugin.i18n.raw("cmd.show_usage")))
        .then(
            Cmd::argument("arg1", ArgType::Word)
                .suggests(|plugin, _ctx, _req| Ok(suggest_players(plugin, true)))
                .executes(|plugin, _ctx, inv| handle_show_one_arg(plugin, inv))
                .then(
                    Cmd::argument("arg2", ArgType::Word)
                        .suggests(|plugin, _ctx, _req| Ok(suggest_players(plugin, true)))
                        .executes(|plugin, _ctx, inv| handle_show_two_args(plugin, inv)),
                ),
        )
}

fn build_unblind_tree(root: &str) -> Cmd {
    Cmd::literal(root)
        .requires(PERM_CMD_UNBLIND)
        .executes(|plugin, _ctx, inv| reply_vis(plugin, inv, &plugin.i18n.raw("cmd.unblind_usage")))
        .then(
            Cmd::argument("target", ArgType::Word)
                .suggests(|plugin, _ctx, _req| Ok(plugin.matrix.list_blinded()))
                .executes(|plugin, _ctx, inv| {
                    let Some(target) = inv.string("target") else {
                        return reply_vis(plugin, inv, &plugin.i18n.raw("errors.missing_player"));
                    };
                    if plugin.matrix.unblind_player(target) {
                        plugin.persist_and_sync_all();
                        reply_vis(
                            plugin,
                            inv,
                            &plugin.i18n.get("cmd.unblind_ok", &[("target", target)]),
                        )
                    } else {
                        reply_vis(
                            plugin,
                            inv,
                            &plugin
                                .i18n
                                .get("cmd.unblind_not_blinded", &[("target", target)]),
                        )
                    }
                }),
        )
}

fn build_hidelist_tree(root: &str) -> Cmd {
    Cmd::literal(root).executes(|plugin, _ctx, inv| {
        if !sender_is_admin(inv, PERM_CMD_HIDELIST) && !sender_has_perm(inv, PERM_USER) {
            return reply_vis(plugin, inv, &plugin.i18n.raw("errors.no_perm"));
        }
        send_hidelist(plugin, inv)
    })
}

fn build_hidemenu_tree(root: &str) -> Cmd {
    Cmd::literal(root).executes(open_gui_cmd)
}

fn build_trapsafety_tree(root: &str) -> Cmd {
    Cmd::literal(root)
        .requires(PERM_CMD_TRAPSAFETY)
        .executes(|plugin, _ctx, inv| send_trapsafety_help(plugin, inv))
        .then(Cmd::literal("help").executes(|plugin, _ctx, inv| send_trapsafety_help(plugin, inv)))
        .then(Cmd::literal("on").executes(|plugin, _ctx, inv| {
            plugin.trap_safety.set_enabled(true);
            reply_ts(plugin, inv, &plugin.i18n.raw("cmd.ts_enabled"))
        }))
        .then(Cmd::literal("off").executes(|plugin, _ctx, inv| {
            plugin.trap_safety.set_enabled(false);
            reply_ts(plugin, inv, &plugin.i18n.raw("cmd.ts_disabled"))
        }))
        .then(
            Cmd::literal("protectall")
                .executes(|plugin, _ctx, inv| {
                    let next = !plugin.trap_safety.is_protect_all();
                    plugin.trap_safety.set_protect_all(next);
                    let state = plugin.i18n.raw(if next {
                        "cmd.state_on"
                    } else {
                        "cmd.state_off"
                    });
                    reply_ts(
                        plugin,
                        inv,
                        &plugin
                            .i18n
                            .get("cmd.ts_protectall_state", &[("state", &state)]),
                    )
                })
                .then(Cmd::literal("on").executes(|plugin, _ctx, inv| {
                    plugin.trap_safety.set_protect_all(true);
                    reply_ts(plugin, inv, &plugin.i18n.raw("cmd.ts_protectall_enabled"))
                }))
                .then(Cmd::literal("off").executes(|plugin, _ctx, inv| {
                    plugin.trap_safety.set_protect_all(false);
                    reply_ts(plugin, inv, &plugin.i18n.raw("cmd.ts_protectall_disabled"))
                })),
        )
        .then(
            Cmd::literal("griefer")
                .then(
                    Cmd::literal("add").then(
                        Cmd::argument("player", ArgType::Word)
                            .suggests(|plugin, _ctx, _req| Ok(suggest_players(plugin, false)))
                            .executes(|plugin, _ctx, inv| {
                                let Some(name) = inv.string("player") else {
                                    return reply_ts(
                                        plugin,
                                        inv,
                                        &plugin.i18n.raw("errors.missing_player"),
                                    );
                                };
                                plugin.trap_safety.add_griefer(name);
                                plugin.persist_data();
                                reply_ts(
                                    plugin,
                                    inv,
                                    &plugin.i18n.get("cmd.ts_griefer_added", &[("name", name)]),
                                )
                            }),
                    ),
                )
                .then(
                    Cmd::literal("remove").then(
                        Cmd::argument("player", ArgType::Word)
                            .suggests(|plugin, _ctx, _req| {
                                Ok(plugin.trap_safety.export_data().griefers)
                            })
                            .executes(|plugin, _ctx, inv| {
                                let Some(name) = inv.string("player") else {
                                    return reply_ts(
                                        plugin,
                                        inv,
                                        &plugin.i18n.raw("errors.missing_player"),
                                    );
                                };
                                if plugin.trap_safety.remove_griefer(name) {
                                    plugin.persist_data();
                                    reply_ts(
                                        plugin,
                                        inv,
                                        &plugin
                                            .i18n
                                            .get("cmd.ts_griefer_removed", &[("name", name)]),
                                    )
                                } else {
                                    reply_ts(
                                        plugin,
                                        inv,
                                        &plugin
                                            .i18n
                                            .get("cmd.ts_griefer_not_found", &[("name", name)]),
                                    )
                                }
                            }),
                    ),
                ),
        )
        .then(
            Cmd::literal("protect")
                .then(
                    Cmd::literal("add").then(
                        Cmd::argument("player", ArgType::Word)
                            .suggests(|plugin, _ctx, _req| Ok(suggest_players(plugin, false)))
                            .executes(|plugin, _ctx, inv| {
                                let Some(name) = inv.string("player") else {
                                    return reply_ts(
                                        plugin,
                                        inv,
                                        &plugin.i18n.raw("errors.missing_player"),
                                    );
                                };
                                plugin.trap_safety.add_protected(name);
                                plugin.persist_data();
                                reply_ts(
                                    plugin,
                                    inv,
                                    &plugin.i18n.get("cmd.ts_protect_added", &[("name", name)]),
                                )
                            }),
                    ),
                )
                .then(
                    Cmd::literal("remove").then(
                        Cmd::argument("player", ArgType::Word)
                            .suggests(|plugin, _ctx, _req| {
                                Ok(plugin.trap_safety.export_data().protected)
                            })
                            .executes(|plugin, _ctx, inv| {
                                let Some(name) = inv.string("player") else {
                                    return reply_ts(
                                        plugin,
                                        inv,
                                        &plugin.i18n.raw("errors.missing_player"),
                                    );
                                };
                                if plugin.trap_safety.remove_protected(name) {
                                    plugin.persist_data();
                                    reply_ts(
                                        plugin,
                                        inv,
                                        &plugin
                                            .i18n
                                            .get("cmd.ts_protect_removed", &[("name", name)]),
                                    )
                                } else {
                                    reply_ts(
                                        plugin,
                                        inv,
                                        &plugin
                                            .i18n
                                            .get("cmd.ts_protect_not_found", &[("name", name)]),
                                    )
                                }
                            }),
                    ),
                ),
        )
        .then(Cmd::literal("cleanghosts").executes(|plugin, _ctx, inv| {
            let removed = plugin
                .trap_safety
                .clean_stale_hazards(Duration::from_secs(300))
                .to_string();
            reply_ts(
                plugin,
                inv,
                &plugin.i18n.get("cmd.ts_cleaned", &[("count", &removed)]),
            )
        }))
        .then(Cmd::literal("cleardata").executes(|plugin, _ctx, inv| {
            let removed = plugin.trap_safety.clear_hazards().to_string();
            reply_ts(
                plugin,
                inv,
                &plugin.i18n.get("cmd.ts_cleared", &[("count", &removed)]),
            )
        }))
        .then(Cmd::literal("list").executes(|plugin, _ctx, inv| {
            let ts = plugin.trap_safety.export_data();
            let none = plugin.i18n.raw("cmd.list_none");
            let griefers = if ts.griefers.is_empty() {
                none.clone()
            } else {
                ts.griefers.join(", ")
            };
            let protected = if ts.protected.is_empty() {
                none
            } else {
                ts.protected.join(", ")
            };
            let enabled = plugin.trap_safety.is_enabled().to_string();
            let protect_all = plugin.trap_safety.is_protect_all().to_string();
            let hazards = plugin.trap_safety.hazard_count().to_string();
            reply_ts(
                plugin,
                inv,
                &plugin.i18n.get(
                    "cmd.ts_list",
                    &[
                        ("enabled", &enabled),
                        ("protect_all", &protect_all),
                        ("hazards", &hazards),
                        ("griefers", &griefers),
                        ("protected", &protected),
                    ],
                ),
            )
        }))
}

fn handle_self_hide(plugin: &StealthFilter, inv: &soulshale_plugin::Invocation<'_>) -> Result<i32> {
    let Ok(player) = inv.player() else {
        return reply_vis(plugin, inv, &plugin.i18n.raw("cmd.hide_console_usage"));
    };
    let is_admin = sender_is_admin(inv, PERM_CMD_HIDE);
    if !is_admin && !sender_has_perm(inv, PERM_USER) {
        return reply_vis(plugin, inv, &plugin.i18n.raw("errors.no_perm"));
    }
    let Some(target) = inv.string("target") else {
        return send_hide_help(plugin, inv);
    };
    let me = plugin
        .matrix
        .name_for_uuid(player.uuid())
        .or_else(|| player.name().ok())
        .unwrap_or_else(|| "Player".to_owned());

    if target.eq_ignore_ascii_case("all") {
        if !is_admin && !sender_has_perm(inv, PERM_USER_ALL) {
            return reply_vis(plugin, inv, &plugin.i18n.raw("errors.need_user_all"));
        }
        if !is_admin {
            let cfg = plugin.config();
            match plugin
                .matrix
                .check_personal_hide_abuse(player.uuid(), &me, &cfg, true)
            {
                AbuseCheck::Allowed => {}
                AbuseCheck::Cooldown(s) => {
                    let s_str = s.to_string();
                    return reply_vis(
                        plugin,
                        inv,
                        &plugin.i18n.get("errors.cooldown", &[("secs", &s_str)]),
                    );
                }
                AbuseCheck::CombatTagged(s) => {
                    let s_str = s.to_string();
                    return reply_vis(
                        plugin,
                        inv,
                        &plugin.i18n.get("errors.combat_tagged", &[("secs", &s_str)]),
                    );
                }
                AbuseCheck::MaxSelfHidesReached(m) => {
                    let m_str = m.to_string();
                    return reply_vis(
                        plugin,
                        inv,
                        &plugin
                            .i18n
                            .get("errors.max_self_hides", &[("max", &m_str)]),
                    );
                }
            }
            plugin.matrix.stamp_personal_command(player.uuid());
        }
        plugin.matrix.hide_from_all(&me);
        plugin.persist_and_sync_player(player.uuid());
        return reply_vis(plugin, inv, &plugin.i18n.raw("cmd.hide_self_all"));
    }

    if target.eq_ignore_ascii_case(&me) {
        return reply_vis(plugin, inv, &plugin.i18n.raw("errors.cannot_hide_self"));
    }

    if !is_admin {
        let cfg = plugin.config();
        match plugin
            .matrix
            .check_personal_hide_abuse(player.uuid(), &me, &cfg, true)
        {
            AbuseCheck::Allowed => {}
            AbuseCheck::Cooldown(s) => {
                let s_str = s.to_string();
                return reply_vis(
                    plugin,
                    inv,
                    &plugin.i18n.get("errors.cooldown", &[("secs", &s_str)]),
                );
            }
            AbuseCheck::CombatTagged(s) => {
                let s_str = s.to_string();
                return reply_vis(
                    plugin,
                    inv,
                    &plugin.i18n.get("errors.combat_tagged", &[("secs", &s_str)]),
                );
            }
            AbuseCheck::MaxSelfHidesReached(m) => {
                let m_str = m.to_string();
                return reply_vis(
                    plugin,
                    inv,
                    &plugin
                        .i18n
                        .get("errors.max_self_hides", &[("max", &m_str)]),
                );
            }
        }
        plugin.matrix.stamp_personal_command(player.uuid());
    }

    plugin.matrix.hide_pair(&me, target);
    plugin.persist_and_sync_player(player.uuid());
    reply_vis(
        plugin,
        inv,
        &plugin.i18n.get("cmd.hide_self_target", &[("target", target)]),
    )
}

fn handle_admin_hide(
    plugin: &StealthFilter,
    inv: &soulshale_plugin::Invocation<'_>,
    mutual: bool,
) -> Result<i32> {
    if !sender_is_admin(inv, PERM_CMD_HIDE) {
        return reply_vis(plugin, inv, &plugin.i18n.raw("errors.no_perm"));
    }
    let (Some(player_a), Some(player_b)) = (inv.string("target"), inv.string("viewer")) else {
        return reply_vis(plugin, inv, &plugin.i18n.raw("cmd.hide_admin_usage"));
    };

    if player_b.eq_ignore_ascii_case("all") {
        plugin.matrix.hide_from_all(player_a);
        plugin.persist_and_sync_all();
        return reply_vis(
            plugin,
            inv,
            &plugin.i18n.get("cmd.hide_admin_all", &[("target", player_a)]),
        );
    }

    if player_a.eq_ignore_ascii_case(player_b) {
        return reply_vis(
            plugin,
            inv,
            &plugin.i18n.raw("errors.cannot_hide_player_self"),
        );
    }

    plugin.matrix.hide_pair(player_a, player_b);
    if mutual {
        plugin.matrix.hide_pair(player_b, player_a);
    }
    plugin.persist_and_sync_all();
    if mutual {
        reply_vis(
            plugin,
            inv,
            &plugin.i18n.get(
                "cmd.hide_admin_mutual",
                &[("target", player_a), ("viewer", player_b)],
            ),
        )
    } else {
        reply_vis(
            plugin,
            inv,
            &plugin.i18n.get(
                "cmd.hide_admin_pair",
                &[("target", player_a), ("viewer", player_b)],
            ),
        )
    }
}

fn handle_blind(plugin: &StealthFilter, inv: &soulshale_plugin::Invocation<'_>) -> Result<i32> {
    let Some(target) = inv.string("target") else {
        return reply_vis(plugin, inv, &plugin.i18n.raw("cmd.blind_usage"));
    };
    plugin.matrix.blind_player(target);
    plugin.persist_and_sync_all();
    reply_vis(
        plugin,
        inv,
        &plugin.i18n.get("cmd.blind_ok", &[("target", target)]),
    )
}

fn handle_show_one_arg(plugin: &StealthFilter, inv: &soulshale_plugin::Invocation<'_>) -> Result<i32> {
    let Some(arg1) = inv.string("arg1") else {
        return reply_vis(plugin, inv, &plugin.i18n.raw("cmd.show_usage_short"));
    };
    let is_admin = sender_is_admin(inv, PERM_CMD_SHOW);
    if !is_admin && !sender_has_perm(inv, PERM_USER) {
        return reply_vis(plugin, inv, &plugin.i18n.raw("errors.no_perm"));
    }

    if let Ok(player) = inv.player() {
        let me = plugin
            .matrix
            .name_for_uuid(player.uuid())
            .or_else(|| player.name().ok())
            .unwrap_or_else(|| "Player".to_owned());

        if arg1.eq_ignore_ascii_case("all") {
            plugin.matrix.show_to_all(&me);
            plugin.persist_and_sync_player(player.uuid());
            return reply_vis(plugin, inv, &plugin.i18n.raw("cmd.show_self_all"));
        }
        if plugin.matrix.show_pair(&me, arg1) {
            plugin.persist_and_sync_player(player.uuid());
            return reply_vis(
                plugin,
                inv,
                &plugin.i18n.get("cmd.show_self_target", &[("target", arg1)]),
            );
        }
        if is_admin && plugin.matrix.show_to_all(arg1) {
            plugin.persist_and_sync_all();
            return reply_vis(
                plugin,
                inv,
                &plugin.i18n.get("cmd.show_revealed_all", &[("target", arg1)]),
            );
        }
        return reply_vis(
            plugin,
            inv,
            &plugin.i18n.get("cmd.show_not_found", &[("target", arg1)]),
        );
    }

    // Console `/show <playerA>` -> reveal to all.
    plugin.matrix.show_to_all(arg1);
    plugin.persist_and_sync_all();
    reply_vis(
        plugin,
        inv,
        &plugin.i18n.get("cmd.show_revealed_all", &[("target", arg1)]),
    )
}

fn handle_show_two_args(plugin: &StealthFilter, inv: &soulshale_plugin::Invocation<'_>) -> Result<i32> {
    if !sender_is_admin(inv, PERM_CMD_SHOW) {
        return reply_vis(plugin, inv, &plugin.i18n.raw("errors.no_perm"));
    }
    let (Some(player_a), Some(player_b)) = (inv.string("arg1"), inv.string("arg2")) else {
        return reply_vis(plugin, inv, &plugin.i18n.raw("cmd.show_usage_two"));
    };
    if player_b.eq_ignore_ascii_case("all") {
        plugin.matrix.show_to_all(player_a);
        plugin.persist_and_sync_all();
        return reply_vis(
            plugin,
            inv,
            &plugin.i18n.get("cmd.show_admin_all", &[("target", player_a)]),
        );
    }
    plugin.matrix.show_pair(player_a, player_b);
    plugin.persist_and_sync_all();
    reply_vis(
        plugin,
        inv,
        &plugin.i18n.get(
            "cmd.show_admin_pair",
            &[("target", player_a), ("viewer", player_b)],
        ),
    )
}

fn open_gui_cmd(
    plugin: &StealthFilter,
    _ctx: &Ctx<'_>,
    inv: &soulshale_plugin::Invocation<'_>,
) -> Result<i32> {
    let Ok(player) = inv.player() else {
        return reply_vis(plugin, inv, &plugin.i18n.raw("errors.only_player_gui"));
    };
    if !sender_is_admin(inv, PERM_CMD_HIDEMENU) && !sender_has_perm(inv, PERM_USER) {
        return reply_vis(plugin, inv, &plugin.i18n.raw("errors.no_perm"));
    }
    let uuid = player.uuid();
    let matrix = Arc::clone(&plugin.matrix);
    let gui_menus = Arc::clone(&plugin.gui_menus);
    let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
        gui::open_for_player(&matrix, &gui_menus, pctx, uuid)
    });
    Ok(1)
}

fn send_hidelist(plugin: &StealthFilter, inv: &soulshale_plugin::Invocation<'_>) -> Result<i32> {
    let cfg = plugin.config();
    let bar = legacy_to_minimessage(&cfg.messages.bar);
    let pairs = plugin.matrix.list_pairs();
    let all_hidden = plugin.matrix.list_all_hidden();
    let blinded = plugin.matrix.list_blinded();

    let mut out = plugin.i18n.get("cmd.hidelist_header", &[("bar", &bar)]);
    if all_hidden.is_empty() {
        out.push_str(&plugin.i18n.raw("cmd.hidelist_all_empty"));
    } else {
        let joined = all_hidden.join(", ");
        out.push_str(&plugin.i18n.get("cmd.hidelist_all", &[("list", &joined)]));
    }
    if blinded.is_empty() {
        out.push_str(&plugin.i18n.raw("cmd.hidelist_blind_empty"));
    } else {
        let joined = blinded.join(", ");
        out.push_str(&plugin.i18n.get("cmd.hidelist_blind", &[("list", &joined)]));
    }
    if pairs.is_empty() {
        out.push_str(&plugin.i18n.raw("cmd.hidelist_pairs_empty"));
    } else {
        let count_s = pairs.len().to_string();
        out.push_str(
            &plugin
                .i18n
                .get("cmd.hidelist_pairs_header", &[("count", &count_s)]),
        );
        for p in &pairs {
            out.push_str(&plugin.i18n.get(
                "cmd.hidelist_pair_entry",
                &[("target", &p.target), ("viewer", &p.viewer)],
            ));
        }
    }
    out.push_str(&bar);
    inv.reply(&Text::mini(&out))?;
    Ok(1)
}

fn send_status(plugin: &StealthFilter, inv: &soulshale_plugin::Invocation<'_>) -> Result<i32> {
    let cfg = plugin.config();
    let proto = &cfg.visibility.protocol;
    let enabled = plugin.matrix.is_enabled().to_string();
    let pairs = plugin.matrix.list_pairs().len().to_string();
    let all_hidden = plugin.matrix.list_all_hidden().len().to_string();
    let blind = plugin.matrix.list_blinded().len().to_string();
    let sound = proto.sound_suppression.to_string();
    let sound_r = proto.sound_radius.to_string();
    let particle = proto.particle_suppression.to_string();
    let particle_r = proto.particle_radius.to_string();
    let entity = proto.entity_suppression.to_string();
    let tablist = proto.tablist_suppression.to_string();
    let ts_enabled = plugin.trap_safety.is_enabled().to_string();
    let ts_protect_all = plugin.trap_safety.is_protect_all().to_string();
    let hazards = plugin.trap_safety.hazard_count().to_string();
    reply_vis(
        plugin,
        inv,
        &plugin.i18n.get(
            "cmd.status",
            &[
                ("version", env!("CARGO_PKG_VERSION")),
                ("enabled", &enabled),
                ("pairs", &pairs),
                ("all_hidden", &all_hidden),
                ("blind", &blind),
                ("sound", &sound),
                ("sound_r", &sound_r),
                ("particle", &particle),
                ("particle_r", &particle_r),
                ("entity", &entity),
                ("tablist", &tablist),
                ("ts_enabled", &ts_enabled),
                ("ts_protect_all", &ts_protect_all),
                ("hazards", &hazards),
            ],
        ),
    )
}

fn send_hide_help(plugin: &StealthFilter, inv: &soulshale_plugin::Invocation<'_>) -> Result<i32> {
    let is_admin = sender_is_admin(inv, PERM_CMD_HIDE);
    reply_vis(
        plugin,
        inv,
        &plugin.i18n.raw(if is_admin { "help.admin" } else { "help.user" }),
    )
}

fn send_trapsafety_help(
    plugin: &StealthFilter,
    inv: &soulshale_plugin::Invocation<'_>,
) -> Result<i32> {
    reply_ts(plugin, inv, &plugin.i18n.raw("help.trapsafety"))
}
