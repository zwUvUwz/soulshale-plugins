//! Command suite and permission matrix matching `PvPManager-4.1.71`:
//! - `/pvp [on|off|status|<player>]`
//! - `/pvpinfo [player]`
//! - `/pvpstatus [player]`
//! - `/newbie [disable|check|add|remove]`
//! - `/pvptag [player]`
//! - `/pvpoverride`
//! - `/pvplist`
//! - `/pm` (`/pvpmanager`: `reload`, `status`, `version`, `cleanup`, `world <world> <on|off|none>`)

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Invocation, Sender};

use crate::PvPControl;
use crate::config::{MessageTarget, colorize_legacy, format_duration_secs};
use crate::engine::{PvpEngine, ToggleOutcome, now_ms};
use crate::storage::ForcePvp;

/// Permission: base user commands.
pub const PERM_USER: &str = "pvpmanager.user";
/// Permission: toggle own PvP status.
pub const PERM_STATUS_CHANGE: &str = "pvpmanager.pvpstatus.change";
/// Permission: exempt from anti-combat-log punishment.
pub const PERM_NOCOMBATLOG: &str = "pvpmanager.nocombatlog";
/// Permission: wildcard exemptions.
pub const PERM_EXEMPT_ALL: &str = "pvpmanager.exempt.*";
/// Permission: exempt from PvP toggle cooldown.
pub const PERM_EXEMPT_COOLDOWN: &str = "pvpmanager.exempt.cooldown";
/// Permission: exempt from combat tagging.
pub const PERM_EXEMPT_TAG: &str = "pvpmanager.exempt.tag";
/// Permission: exempt from combat command blocking.
pub const PERM_EXEMPT_BLOCKCMD: &str = "pvpmanager.exempt.blockcmd";
/// Permission: grant temporary PvP protection.
pub const PERM_GRANT: &str = "pvpmanager.command.pvpgrant";
/// Permission: ungrant temporary PvP protection.
pub const PERM_UNGRANT: &str = "pvpmanager.command.pvpungrant";
/// Permission: toggle global server PvP.
pub const PERM_GLOBAL: &str = "pvpmanager.command.pvpglobal";
/// Permission: untag players from combat.
pub const PERM_UNTAG: &str = "pvpmanager.command.untag";
/// Permission: broadcast announce messages.
pub const PERM_ANNOUNCE: &str = "pvpmanager.command.announce";
/// Permission: fill empty bowls with soup.
pub const PERM_SOUP: &str = "pvpmanager.command.soup";
/// Permission: admin commands.
pub const PERM_ADMIN: &str = "pvpmanager.admin";
/// Permission: reload configuration.
pub const PERM_RELOAD: &str = "pvpmanager.reload";

type Cmd = Command<PvPControl, soulshale_plugin::Concurrent>;
type CmdHandler = fn(&PvPControl, &Ctx<'_>, &Invocation<'_>) -> Result<i32>;

/// Registers all `pvpmanager.*` permissions.
pub fn register_permissions(
    load: &mut Load<PvPControl, soulshale_plugin::Concurrent>,
) -> Result<()> {
    load.permission(PERM_USER, PermissionDefault::True)?;
    load.permission(PERM_STATUS_CHANGE, PermissionDefault::True)?;
    load.permission(PERM_NOCOMBATLOG, PermissionDefault::Op)?;
    load.permission(PERM_EXEMPT_ALL, PermissionDefault::Op)?;
    load.permission(PERM_EXEMPT_COOLDOWN, PermissionDefault::Op)?;
    load.permission(PERM_EXEMPT_TAG, PermissionDefault::Op)?;
    load.permission(PERM_EXEMPT_BLOCKCMD, PermissionDefault::Op)?;
    load.permission(PERM_GRANT, PermissionDefault::Op)?;
    load.permission(PERM_UNGRANT, PermissionDefault::Op)?;
    load.permission(PERM_GLOBAL, PermissionDefault::Op)?;
    load.permission(PERM_UNTAG, PermissionDefault::Op)?;
    load.permission(PERM_ANNOUNCE, PermissionDefault::Op)?;
    load.permission(PERM_SOUP, PermissionDefault::Op)?;
    load.permission(PERM_ADMIN, PermissionDefault::Op)?;
    load.permission(PERM_RELOAD, PermissionDefault::Op)?;
    Ok(())
}

/// Registers every `pvpcontrol` command and alias.
pub fn register_commands(load: &mut Load<PvPControl, soulshale_plugin::Concurrent>) -> Result<()> {
    let defs: &[(&str, CmdHandler)] = &[
        ("pvp", cmd_pvp),
        ("togglepvp", cmd_pvp),
        ("pvptoggle", cmd_pvp),
        ("pvpinfo", cmd_pvpinfo),
        ("pvpstatus", cmd_pvpstatus),
        ("newbie", cmd_newbie),
        ("grace", cmd_newbie),
        ("pvptag", cmd_pvptag),
        ("combattag", cmd_pvptag),
        ("untag", cmd_untag),
        ("pvpoverride", cmd_pvpoverride),
        ("pvpo", cmd_pvpoverride),
        ("pvplist", cmd_pvplist),
        ("listpvp", cmd_pvplist),
        ("pvpgrant", cmd_pvpgrant),
        ("pvptemp", cmd_pvpgrant),
        ("pvpungrant", cmd_pvpungrant),
        ("pvpuntemp", cmd_pvpungrant),
        ("pvpglobal", cmd_pvpglobal),
        ("announce", cmd_announce),
        ("soup", cmd_soup),
        ("pvpc", cmd_pm),
        ("pvpcontrol", cmd_pm),
        ("pvpmanager", cmd_pm),
        ("pmr", cmd_pm),
        ("pvpm", cmd_pm),
    ];

    for (name, handler) in defs {
        let h = *handler;
        let tree = Cmd::literal(name)
            .executes(h)
            .then(
                Cmd::argument("args", ArgType::GreedyString)
                    .suggests(|_plugin, _ctx, req| Ok(suggest_subcommands(req.remaining())))
                    .executes(h),
            );
        if let Err(err) = load.command(tree) {
            soulshale_plugin::warn!("pvpcontrol: command '/{name}' skipped: {err}");
        }
    }
    Ok(())
}

/// Simple tab completion suggestions.
#[must_use]
pub fn suggest_subcommands(remaining: &str) -> Vec<String> {
    let prefix = remaining.trim().to_ascii_lowercase();
    let all = [
        "on", "off", "status", "disable", "check", "add", "remove", "reload", "version",
        "cleanup", "world",
    ];
    all.iter()
        .filter(|s| s.starts_with(&prefix))
        .map(|s| (*s).to_owned())
        .collect()
}

/// Sends a formatted `messages.properties` entry to a command sender.
pub fn send_msg(
    engine: &PvpEngine,
    sender: Option<Uuid>,
    inv: Option<&Invocation<'_>>,
    key: &str,
    repls: &[(&str, &str)],
) {
    let msgs = engine.messages();
    let Some(fm) = msgs.format(key, repls) else {
        return;
    };
    let rendered = colorize_legacy(&fm.text);
    if let Some(uuid) = sender {
        let player = Player::new(uuid);
        match fm.target {
            MessageTarget::ActionBar => {
                let _ = player.action_bar(Text::legacy(&rendered));
            }
            MessageTarget::Chat => {
                let _ = player.send(Text::legacy(&rendered));
            }
        }
    } else if let Some(inv) = inv {
        let _ = inv.reply(&Text::legacy(&rendered));
    }
}

fn reply_raw(inv: &Invocation<'_>, text: &str) {
    let _ = inv.reply(&Text::legacy(&colorize_legacy(text)));
}

fn sender_uuid(inv: &Invocation<'_>) -> Option<Uuid> {
    match inv.sender() {
        Sender::Player(p) => Some(p),
        _ => None,
    }
}

fn has_perm(player: Uuid, node: &str) -> bool {
    let p = Player::new(player);
    p.has_permission(node).unwrap_or(false)
        || p.has_permission(PERM_ADMIN).unwrap_or(false)
}

fn has_exempt(player: Uuid, node: &str) -> bool {
    let p = Player::new(player);
    p.has_permission(node).unwrap_or(false)
        || p.has_permission(PERM_EXEMPT_ALL).unwrap_or(false)
        || p.has_permission(PERM_ADMIN).unwrap_or(false)
}

fn args_vec(inv: &Invocation<'_>) -> Vec<String> {
    inv.string("args")
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

fn cmd_pvp(plugin: &PvPControl, ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let args = args_vec(inv);
    let sender = sender_uuid(inv);
    let now = now_ms();

    let first = args.first().map(|s| s.to_ascii_lowercase());
    match first.as_deref() {
        None => {
            let Some(uuid) = sender else {
                send_msg(&plugin.engine, None, Some(inv), "Error_Not_Player", &[]);
                return Ok(0);
            };
            if !has_perm(uuid, PERM_STATUS_CHANGE) {
                send_msg(&plugin.engine, Some(uuid), Some(inv), "Error_Permission", &[]);
                return Ok(0);
            }
            apply_toggle(&plugin.engine, uuid, None, now, inv);
        }
        Some("on" | "true" | "enable") => {
            let Some(uuid) = sender else {
                send_msg(&plugin.engine, None, Some(inv), "Error_Not_Player", &[]);
                return Ok(0);
            };
            if !has_perm(uuid, PERM_STATUS_CHANGE) {
                send_msg(&plugin.engine, Some(uuid), Some(inv), "Error_Permission", &[]);
                return Ok(0);
            }
            apply_toggle(&plugin.engine, uuid, Some(true), now, inv);
        }
        Some("off" | "false" | "disable") => {
            let Some(uuid) = sender else {
                send_msg(&plugin.engine, None, Some(inv), "Error_Not_Player", &[]);
                return Ok(0);
            };
            if !has_perm(uuid, PERM_STATUS_CHANGE) {
                send_msg(&plugin.engine, Some(uuid), Some(inv), "Error_Permission", &[]);
                return Ok(0);
            }
            apply_toggle(&plugin.engine, uuid, Some(false), now, inv);
        }
        Some("status") => {
            return cmd_pvpstatus(plugin, ctx, inv);
        }
        Some(target_name) => {
            if let Some(uuid) = sender
                && !has_perm(uuid, PERM_ADMIN)
            {
                send_msg(&plugin.engine, Some(uuid), Some(inv), "Error_Permission", &[]);
                return Ok(0);
            }
            let Some(prof) = plugin.engine.find_profile_by_name(target_name) else {
                send_msg(
                    &plugin.engine,
                    sender,
                    Some(inv),
                    "Error_Player_Not_Found",
                    &[("player", target_name)],
                );
                return Ok(0);
            };
            let desired = args.get(1).and_then(|s| match s.to_ascii_lowercase().as_str() {
                "on" | "true" | "enable" => Some(true),
                "off" | "false" | "disable" => Some(false),
                _ => None,
            });
            let outcome = plugin.engine.toggle_pvp(prof.uuid, desired, now, true);
            let state_str = match outcome {
                ToggleOutcome::Changed(true) | ToggleOutcome::Already(true) => "Enabled",
                ToggleOutcome::Changed(false) | ToggleOutcome::Already(false) => "Disabled",
                ToggleOutcome::WorldForceOn => "Forced ON by world",
                ToggleOutcome::WorldForceOff => "Forced OFF by world",
                ToggleOutcome::Cooldown(_) => "Cooldown",
            };
            reply_raw(
                inv,
                &format!(
                    "{} &aPvP state for &f{} &aset to &f{state_str}",
                    plugin.engine.messages().prefix(),
                    prof.row.name
                ),
            );
        }
    }
    Ok(1)
}

fn apply_toggle(
    engine: &PvpEngine,
    uuid: Uuid,
    desired: Option<bool>,
    now_ms: i64,
    inv: &Invocation<'_>,
) {
    let bypass = has_exempt(uuid, PERM_EXEMPT_COOLDOWN);
    match engine.toggle_pvp(uuid, desired, now_ms, bypass) {
        ToggleOutcome::Changed(true) => {
            send_msg(engine, Some(uuid), Some(inv), "PvP_Enabled", &[]);
        }
        ToggleOutcome::Changed(false) => {
            send_msg(engine, Some(uuid), Some(inv), "PvP_Disabled", &[]);
        }
        ToggleOutcome::Already(true) => {
            send_msg(engine, Some(uuid), Some(inv), "PvPToggle_Already_Enabled", &[]);
        }
        ToggleOutcome::Already(false) => {
            send_msg(engine, Some(uuid), Some(inv), "PvPToggle_Already_Disabled", &[]);
        }
        ToggleOutcome::Cooldown(rem) => {
            let t = format_duration_secs(rem);
            send_msg(
                engine,
                Some(uuid),
                Some(inv),
                "Error_PvP_Cooldown",
                &[("time", &t)],
            );
        }
        ToggleOutcome::WorldForceOn => {
            send_msg(engine, Some(uuid), Some(inv), "Error_PvPToggle_ForcePvP", &[]);
        }
        ToggleOutcome::WorldForceOff => {
            send_msg(engine, Some(uuid), Some(inv), "Error_PvPToggle_NoPvP", &[]);
        }
    }
}

fn cmd_pvpstatus(plugin: &PvPControl, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let args = args_vec(inv);
    let sender = sender_uuid(inv);
    let target_arg = if args
        .first()
        .is_some_and(|a| a.eq_ignore_ascii_case("status"))
    {
        args.get(1)
    } else {
        args.first()
    };

    if let Some(name) = target_arg {
        let Some(prof) = plugin.engine.find_profile_by_name(name) else {
            send_msg(
                &plugin.engine,
                sender,
                Some(inv),
                "Error_Player_Not_Found",
                &[("player", name)],
            );
            return Ok(0);
        };
        let enabled = plugin.engine.is_pvp_enabled(prof.uuid);
        let key = if enabled {
            "Other_Status_Enabled"
        } else {
            "Others_Status_Disabled"
        };
        send_msg(
            &plugin.engine,
            sender,
            Some(inv),
            key,
            &[("player", &prof.row.name)],
        );
        return Ok(1);
    }

    let Some(uuid) = sender else {
        send_msg(&plugin.engine, None, Some(inv), "Error_Not_Player", &[]);
        return Ok(0);
    };
    let enabled = plugin.engine.is_pvp_enabled(uuid);
    let key = if enabled {
        "Self_Status_Enabled"
    } else {
        "Self_Status_Disabled"
    };
    send_msg(&plugin.engine, Some(uuid), Some(inv), key, &[]);
    Ok(1)
}

fn cmd_pvpinfo(plugin: &PvPControl, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let args = args_vec(inv);
    let sender = sender_uuid(inv);
    let now = now_ms();

    let prof = if let Some(name) = args.first() {
        let Some(p) = plugin.engine.find_profile_by_name(name) else {
            send_msg(
                &plugin.engine,
                sender,
                Some(inv),
                "Error_Player_Not_Found",
                &[("player", name)],
            );
            return Ok(0);
        };
        p
    } else {
        let Some(uuid) = sender else {
            send_msg(&plugin.engine, None, Some(inv), "Error_Not_Player", &[]);
            return Ok(0);
        };
        let Some(p) = plugin.engine.get_profile(uuid) else {
            return Ok(0);
        };
        p
    };

    let tag = plugin.engine.active_tag(prof.uuid, now);
    let combat_str = tag
        .as_ref()
        .map(|t| format!("&c{}s ({})", t.remaining_secs(now), t.opponent_name))
        .unwrap_or_else(|| "&aNo".to_owned());
    let nb_secs = plugin.engine.newbie_timeleft_secs(prof.uuid, now);
    let newbie_str = if nb_secs > 0 {
        format!("&e{}", format_duration_secs(nb_secs))
    } else {
        "&7No".to_owned()
    };
    let pvp_str = if plugin.engine.is_pvp_enabled(prof.uuid) {
        "&cEnabled"
    } else {
        "&aDisabled"
    };

    let lines = [
        format!(
            "&#FFD700▬▬▬▬▬ Player Info: #f09a11{} &#FFD700▬▬▬▬▬",
            prof.row.name
        ),
        format!("&8├ &7UUID: &f{}", prof.row.uuid),
        format!("&8├ &7PvP: {pvp_str} &8| &7Newbie: {newbie_str}"),
        format!("&8├ &7Combat: {combat_str}"),
        format!(
            "&8├ &7Stats: &a{} kills &8/ &c{} deaths &8(KDR &e{:.2}&8)",
            prof.row.kills,
            prof.row.deaths,
            prof.kdr()
        ),
        format!(
            "&8├ &7World: &f{}",
            if prof.world_name.is_empty() {
                "offline"
            } else {
                &prof.world_name
            }
        ),
        format!(
            "&8└ &7Override: &f{}",
            if prof.override_enabled { "Yes" } else { "No" }
        ),
        "&#FFD700▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬".to_owned(),
    ];
    for line in lines {
        reply_raw(inv, &line);
    }
    Ok(1)
}

fn cmd_newbie(plugin: &PvPControl, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let args = args_vec(inv);
    let sender = sender_uuid(inv);
    let now = now_ms();
    let sub = args
        .first()
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| "check".to_owned());

    match sub.as_str() {
        "disable" => {
            let Some(uuid) = sender else {
                send_msg(&plugin.engine, None, Some(inv), "Error_Not_Player", &[]);
                return Ok(0);
            };
            if !plugin.engine.config().newbie_allow_player_disable {
                send_msg(&plugin.engine, Some(uuid), Some(inv), "Error_Permission", &[]);
                return Ok(0);
            }
            if plugin.engine.remove_newbie(uuid, now) {
                send_msg(
                    &plugin.engine,
                    Some(uuid),
                    Some(inv),
                    "Newbie_Protection_Removed",
                    &[],
                );
            } else {
                send_msg(&plugin.engine, Some(uuid), Some(inv), "Error_Not_Newbie", &[]);
            }
        }
        "check" => {
            if let Some(target_name) = args.get(1) {
                let Some(prof) = plugin.engine.find_profile_by_name(target_name) else {
                    send_msg(
                        &plugin.engine,
                        sender,
                        Some(inv),
                        "Error_Player_Not_Found",
                        &[("player", target_name)],
                    );
                    return Ok(0);
                };
                let secs = plugin.engine.newbie_timeleft_secs(prof.uuid, now);
                if secs == 0 {
                    reply_raw(
                        inv,
                        &format!(
                            "{} &f{} &7is not a newbie.",
                            plugin.engine.messages().prefix(),
                            prof.row.name
                        ),
                    );
                } else {
                    let t = format_duration_secs(secs);
                    reply_raw(
                        inv,
                        &format!(
                            "{} &f{} &7is protected for &e{t}",
                            plugin.engine.messages().prefix(),
                            prof.row.name
                        ),
                    );
                }
            } else {
                let Some(uuid) = sender else {
                    send_msg(&plugin.engine, None, Some(inv), "Error_Not_Player", &[]);
                    return Ok(0);
                };
                let secs = plugin.engine.newbie_timeleft_secs(uuid, now);
                if secs == 0 {
                    send_msg(&plugin.engine, Some(uuid), Some(inv), "Error_Not_Newbie", &[]);
                } else {
                    let t = format_duration_secs(secs);
                    reply_raw(
                        inv,
                        &format!(
                            "{} &7You are protected from PvP for &e{t}",
                            plugin.engine.messages().prefix()
                        ),
                    );
                }
            }
        }
        "add" => {
            if let Some(uuid) = sender
                && !has_perm(uuid, PERM_ADMIN)
            {
                send_msg(&plugin.engine, Some(uuid), Some(inv), "Error_Permission", &[]);
                return Ok(0);
            }
            let Some(target_name) = args.get(1) else {
                reply_raw(inv, "&cUsage: /newbie add <player> [seconds]");
                return Ok(0);
            };
            let Some(prof) = plugin.engine.find_profile_by_name(target_name) else {
                send_msg(
                    &plugin.engine,
                    sender,
                    Some(inv),
                    "Error_Player_Not_Found",
                    &[("player", target_name)],
                );
                return Ok(0);
            };
            let secs = args
                .get(2)
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or_else(|| plugin.engine.config().newbie_time_secs);
            plugin.engine.set_newbie(prof.uuid, secs, now);
            reply_raw(
                inv,
                &format!(
                    "{} &aNewbie protection set for &f{} &a(&e{}&a)",
                    plugin.engine.messages().prefix(),
                    prof.row.name,
                    format_duration_secs(secs)
                ),
            );
        }
        "remove" => {
            if let Some(uuid) = sender
                && !has_perm(uuid, PERM_ADMIN)
            {
                send_msg(&plugin.engine, Some(uuid), Some(inv), "Error_Permission", &[]);
                return Ok(0);
            }
            let Some(target_name) = args.get(1) else {
                reply_raw(inv, "&cUsage: /newbie remove <player>");
                return Ok(0);
            };
            let Some(prof) = plugin.engine.find_profile_by_name(target_name) else {
                send_msg(
                    &plugin.engine,
                    sender,
                    Some(inv),
                    "Error_Player_Not_Found",
                    &[("player", target_name)],
                );
                return Ok(0);
            };
            plugin.engine.remove_newbie(prof.uuid, now);
            reply_raw(
                inv,
                &format!(
                    "{} &aRemoved newbie protection from &f{}",
                    plugin.engine.messages().prefix(),
                    prof.row.name
                ),
            );
        }
        _ => {
            reply_raw(inv, "&cUsage: /newbie <disable|check|add|remove>");
            return Ok(0);
        }
    }
    Ok(1)
}

fn cmd_pvptag(plugin: &PvPControl, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let args = args_vec(inv);
    let sender = sender_uuid(inv);
    let now = now_ms();

    if let Some(target_name) = args.first() {
        if let Some(uuid) = sender
            && !has_perm(uuid, PERM_ADMIN)
        {
            send_msg(&plugin.engine, Some(uuid), Some(inv), "Error_Permission", &[]);
            return Ok(0);
        }
        let Some(prof) = plugin.engine.find_profile_by_name(target_name) else {
            send_msg(
                &plugin.engine,
                sender,
                Some(inv),
                "Error_Player_Not_Found",
                &[("player", target_name)],
            );
            return Ok(0);
        };
        let secs = args
            .get(1)
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or_else(|| plugin.engine.config().combat_tag_time_secs);
        plugin.engine.tag_single(prof.uuid, &prof.row.name, now, secs);
        reply_raw(
            inv,
            &format!(
                "{} &cCombat-tagged &f{} &cfor &e{secs}s",
                plugin.engine.messages().prefix(),
                prof.row.name
            ),
        );
        return Ok(1);
    }

    let Some(uuid) = sender else {
        send_msg(&plugin.engine, None, Some(inv), "Error_Not_Player", &[]);
        return Ok(0);
    };
    if let Some(tag) = plugin.engine.active_tag(uuid, now) {
        let t = format_duration_secs(tag.remaining_secs(now));
        send_msg(&plugin.engine, Some(uuid), Some(inv), "Tag_Timeleft", &[("time", &t)]);
    } else {
        send_msg(&plugin.engine, Some(uuid), Some(inv), "Tag_Not_In_Combat", &[]);
    }
    Ok(1)
}

fn cmd_untag(plugin: &PvPControl, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let args = args_vec(inv);
    let sender = sender_uuid(inv);
    if let Some(uuid) = sender
        && !has_perm(uuid, PERM_UNTAG)
    {
        send_msg(&plugin.engine, Some(uuid), Some(inv), "Error_Permission", &[]);
        return Ok(0);
    }
    let Some(target) = args.first() else {
        reply_raw(inv, "&cUsage: /untag <player|all>");
        return Ok(0);
    };
    if target.eq_ignore_ascii_case("all") {
        let now = now_ms();
        let active = plugin.engine.active_tags(now);
        for (u, _) in &active {
            plugin.engine.untag(*u);
            crate::clear_bossbar_for(&plugin.bossbars, *u);
            send_msg(&plugin.engine, Some(*u), None, "Out_Of_Combat", &[]);
        }
        reply_raw(
            inv,
            &format!(
                "{} &aUntagged &f{} &aplayer(s).",
                plugin.engine.messages().prefix(),
                active.len()
            ),
        );
        return Ok(1);
    }
    let Some(prof) = plugin.engine.find_profile_by_name(target) else {
        send_msg(
            &plugin.engine,
            sender,
            Some(inv),
            "Error_Player_Not_Found",
            &[("player", target)],
        );
        return Ok(0);
    };
    if plugin.engine.untag(prof.uuid).is_some() {
        crate::clear_bossbar_for(&plugin.bossbars, prof.uuid);
        send_msg(&plugin.engine, Some(prof.uuid), None, "Out_Of_Combat", &[]);
        reply_raw(
            inv,
            &format!(
                "{} &aRemoved combat tag from &f{}",
                plugin.engine.messages().prefix(),
                prof.row.name
            ),
        );
    } else {
        reply_raw(
            inv,
            &format!(
                "{} &7{} is not in combat.",
                plugin.engine.messages().prefix(),
                prof.row.name
            ),
        );
    }
    Ok(1)
}

fn cmd_pvpgrant(plugin: &PvPControl, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let args = args_vec(inv);
    let sender = sender_uuid(inv);
    if let Some(uuid) = sender
        && !has_perm(uuid, PERM_GRANT)
    {
        send_msg(&plugin.engine, Some(uuid), Some(inv), "Error_Permission", &[]);
        return Ok(0);
    }
    let (Some(target), Some(mins_raw)) = (args.first(), args.get(1)) else {
        reply_raw(inv, "&cUsage: /pvpgrant <player> <minutes>");
        return Ok(0);
    };
    let Ok(mins) = mins_raw.parse::<u64>() else {
        reply_raw(inv, "&cInvalid minutes value.");
        return Ok(0);
    };
    if mins == 0 {
        reply_raw(inv, "&cMinutes must be greater than 0.");
        return Ok(0);
    }
    let Some(prof) = plugin.engine.find_profile_by_name(target) else {
        send_msg(
            &plugin.engine,
            sender,
            Some(inv),
            "Error_Player_Not_Found",
            &[("player", target)],
        );
        return Ok(0);
    };
    if let Some(secs) = plugin.engine.grant_protection(prof.uuid, mins, now_ms()) {
        let t = format_duration_secs(secs);
        send_msg(
            &plugin.engine,
            sender,
            Some(inv),
            "PvPGrant_Admin_Grant_Protection",
            &[("player", &prof.row.name), ("time", &t)],
        );
        send_msg(
            &plugin.engine,
            Some(prof.uuid),
            None,
            "PvPGrant_Grant_Protection",
            &[("time", &t)],
        );
    } else {
        send_msg(
            &plugin.engine,
            sender,
            Some(inv),
            "PvPGrant_Already_Protected",
            &[("player", &prof.row.name)],
        );
    }
    Ok(1)
}

fn cmd_pvpungrant(plugin: &PvPControl, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let args = args_vec(inv);
    let sender = sender_uuid(inv);
    if let Some(uuid) = sender
        && !has_perm(uuid, PERM_UNGRANT)
    {
        send_msg(&plugin.engine, Some(uuid), Some(inv), "Error_Permission", &[]);
        return Ok(0);
    }
    let Some(target) = args.first() else {
        reply_raw(inv, "&cUsage: /pvpungrant <player>");
        return Ok(0);
    };
    let Some(prof) = plugin.engine.find_profile_by_name(target) else {
        send_msg(
            &plugin.engine,
            sender,
            Some(inv),
            "Error_Player_Not_Found",
            &[("player", target)],
        );
        return Ok(0);
    };
    if plugin.engine.ungrant_protection(prof.uuid, now_ms()) {
        send_msg(
            &plugin.engine,
            Some(prof.uuid),
            None,
            "PvPGrant_Grant_Expired",
            &[],
        );
        reply_raw(
            inv,
            &format!(
                "{} &aRemoved temporary PvP protection from &f{}",
                plugin.engine.messages().prefix(),
                prof.row.name
            ),
        );
    } else {
        reply_raw(
            inv,
            &format!(
                "{} &7{} has no temporary PvP protection.",
                plugin.engine.messages().prefix(),
                prof.row.name
            ),
        );
    }
    Ok(1)
}

fn cmd_pvpglobal(plugin: &PvPControl, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let args = args_vec(inv);
    let sender = sender_uuid(inv);
    if let Some(uuid) = sender
        && !has_perm(uuid, PERM_GLOBAL)
    {
        send_msg(&plugin.engine, Some(uuid), Some(inv), "Error_Permission", &[]);
        return Ok(0);
    }
    let mode = args.first().map(|s| s.to_ascii_lowercase());
    let next = match mode.as_deref() {
        Some("on" | "true" | "enable") => true,
        Some("off" | "false" | "disable") => false,
        None => !plugin.engine.is_global_pvp_enabled(),
        _ => {
            reply_raw(inv, "&cUsage: /pvpglobal <on|off>");
            return Ok(0);
        }
    };
    plugin.engine.set_global_pvp_enabled(next);
    let label = if next { "&aENABLED" } else { "&cDISABLED" };
    let _ = soulshale_plugin::server::broadcast(Text::legacy(&colorize_legacy(&format!(
        "{} &7Global PvP is now {label}&7.",
        plugin.engine.messages().prefix()
    ))));
    Ok(1)
}

fn cmd_announce(plugin: &PvPControl, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let sender = sender_uuid(inv);
    if let Some(uuid) = sender
        && !has_perm(uuid, PERM_ANNOUNCE)
    {
        send_msg(&plugin.engine, Some(uuid), Some(inv), "Error_Permission", &[]);
        return Ok(0);
    }
    let msg = inv.string("args").unwrap_or("").trim();
    if msg.is_empty() {
        reply_raw(inv, "&cUsage: /announce <message>");
        return Ok(0);
    }
    let rendered = msg.replace("{prefix}", plugin.engine.messages().prefix());
    let _ = soulshale_plugin::server::broadcast(Text::legacy(&colorize_legacy(&rendered)));
    Ok(1)
}

fn cmd_soup(plugin: &PvPControl, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let Some(uuid) = sender_uuid(inv) else {
        send_msg(&plugin.engine, None, Some(inv), "Error_Not_Player", &[]);
        return Ok(0);
    };
    if !has_perm(uuid, PERM_SOUP) {
        send_msg(&plugin.engine, Some(uuid), Some(inv), "Error_Permission", &[]);
        return Ok(0);
    }
    let prefix = plugin.engine.messages().prefix().to_owned();
    let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |ctx| {
        let pm = ctx.player(uuid);
        let mut replaced = 0usize;
        for slot in 0..36u32 {
            let slot_name = format!("container.{slot}");
            if let Ok(stack) = pm.slot(&slot_name)
                && !stack.is_empty()
                && stack.kind().is_ok_and(|k| k.name().is_ok_and(|n| n == "minecraft:bowl"))
                && let Ok(stew) = ItemStack::of("minecraft:mushroom_stew", stack.count().unwrap_or(1))
                && pm.set_slot(&slot_name, &stew).is_ok()
            {
                replaced += 1;
            }
        }
        let _ = Player::new(uuid).send(Text::legacy(&colorize_legacy(&format!(
            "{prefix} &aRefilled &f{replaced} &abowl slot(s) with mushroom stew."
        ))));
        Ok(())
    });
    Ok(1)
}

fn cmd_pvpoverride(plugin: &PvPControl, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let Some(uuid) = sender_uuid(inv) else {
        send_msg(&plugin.engine, None, Some(inv), "Error_Not_Player", &[]);
        return Ok(0);
    };
    if !has_perm(uuid, PERM_ADMIN) {
        send_msg(&plugin.engine, Some(uuid), Some(inv), "Error_Permission", &[]);
        return Ok(0);
    }
    let enabled = plugin.engine.toggle_override(uuid);
    let label = if enabled { "&aenabled" } else { "&cdisabled" };
    reply_raw(
        inv,
        &format!("{} &7PvP override {label}", plugin.engine.messages().prefix()),
    );
    Ok(1)
}

fn cmd_pvplist(plugin: &PvPControl, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let profiles = plugin.engine.online_profiles();
    let enabled_names: Vec<String> = profiles
        .iter()
        .filter(|p| plugin.engine.is_pvp_enabled(p.uuid))
        .map(|p| p.row.name.clone())
        .collect();
    let disabled_names: Vec<String> = profiles
        .iter()
        .filter(|p| !plugin.engine.is_pvp_enabled(p.uuid))
        .map(|p| p.row.name.clone())
        .collect();

    reply_raw(inv, "&#FFD700&l---- Players With PvP ----");
    reply_raw(
        inv,
        &format!(
            "&a&lEnabled: &f{}",
            if enabled_names.is_empty() {
                "none".to_owned()
            } else {
                enabled_names.join(", ")
            }
        ),
    );
    reply_raw(
        inv,
        &format!(
            "&c&lDisabled: &f{}",
            if disabled_names.is_empty() {
                "none".to_owned()
            } else {
                disabled_names.join(", ")
            }
        ),
    );
    Ok(1)
}

fn cmd_pm(plugin: &PvPControl, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let args = args_vec(inv);
    let sender = sender_uuid(inv);
    let sub = args
        .first()
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| "status".to_owned());

    match sub.as_str() {
        "reload" => {
            if let Some(uuid) = sender
                && !has_perm(uuid, PERM_RELOAD)
            {
                send_msg(&plugin.engine, Some(uuid), Some(inv), "Error_Permission", &[]);
                return Ok(0);
            }
            let loaded = plugin.engine.reload();
            reply_raw(
                inv,
                &format!(
                    "{} &aReloaded PvPControl from &f{} &8({} warnings)",
                    plugin.engine.messages().prefix(),
                    loaded.config_dir.display(),
                    loaded.warnings.len()
                ),
            );
        }
        "version" => {
            reply_raw(
                inv,
                &format!(
                    "{} &fPvPControl v{} &8(PvPManager 4.1.71 1:1 native Rust)",
                    plugin.engine.messages().prefix(),
                    env!("CARGO_PKG_VERSION")
                ),
            );
        }
        "status" => {
            let users = plugin.engine.store().count_users().unwrap_or(0);
            let active = plugin.engine.active_tags(now_ms()).len();
            let online = plugin.engine.online_profiles().len();
            reply_raw(
                inv,
                &format!(
                    "{} &7Status: &f{online} online &8| &c{active} tagged &8| &e{users} DB users &8| &7dir=&f{}",
                    plugin.engine.messages().prefix(),
                    plugin.engine.config_dir().display()
                ),
            );
        }
        "cleanup" => {
            if let Some(uuid) = sender
                && !has_perm(uuid, PERM_ADMIN)
            {
                send_msg(&plugin.engine, Some(uuid), Some(inv), "Error_Permission", &[]);
                return Ok(0);
            }
            let days = args
                .get(1)
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(30)
                .max(1);
            let cutoff = now_ms().saturating_sub(days.saturating_mul(86_400_000));
            let removed = plugin.engine.store().cleanup_inactive(cutoff).unwrap_or(0);
            reply_raw(
                inv,
                &format!(
                    "{} &aCleaned &f{removed} &ainactive zero-stat users older than &e{days}d",
                    plugin.engine.messages().prefix()
                ),
            );
        }
        "world" => {
            if let Some(uuid) = sender
                && !has_perm(uuid, PERM_ADMIN)
            {
                send_msg(&plugin.engine, Some(uuid), Some(inv), "Error_Permission", &[]);
                return Ok(0);
            }
            let (Some(world_name), Some(mode_raw)) = (args.get(1), args.get(2)) else {
                reply_raw(inv, "&cUsage: /pm world <world> <on|off|none>");
                return Ok(0);
            };
            let Some(force) = ForcePvp::parse(mode_raw) else {
                reply_raw(inv, "&cInvalid mode. Use: on, off, or none");
                return Ok(0);
            };
            let row = plugin.engine.set_world_rule(world_name, force);
            reply_raw(
                inv,
                &format!(
                    "{} &aWorld &f{} &aset to forcepvp=&e{}",
                    plugin.engine.messages().prefix(),
                    row.name,
                    row.forcepvp.as_str()
                ),
            );
        }
        _ => {
            reply_raw(
                inv,
                "&cUsage: /pm <reload|status|version|cleanup [days]|world <world> <on|off|none>>",
            );
            return Ok(0);
        }
    }
    Ok(1)
}
