//! `/cmi <subcmd>` master dispatcher plus standalone `/hologram` & `/holo` aliases.
//!
//! Subcommands: `tps`, `status`, `reload`, `version`, `info`, `seen`, `whois`, `homes`,
//! `warp`, `warps`, `pw`, `kits`, `worth`, `ban`, `mute`, `jail`, `afk`, `vanish`,
//! `hologram`, `rankinfo`, `ranklist`, `rankset`, `schedule`, `gc`, `help`.

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, Player};

use crate::AdminSuite;
use crate::commands::{
    essentials, has_perm, moderation, player_admin, register_alias, reply_msg, require_player,
    resolve_online_player,
};
use crate::holograms::HologramDef;
use crate::model::{format_uuid, now_ms};
use crate::runtime::player_location;

/// Registers `/as`, `/adminsuite` dispatcher and `/hologram` (`/holo`) aliases.
pub fn register(load: &mut Load<AdminSuite, Concurrent>) -> Result<()> {
    register_alias(load, "as", cmd_cmi);
    register_alias(load, "adminsuite", cmd_cmi);
    register_alias(load, "hologram", cmd_hologram);
    register_alias(load, "holo", cmd_hologram);
    Ok(())
}

fn cmd_cmi(plugin: &AdminSuite, ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    let mut parts = args.splitn(2, char::is_whitespace);
    let sub = parts.next().unwrap_or("help").to_ascii_lowercase();
    let rest = parts.next().map(str::trim).unwrap_or("");

    match sub.as_str() {
        "" | "help" => show_help(inv),
        "tps" => {
            if !has_perm(inv, "adminsuite.command.tps") {
                reply_msg(inv, "&cNo permission.");
                return;
            }
            match soulshale_plugin::server::stats() {
                Ok(s) => reply_msg(
                    inv,
                    &format!(
                        "&6TPS: &a{:.2}&7/{:.1} &7| &6MSPT: &e{:.2}ms &7| &6Online: &f{}/{}",
                        s.tps, s.tick_rate, s.mspt, s.online, s.max_players
                    ),
                ),
                Err(e) => reply_msg(inv, &format!("&cFailed to read server stats: {e}")),
            }
        }
        "status" | "info" => {
            if !has_perm(inv, "adminsuite.command.status") {
                reply_msg(inv, "&cNo permission.");
                return;
            }
            let users = plugin.state.storage.count_users().unwrap_or(0);
            let online = plugin.state.sessions.len();
            let kits = plugin.state.config.read().kits.len();
            let worth = plugin.state.config.read().worth.len();
            let warps = plugin.state.playerwarps.storage.total_warp_count().unwrap_or(0);
            let holos = plugin.state.holograms.list().len();
            let ranks = plugin.state.ranks.read().order.len();
            let scheds = plugin.state.schedules.list().len();
            let source = plugin.state.source_dir.display();
            reply_msg(inv, "&8=== &6AdminSuite Unified Status (CMI + PlayerWarps) &8===");
            reply_msg(inv, &format!("&eDB Source: &f{source}"));
            reply_msg(
                inv,
                &format!("&eUsers: &f{users} &7| &eOnline: &f{online} &7| &eUnified Warps: &f{warps}"),
            );
            reply_msg(
                inv,
                &format!(
                    "&eKits: &f{kits} &7| &eWorth: &f{worth} &7| &eHolos: &f{holos} &7| &eRanks: &f{ranks} &7| &eSchedules: &f{scheds}"
                ),
            );
        }
        "reload" => {
            if !has_perm(inv, "adminsuite.command.reload") {
                reply_msg(inv, "&cNo permission.");
                return;
            }
            let warnings = plugin.state.reload_configs();
            let cfg = plugin.state.config.read();
            let warps = plugin.state.playerwarps.storage.total_warp_count().unwrap_or(0);
            reply_msg(
                inv,
                &format!(
                    "&aAdminSuite reloaded! (&e{} kits, {} worth, {} warps, {} holos, {} ranks, {} schedules, {} warning(s)&a)",
                    cfg.kits.len(),
                    cfg.worth.len(),
                    warps,
                    plugin.state.holograms.list().len(),
                    plugin.state.ranks.read().order.len(),
                    plugin.state.schedules.list().len(),
                    warnings.len()
                ),
            );
        }
        "version" => {
            reply_msg(
                inv,
                "&6AdminSuite &fv0.1.0 &7(native Rust unified CMI + AxPlayerWarps, ABI 1.3)",
            );
        }
        "gc" => {
            if !has_perm(inv, "adminsuite.command.gc") {
                reply_msg(inv, "&cNo permission.");
                return;
            }
            let expired_tpa = {
                let now = now_ms();
                let keys: Vec<u128> = plugin
                    .state
                    .pending_tpa
                    .iter()
                    .filter(|e| e.value().expires_ms < now)
                    .map(|e| *e.key())
                    .collect();
                let n = keys.len();
                for k in keys {
                    plugin.state.pending_tpa.remove(&k);
                }
                n
            };
            reply_msg(
                inv,
                &format!(
                    "&aPruned &e{expired_tpa} &aexpired TPA request(s). Active sessions: &e{}.",
                    plugin.state.sessions.len()
                ),
            );
        }
        "seen" => player_admin::cmd_seen(plugin, ctx, inv, rest),
        "whois" => player_admin::cmd_whois(plugin, ctx, inv, rest),
        "playtime" => player_admin::cmd_playtime(plugin, ctx, inv, rest),
        "homes" => essentials::cmd_homes(plugin, ctx, inv, rest),
        "warp" => essentials::cmd_warp(plugin, ctx, inv, rest),
        "warps" => essentials::cmd_warps(plugin, ctx, inv, rest),
        "pw" | "playerwarps" => {
            crate::playerwarps::commands::dispatch_main(&plugin.state.playerwarps, ctx, inv, rest);
        }
        "kits" => essentials::cmd_kits(plugin, ctx, inv, rest),
        "worth" => essentials::cmd_worth(plugin, ctx, inv, rest),
        "ban" => moderation::cmd_ban(plugin, ctx, inv, rest),
        "mute" => moderation::cmd_mute(plugin, ctx, inv, rest),
        "jail" => moderation::cmd_jail(plugin, ctx, inv, rest),
        "afk" => player_admin::cmd_afk(plugin, ctx, inv, rest),
        "vanish" => moderation::cmd_vanish(plugin, ctx, inv, rest),
        "hologram" | "holo" => cmd_hologram(plugin, ctx, inv, rest),
        "rankinfo" => cmd_rankinfo(plugin, ctx, inv, rest),
        "ranklist" => essentials::cmd_ranks(plugin, ctx, inv, rest),
        "rankset" => cmd_rankset(plugin, ctx, inv, rest),
        "schedule" | "schedules" => cmd_schedule(plugin, ctx, inv, rest),
        _ => show_help(inv),
    }
}

fn cmd_hologram(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.hologram") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let mut parts = args.splitn(3, char::is_whitespace);
    let sub = parts.next().unwrap_or("list").to_ascii_lowercase();
    let arg1 = parts.next().map(str::trim);
    let arg2 = parts.next().map(str::trim);

    match sub.as_str() {
        "list" => {
            let list = plugin.state.holograms.list();
            if list.is_empty() {
                reply_msg(inv, "&eNo holograms defined.");
                return;
            }
            let names: Vec<String> = list
                .iter()
                .map(|h| format!("{} ({} lines)", h.name, h.lines.len()))
                .collect();
            reply_msg(
                inv,
                &format!("&6Holograms (&e{}&6): &f{}", list.len(), names.join(", ")),
            );
        }
        "info" => {
            let Some(name) = arg1.filter(|s| !s.is_empty()) else {
                reply_msg(inv, "&cUsage: /hologram info <name>");
                return;
            };
            let Some(h) = plugin.state.holograms.get(name) else {
                reply_msg(inv, &format!("&cHologram '&6{name}&c' not found."));
                return;
            };
            reply_msg(inv, &format!("&8=== &6Hologram: &f{} &8===", h.name));
            reply_msg(inv, &format!("&eLoc: &f{}", h.location.format_cmi()));
            for (i, line) in h.lines.iter().enumerate() {
                reply_msg(inv, &format!("&7{}. &r{line}", i + 1));
            }
        }
        "create" => {
            let Some(uuid) = require_player(inv) else {
                return;
            };
            let Some(name) = arg1.filter(|s| !s.is_empty()) else {
                reply_msg(inv, "&cUsage: /hologram create <name> [text]");
                return;
            };
            let Some(loc) = player_location(uuid) else {
                reply_msg(inv, "&cCould not determine your location.");
                return;
            };
            let first_line = arg2
                .filter(|s| !s.is_empty())
                .unwrap_or("&6New Hologram")
                .to_owned();
            let def = HologramDef::new(name, loc, vec![first_line]);
            match plugin.state.holograms.create(def.clone()) {
                Ok(()) => {
                    plugin.state.holograms.spawn_one_tracked(&def);
                    reply_msg(inv, &format!("&aCreated hologram &6{name}&a."));
                }
                Err(e) => reply_msg(inv, &format!("&cFailed to create hologram: {e}")),
            }
        }
        "delete" | "remove" => {
            let Some(name) = arg1.filter(|s| !s.is_empty()) else {
                reply_msg(inv, "&cUsage: /hologram delete <name>");
                return;
            };
            match plugin.state.holograms.delete(name) {
                Ok(true) => reply_msg(inv, &format!("&aDeleted hologram &6{name}&a.")),
                Ok(false) => reply_msg(inv, &format!("&cHologram '&6{name}&c' not found.")),
                Err(e) => reply_msg(inv, &format!("&cDelete failed: {e}")),
            }
        }
        "movehere" => {
            let Some(uuid) = require_player(inv) else {
                return;
            };
            let Some(name) = arg1.filter(|s| !s.is_empty()) else {
                reply_msg(inv, "&cUsage: /hologram movehere <name>");
                return;
            };
            let Some(loc) = player_location(uuid) else {
                reply_msg(inv, "&cCould not determine your location.");
                return;
            };
            match plugin.state.holograms.move_to(name, loc) {
                Ok(true) => reply_msg(inv, &format!("&aMoved hologram &6{name}&a here.")),
                Ok(false) => reply_msg(inv, &format!("&cHologram '&6{name}&c' not found.")),
                Err(e) => reply_msg(inv, &format!("&cMove failed: {e}")),
            }
        }
        "addline" => {
            let (Some(name), Some(text)) = (arg1, arg2.filter(|s| !s.is_empty())) else {
                reply_msg(inv, "&cUsage: /hologram addline <name> <text>");
                return;
            };
            match plugin.state.holograms.add_line(name, text.to_owned()) {
                Ok(Some(n)) => reply_msg(inv, &format!("&aAdded line #{n} to &6{name}&a.")),
                Ok(None) => reply_msg(inv, &format!("&cHologram '&6{name}&c' not found.")),
                Err(e) => reply_msg(inv, &format!("&cFailed: {e}")),
            }
        }
        "setline" => {
            let (Some(name), Some(rest_text)) = (arg1, arg2) else {
                reply_msg(inv, "&cUsage: /hologram setline <name> <idx> <text>");
                return;
            };
            let mut subp = rest_text.splitn(2, char::is_whitespace);
            let (Some(idx_s), Some(text)) = (subp.next(), subp.next()) else {
                reply_msg(inv, "&cUsage: /hologram setline <name> <idx> <text>");
                return;
            };
            let Ok(idx) = idx_s.parse::<usize>() else {
                reply_msg(inv, "&cLine index must be a positive integer.");
                return;
            };
            match plugin.state.holograms.set_line(name, idx, text.trim().to_owned()) {
                Ok(true) => reply_msg(inv, &format!("&aUpdated line #{idx} of &6{name}&a.")),
                Ok(false) => reply_msg(inv, "&cHologram or line index not found."),
                Err(e) => reply_msg(inv, &format!("&cFailed: {e}")),
            }
        }
        "delline" => {
            let (Some(name), Some(idx_s)) = (arg1, arg2) else {
                reply_msg(inv, "&cUsage: /hologram delline <name> <idx>");
                return;
            };
            let Ok(idx) = idx_s.parse::<usize>() else {
                reply_msg(inv, "&cLine index must be a positive integer.");
                return;
            };
            match plugin.state.holograms.del_line(name, idx) {
                Ok(true) => reply_msg(inv, &format!("&aDeleted line #{idx} of &6{name}&a.")),
                Ok(false) => reply_msg(inv, "&cHologram or line index not found."),
                Err(e) => reply_msg(inv, &format!("&cFailed: {e}")),
            }
        }
        "reload" => {
            let n = plugin.state.holograms.reload();
            reply_msg(inv, &format!("&aReloaded &e{n} &ahologram(s)."));
        }
        _ => reply_msg(
            inv,
            "&cUsage: /hologram <create|delete|list|info|movehere|addline|setline|delline|reload>",
        ),
    }
}

fn cmd_rankinfo(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.rankinfo") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let rec = if let Some(target) = args.split_whitespace().next() {
        plugin.state.find_user_record(target)
    } else if let soulshale_plugin::Sender::Player(u) = inv.sender() {
        plugin.state.storage.get_user_by_uuid(&format_uuid(u)).ok().flatten()
    } else {
        None
    };
    let Some(user) = rec else {
        reply_msg(inv, "&cPlayer record not found.");
        return;
    };
    let reg = plugin.state.ranks.read();
    let cur = user
        .rank
        .as_deref()
        .or_else(|| reg.default_rank().map(|r| r.name.as_str()))
        .unwrap_or("None");
    let nexts: Vec<&str> = reg
        .next_ranks_for(Some(cur))
        .into_iter()
        .map(|r| r.name.as_str())
        .collect();
    reply_msg(
        inv,
        &format!(
            "&6{} &7| &eRank: &a{cur} &7| &eNext: &f{}",
            user.username,
            if nexts.is_empty() {
                "Max".to_owned()
            } else {
                nexts.join(", ")
            }
        ),
    );
}

fn cmd_rankset(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.rankset") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let mut parts = args.split_whitespace();
    let (Some(target), Some(rank_name)) = (parts.next(), parts.next()) else {
        reply_msg(inv, "&cUsage: /cmi rankset <player> <rank>");
        return;
    };
    let (uuid, uname) = if let Some((u, n)) = resolve_online_player(&plugin.state, target) {
        (u, n)
    } else if let Some(rec) = plugin.state.find_user_record(target)
        && let Some(u) = crate::model::parse_uuid(&rec.player_uuid)
    {
        (u, rec.username)
    } else {
        reply_msg(inv, &format!("&cPlayer '&6{target}&c' not found."));
        return;
    };
    let resolved_name = plugin
        .state
        .ranks
        .read()
        .get(rank_name)
        .map(|r| r.name.clone())
        .unwrap_or_else(|| rank_name.to_owned());
    match plugin.state.set_rank(uuid, &uname, &resolved_name) {
        Ok(()) => {
            reply_msg(inv, &format!("&aSet &6{uname}&a's rank to &e{resolved_name}&a."));
            let _ = Player::new(uuid)
                .send(Text::legacy(&format!("&aYour rank has been set to &e{resolved_name}&a.")));
        }
        Err(e) => reply_msg(inv, &format!("&cFailed to set rank: {e}")),
    }
}

fn cmd_schedule(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.schedule") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let mut parts = args.split_whitespace();
    let sub = parts.next().unwrap_or("list").to_ascii_lowercase();
    let target = parts.next();

    match sub.as_str() {
        "list" => {
            let list = plugin.state.schedules.list();
            if list.is_empty() {
                reply_msg(inv, "&eNo schedules configured in Settings/Schedules.yml.");
                return;
            }
            let summary: Vec<String> = list
                .iter()
                .map(|s| {
                    let st = if s.enabled { "&aON" } else { "&cOFF" };
                    format!("{}&7[{st}&7]", s.name)
                })
                .collect();
            reply_msg(
                inv,
                &format!("&6Schedules (&e{}&6): &f{}", list.len(), summary.join(", ")),
            );
        }
        "info" => {
            let Some(name) = target else {
                reply_msg(inv, "&cUsage: /cmi schedule info <name>");
                return;
            };
            let Some(s) = plugin.state.schedules.get(name) else {
                reply_msg(inv, &format!("&cSchedule '&6{name}&c' not found."));
                return;
            };
            reply_msg(
                inv,
                &format!(
                    "&6{} &7| Enabled: &f{} &7| Delay: &e{}s &7| Repeat: &f{} &7| PerformOn: &e{} &7| Cmds: &e{}",
                    s.name,
                    s.enabled,
                    s.delay_secs,
                    s.repeat,
                    s.perform_on.len(),
                    s.commands.len()
                ),
            );
        }
        "run" => {
            let Some(name) = target else {
                reply_msg(inv, "&cUsage: /cmi schedule run <name>");
                return;
            };
            let Some(s) = plugin.state.schedules.get(name) else {
                reply_msg(inv, &format!("&cSchedule '&6{name}&c' not found."));
                return;
            };
            plugin.state.schedules.execute_schedule(&s);
            reply_msg(inv, &format!("&aTriggered schedule &6{}&a.", s.name));
        }
        "enable" => {
            let Some(name) = target else {
                reply_msg(inv, "&cUsage: /cmi schedule enable <name>");
                return;
            };
            if plugin.state.schedules.set_enabled(name, true) {
                reply_msg(inv, &format!("&aEnabled schedule &6{name}&a."));
            } else {
                reply_msg(inv, &format!("&cSchedule '&6{name}&c' not found."));
            }
        }
        "disable" => {
            let Some(name) = target else {
                reply_msg(inv, "&cUsage: /cmi schedule disable <name>");
                return;
            };
            if plugin.state.schedules.set_enabled(name, false) {
                reply_msg(inv, &format!("&eDisabled schedule &6{name}&e."));
            } else {
                reply_msg(inv, &format!("&cSchedule '&6{name}&c' not found."));
            }
        }
        "reload" => {
            let n = plugin.state.schedules.reload();
            reply_msg(inv, &format!("&aReloaded &e{n} &aschedule(s)."));
        }
        _ => reply_msg(
            inv,
            "&cUsage: /cmi schedule <list|info <name>|run <name>|enable <name>|disable <name>|reload>",
        ),
    }
}

fn show_help(inv: &Invocation<'_>) {
    reply_msg(inv, "&8=== &6AdminSuite (/cmi) &8===");
    reply_msg(inv, "&e/cmi tps|status|reload|version|gc|info");
    reply_msg(inv, "&e/cmi seen|whois|homes|warp|warps|pw|kits|worth");
    reply_msg(inv, "&e/cmi ban|mute|jail|afk|vanish|hologram|rankinfo|ranklist|rankset|schedule");
}
