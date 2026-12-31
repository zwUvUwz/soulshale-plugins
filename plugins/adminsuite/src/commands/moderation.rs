//! Moderation & social commands: ban, tempban, unban, kick, mute, tempmute, unmute,
//! warn, jail, unjail, vanish, msg/tell/w, reply/r, ignore, mail, broadcast, rules, clearchat.

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, Player, Sender};

use crate::AdminSuite;
use crate::commands::{has_perm, register_alias, reply_msg, require_player, resolve_online_player};
use crate::config::FilterBlockType;
use crate::model::{
    MuteState, format_duration_ms, format_uuid, now_ms, parse_duration_ms, parse_uuid,
};
use crate::runtime::{notify_staff, player_location, sync_vanish_visibility, teleport_with_back};

/// Registers all moderation and social commands.
pub fn register(load: &mut Load<AdminSuite, Concurrent>) -> Result<()> {
    register_alias(load, "ban", cmd_ban);
    register_alias(load, "tempban", cmd_tempban);
    register_alias(load, "unban", cmd_unban);
    register_alias(load, "kick", cmd_kick);
    register_alias(load, "mute", cmd_mute);
    register_alias(load, "tempmute", cmd_tempmute);
    register_alias(load, "unmute", cmd_unmute);
    register_alias(load, "warn", cmd_warn);
    register_alias(load, "jail", cmd_jail);
    register_alias(load, "setjail", cmd_setjail);
    register_alias(load, "jailedit", cmd_jailedit);
    register_alias(load, "jaillist", cmd_jaillist);
    register_alias(load, "unjail", cmd_unjail);
    register_alias(load, "vanish", cmd_vanish);

    // Social
    register_alias(load, "msg", cmd_msg);
    register_alias(load, "tell", cmd_msg);
    register_alias(load, "w", cmd_msg);
    register_alias(load, "reply", cmd_reply);
    register_alias(load, "r", cmd_reply);
    register_alias(load, "ignore", cmd_ignore);
    register_alias(load, "mail", cmd_mail);
    register_alias(load, "broadcast", cmd_broadcast);
    register_alias(load, "rules", cmd_rules);
    register_alias(load, "clearchat", cmd_clearchat);
    Ok(())
}

fn sender_name(inv: &Invocation<'_>) -> String {
    match inv.sender() {
        Sender::Player(u) => Player::new(u).name().unwrap_or_else(|_| "Staff".to_owned()),
        _ => "Console".to_owned(),
    }
}

pub fn cmd_ban(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.ban") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let mut parts = args.splitn(2, char::is_whitespace);
    let Some(target) = parts.next().filter(|s| !s.is_empty()) else {
        reply_msg(inv, "&cUsage: /ban <player> [reason]");
        return;
    };
    let reason = parts.next().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("Banned by staff.");
    let now = now_ms();
    let by = sender_name(inv);

    let (uuid_str, username, online_uuid) = if let Some((u, n)) = resolve_online_player(&plugin.state, target) {
        (format_uuid(u), n, Some(u))
    } else if let Some(rec) = plugin.state.find_user_record(target) {
        (rec.player_uuid, rec.username, None)
    } else {
        reply_msg(inv, &format!("&cPlayer '&6{target}&c' not found."));
        return;
    };

    if let Err(e) = plugin.state.storage.set_ban(&uuid_str, &username, 0, now, &by, reason) {
        reply_msg(inv, &format!("&cBan failed: {e}"));
        return;
    }
    if let Some(u) = online_uuid {
        let _ = Player::new(u).kick(Text::legacy(&format!(
            "&cYou have been permanently banned!\n&eReason: &f{reason}\n&eBy: &f{by}"
        )));
    }
    reply_msg(inv, &format!("&aPermanently banned &6{username}&a: &f{reason}"));
}

pub fn cmd_tempban(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.tempban") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let mut parts = args.splitn(3, char::is_whitespace);
    let (Some(target), Some(dur_str)) = (parts.next(), parts.next()) else {
        reply_msg(inv, "&cUsage: /tempban <player> <duration> [reason]");
        return;
    };
    let Some(dur_ms) = parse_duration_ms(dur_str) else {
        reply_msg(inv, "&cInvalid duration (e.g. 30m, 2h, 7d).");
        return;
    };
    let reason = parts.next().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("Temporarily banned.");
    let now = now_ms();
    let until_ms = if dur_ms == 0 { 0 } else { now + dur_ms };
    let by = sender_name(inv);

    let (uuid_str, username, online_uuid) = if let Some((u, n)) = resolve_online_player(&plugin.state, target) {
        (format_uuid(u), n, Some(u))
    } else if let Some(rec) = plugin.state.find_user_record(target) {
        (rec.player_uuid, rec.username, None)
    } else {
        reply_msg(inv, &format!("&cPlayer '&6{target}&c' not found."));
        return;
    };

    if let Err(e) = plugin.state.storage.set_ban(&uuid_str, &username, until_ms, now, &by, reason) {
        reply_msg(inv, &format!("&cTempban failed: {e}"));
        return;
    }
    let dur_fmt = format_duration_ms(dur_ms);
    if let Some(u) = online_uuid {
        let _ = Player::new(u).kick(Text::legacy(&format!(
            "&cYou have been banned for &6{dur_fmt}&c!\n&eReason: &f{reason}\n&eBy: &f{by}"
        )));
    }
    reply_msg(inv, &format!("&aBanned &6{username}&a for &e{dur_fmt}&a: &f{reason}"));
}

pub fn cmd_unban(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.unban") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(target) = args.split_whitespace().next() else {
        reply_msg(inv, "&cUsage: /unban <player>");
        return;
    };
    let Some(rec) = plugin.state.find_user_record(target) else {
        reply_msg(inv, &format!("&cPlayer '&6{target}&c' not found."));
        return;
    };
    match plugin.state.storage.clear_ban(&rec.player_uuid) {
        Ok(true) => reply_msg(inv, &format!("&aUnbanned &6{}&a.", rec.username)),
        Ok(false) => reply_msg(inv, &format!("&cPlayer '&6{}&c' is not banned.", rec.username)),
        Err(e) => reply_msg(inv, &format!("&cUnban failed: {e}")),
    }
}

pub fn cmd_kick(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.kick") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let mut parts = args.splitn(2, char::is_whitespace);
    let Some(target) = parts.next().filter(|s| !s.is_empty()) else {
        reply_msg(inv, "&cUsage: /kick <player> [reason]");
        return;
    };
    let reason = parts.next().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("Kicked by staff.");
    let Some((u, name)) = resolve_online_player(&plugin.state, target) else {
        reply_msg(inv, &format!("&cPlayer '&6{target}&c' is not online."));
        return;
    };
    let _ = Player::new(u).kick(Text::legacy(&format!("&c{reason}")));
    reply_msg(inv, &format!("&aKicked &6{name}&a: &f{reason}"));
}

pub fn cmd_mute(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.mute") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let mut parts = args.splitn(2, char::is_whitespace);
    let Some(target) = parts.next().filter(|s| !s.is_empty()) else {
        reply_msg(inv, "&cUsage: /mute <player> [reason]");
        return;
    };
    let reason = parts.next().map(str::trim).unwrap_or("").to_owned();
    let (uuid, username) = if let Some((u, n)) = resolve_online_player(&plugin.state, target) {
        (u, n)
    } else if let Some(rec) = plugin.state.find_user_record(target)
        && let Some(u) = parse_uuid(&rec.player_uuid)
    {
        (u, rec.username)
    } else {
        reply_msg(inv, &format!("&cPlayer '&6{target}&c' not found."));
        return;
    };
    let mute = MuteState { until_ms: 0, reason: reason.clone() };
    match plugin.state.set_mute(uuid, &username, Some(mute)) {
        Ok(()) => {
            reply_msg(inv, &format!("&aMuted &6{username}&a permanently."));
            let _ = Player::new(uuid).send(Text::legacy("&cYou have been muted."));
        }
        Err(e) => reply_msg(inv, &format!("&cMute failed: {e}")),
    }
}

pub fn cmd_tempmute(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.tempmute") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let mut parts = args.splitn(3, char::is_whitespace);
    let (Some(target), Some(dur_str)) = (parts.next(), parts.next()) else {
        reply_msg(inv, "&cUsage: /tempmute <player> <duration> [reason]");
        return;
    };
    let Some(dur_ms) = parse_duration_ms(dur_str) else {
        reply_msg(inv, "&cInvalid duration (e.g. 10m, 1h, 1d).");
        return;
    };
    let reason = parts.next().map(str::trim).unwrap_or("").to_owned();
    let (uuid, username) = if let Some((u, n)) = resolve_online_player(&plugin.state, target) {
        (u, n)
    } else if let Some(rec) = plugin.state.find_user_record(target)
        && let Some(u) = parse_uuid(&rec.player_uuid)
    {
        (u, rec.username)
    } else {
        reply_msg(inv, &format!("&cPlayer '&6{target}&c' not found."));
        return;
    };
    let until_ms = if dur_ms == 0 { 0 } else { now_ms() + dur_ms };
    let mute = MuteState { until_ms, reason };
    let dur_fmt = format_duration_ms(dur_ms);
    match plugin.state.set_mute(uuid, &username, Some(mute)) {
        Ok(()) => {
            reply_msg(inv, &format!("&aMuted &6{username}&a for &e{dur_fmt}&a."));
            let _ = Player::new(uuid)
                .send(Text::legacy(&format!("&cYou have been muted for &6{dur_fmt}&c.")));
        }
        Err(e) => reply_msg(inv, &format!("&cTempmute failed: {e}")),
    }
}

pub fn cmd_unmute(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.unmute") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(target) = args.split_whitespace().next() else {
        reply_msg(inv, "&cUsage: /unmute <player>");
        return;
    };
    let (uuid, username) = if let Some((u, n)) = resolve_online_player(&plugin.state, target) {
        (u, n)
    } else if let Some(rec) = plugin.state.find_user_record(target)
        && let Some(u) = parse_uuid(&rec.player_uuid)
    {
        (u, rec.username)
    } else {
        reply_msg(inv, &format!("&cPlayer '&6{target}&c' not found."));
        return;
    };
    match plugin.state.set_mute(uuid, &username, None) {
        Ok(()) => {
            reply_msg(inv, &format!("&aUnmuted &6{username}&a."));
            let _ = Player::new(uuid).send(Text::legacy("&aYou have been unmuted."));
        }
        Err(e) => reply_msg(inv, &format!("&cUnmute failed: {e}")),
    }
}

pub fn cmd_warn(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.warn") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let mut parts = args.splitn(2, char::is_whitespace);
    let Some(target) = parts.next().filter(|s| !s.is_empty()) else {
        reply_msg(inv, "&cUsage: /warn <player> <reason>");
        return;
    };
    let reason = parts.next().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("No reason given.");
    let (uuid_str, username, online_u) = if let Some((u, n)) = resolve_online_player(&plugin.state, target) {
        (format_uuid(u), n, Some(u))
    } else if let Some(rec) = plugin.state.find_user_record(target) {
        (rec.player_uuid, rec.username, None)
    } else {
        reply_msg(inv, &format!("&cPlayer '&6{target}&c' not found."));
        return;
    };
    let by = sender_name(inv);
    match plugin.state.storage.add_warning(&uuid_str, &username, &by, reason, now_ms()) {
        Ok(total) => {
            reply_msg(
                inv,
                &format!("&aWarned &6{username}&a (&e#{total}&a): &f{reason}"),
            );
            if let Some(u) = online_u {
                let _ = Player::new(u).send(Text::legacy(&format!(
                    "&cYou have been warned by &6{by}&c: &f{reason} &7(#{total})"
                )));
            }
        }
        Err(e) => reply_msg(inv, &format!("&cFailed to warn player: {e}")),
    }
}

pub fn cmd_jail(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.jail") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let mut parts = args.splitn(3, char::is_whitespace);
    let Some(target) = parts.next().filter(|s| !s.is_empty()) else {
        reply_msg(inv, "&cUsage: /jail <player> [duration] [reason]");
        return;
    };
    let dur_token = parts.next().unwrap_or("perm");
    let dur_ms = parse_duration_ms(dur_token).unwrap_or(0);
    let reason = parts.next().map(str::trim).unwrap_or("Jailed by staff.");
    let (uuid, username) = if let Some((u, n)) = resolve_online_player(&plugin.state, target) {
        (u, n)
    } else if let Some(rec) = plugin.state.find_user_record(target)
        && let Some(u) = parse_uuid(&rec.player_uuid)
    {
        (u, rec.username)
    } else {
        reply_msg(inv, &format!("&cPlayer '&6{target}&c' not found."));
        return;
    };
    let until_ms = if dur_ms > 0 { Some(now_ms() + dur_ms) } else { Some(0) };
    if let Err(e) = plugin.state.set_jail(uuid, &username, Some("default"), until_ms, Some(reason)) {
        reply_msg(inv, &format!("&cJail failed: {e}"));
        return;
    }
    if let Some(jail_loc) = plugin.state.jails.read().get("default").cloned() {
        let _ = teleport_with_back(&plugin.state, uuid, &jail_loc);
    }
    reply_msg(
        inv,
        &format!(
            "&aJailed &6{username}&a (&e{}&a): &f{reason}",
            format_duration_ms(dur_ms)
        ),
    );
    let _ = Player::new(uuid).send(Text::legacy(&format!("&cYou have been jailed: &f{reason}")));
}

pub fn cmd_setjail(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.setjail") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let jail_name = args
        .split_whitespace()
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("default");
    let Some(loc) = player_location(uuid) else {
        reply_msg(inv, "&cCould not determine your location.");
        return;
    };
    match plugin.state.set_jail_location(jail_name, loc.clone()) {
        Ok(()) => reply_msg(
            inv,
            &format!(
                "&aSet jail &6{jail_name}&a at &f{}&a.",
                loc.format_cmi()
            ),
        ),
        Err(e) => reply_msg(inv, &format!("&cFailed to save jail: {e}")),
    }
}

pub fn cmd_jailedit(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.jailedit") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let mut parts = args.split_whitespace();
    let sub = parts.next().unwrap_or("").to_ascii_lowercase();
    let name = parts.next().filter(|s| !s.is_empty());
    match (sub.as_str(), name) {
        ("set" | "sethere" | "create", Some(jail_name)) => {
            let Some(uuid) = require_player(inv) else {
                return;
            };
            let Some(loc) = player_location(uuid) else {
                reply_msg(inv, "&cCould not determine your location.");
                return;
            };
            match plugin.state.set_jail_location(jail_name, loc.clone()) {
                Ok(()) => reply_msg(
                    inv,
                    &format!("&aUpdated jail &6{jail_name}&a to &f{}&a.", loc.format_cmi()),
                ),
                Err(e) => reply_msg(inv, &format!("&cFailed to save jail: {e}")),
            }
        }
        ("remove" | "delete" | "del", Some(jail_name)) => {
            let removed = {
                let mut guard = plugin.state.jails.write();
                let had = guard.remove(&jail_name.to_ascii_lowercase()).is_some();
                if had
                    && let Ok(yaml) = serde_yaml::to_string(&*guard)
                {
                    let _ = std::fs::write(plugin.state.data_dir.join("jails.yml"), yaml);
                }
                had
            };
            if removed {
                reply_msg(inv, &format!("&aDeleted jail &6{jail_name}&a."));
            } else {
                reply_msg(inv, &format!("&cJail '&6{jail_name}&c' not found."));
            }
        }
        ("list", _) => cmd_jaillist(plugin, _ctx, inv, ""),
        _ => reply_msg(
            inv,
            "&cUsage: /jailedit <set <name>|remove <name>|list>",
        ),
    }
}

pub fn cmd_jaillist(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, _args: &str) {
    if !has_perm(inv, "adminsuite.command.jaillist") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let jails = plugin.state.jails.read().clone();
    if jails.is_empty() {
        reply_msg(inv, "&eNo jails configured. Use &6/setjail [name]&e to create one.");
        return;
    }
    reply_msg(inv, &format!("&8=== &6Jails ({}) &8===", jails.len()));
    for (name, loc) in jails {
        reply_msg(inv, &format!("&e{name}&7: &f{}", loc.format_cmi()));
    }
}

pub fn cmd_unjail(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.unjail") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(target) = args.split_whitespace().next() else {
        reply_msg(inv, "&cUsage: /unjail <player>");
        return;
    };
    let (uuid, username) = if let Some((u, n)) = resolve_online_player(&plugin.state, target) {
        (u, n)
    } else if let Some(rec) = plugin.state.find_user_record(target)
        && let Some(u) = parse_uuid(&rec.player_uuid)
    {
        (u, rec.username)
    } else {
        reply_msg(inv, &format!("&cPlayer '&6{target}&c' not found."));
        return;
    };
    match plugin.state.set_jail(uuid, &username, None, None, None) {
        Ok(()) => {
            reply_msg(inv, &format!("&aReleased &6{username}&a from jail."));
            let _ = Player::new(uuid).send(Text::legacy("&aYou have been released from jail."));
        }
        Err(e) => reply_msg(inv, &format!("&cUnjail failed: {e}")),
    }
}

pub fn cmd_vanish(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, _args: &str) {
    if !has_perm(inv, "adminsuite.command.vanish") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let next = !plugin.state.is_vanished(uuid);
    plugin.state.set_vanish(uuid, next);
    sync_vanish_visibility(uuid, next);
    reply_msg(
        inv,
        &format!(
            "&aVanish {}.",
            if next { "&2enabled (hidden)" } else { "&cdisabled (visible)" }
        ),
    );
}

pub fn cmd_msg(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.msg") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let mut parts = args.splitn(2, char::is_whitespace);
    let (Some(target_name), Some(raw_message)) = (parts.next(), parts.next()) else {
        reply_msg(inv, "&cUsage: /msg <player> <message>");
        return;
    };
    let message = raw_message.trim();
    if message.is_empty() {
        reply_msg(inv, "&cUsage: /msg <player> <message>");
        return;
    }
    let Some((target, actual_target)) = resolve_online_player(&plugin.state, target_name) else {
        reply_msg(inv, &format!("&cPlayer '&6{target_name}&c' is not online."));
        return;
    };
    let sender_label = sender_name(inv);
    let mut delivered_message = message.to_owned();
    let mut shadow_blocked = false;
    if let Sender::Player(sender_u) = inv.sender() {
        let now = now_ms();
        if plugin.state.config.read().core.mute_deny_private_messages {
            let active_mute = plugin
                .state
                .sessions
                .get(&sender_u.to_u128())
                .and_then(|s| s.mute.clone())
                .filter(|m| m.is_active(now));
            if active_mute.is_some() {
                reply_msg(inv, "&cYou are muted.");
                return;
            }
        }
        if plugin.state.is_ignoring(target, sender_u) {
            reply_msg(inv, "&cThat player is ignoring you.");
            return;
        }
        let Some((filtered, blocked)) = apply_private_chat_filter(plugin, sender_u, &sender_label, message) else {
            return;
        };
        delivered_message = filtered;
        shadow_blocked = blocked;
        if let Some(mut s) = plugin.state.sessions.get_mut(&sender_u.to_u128()) {
            s.last_messenger = Some((target, now));
        }
        if !shadow_blocked
            && let Some(mut t) = plugin.state.sessions.get_mut(&target.to_u128())
        {
            t.last_messenger = Some((sender_u, now));
        }
    }
    reply_msg(inv, &format!("&7[&6me &7-> &6{actual_target}&7] &f{delivered_message}"));
    if !shadow_blocked {
        let _ = Player::new(target).send(Text::legacy(&format!(
            "&7[&6{sender_label} &7-> &6me&7] &f{delivered_message}"
        )));
    }
}

pub fn cmd_reply(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.reply") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(sender) = require_player(inv) else {
        return;
    };
    let message = args.trim();
    if message.is_empty() {
        reply_msg(inv, "&cUsage: /r <message>");
        return;
    }
    let now = now_ms();
    if plugin.state.config.read().core.mute_deny_private_messages {
        let active_mute = plugin
            .state
            .sessions
            .get(&sender.to_u128())
            .and_then(|s| s.mute.clone())
            .filter(|m| m.is_active(now));
        if active_mute.is_some() {
            reply_msg(inv, "&cYou are muted.");
            return;
        }
    }
    let partner = plugin
        .state
        .sessions
        .get(&sender.to_u128())
        .and_then(|s| s.last_messenger.map(|(u, _)| u));
    let Some(target) = partner else {
        reply_msg(inv, "&cNobody to reply to.");
        return;
    };
    let Ok(target_name) = Player::new(target).name() else {
        reply_msg(inv, "&cThat player is no longer online.");
        return;
    };
    if plugin.state.is_ignoring(target, sender) {
        reply_msg(inv, "&cThat player is ignoring you.");
        return;
    }
    let me = Player::new(sender).name().unwrap_or_else(|_| "Player".to_owned());
    let Some((delivered_message, shadow_blocked)) = apply_private_chat_filter(plugin, sender, &me, message) else {
        return;
    };
    if let Some(mut s) = plugin.state.sessions.get_mut(&sender.to_u128()) {
        s.last_messenger = Some((target, now));
    }
    if !shadow_blocked
        && let Some(mut t) = plugin.state.sessions.get_mut(&target.to_u128())
    {
        t.last_messenger = Some((sender, now));
    }
    reply_msg(inv, &format!("&7[&6me &7-> &6{target_name}&7] &f{delivered_message}"));
    if !shadow_blocked {
        let _ = Player::new(target).send(Text::legacy(&format!(
            "&7[&6{me} &7-> &6me&7] &f{delivered_message}"
        )));
    }
}

/// Evaluates `Settings/ChatFilter.yml` for private messages (`/msg`, `/reply`).
/// Returns `None` if blocked for everyone (`FilterBlockType::All`), otherwise `Some((text, shadow_blocked))`.
fn apply_private_chat_filter(
    plugin: &AdminSuite,
    sender: soulshale_plugin::abi::Uuid,
    sender_name: &str,
    message: &str,
) -> Option<(String, bool)> {
    let p = Player::new(sender);
    let bypass_all = p.has_permission("adminsuite.chatfilter.bypass").unwrap_or(false)
        || p.has_permission("adminsuite.admin").unwrap_or(false);
    let bypass_caps = p
        .has_permission("adminsuite.chatfilter.capbypass")
        .unwrap_or(false)
        || bypass_all;
    let outcome = plugin.state.config.read().chat_filter.evaluate(
        sender_name,
        message,
        true,
        bypass_all,
        bypass_caps,
    );
    for alert in &outcome.staff_alerts {
        notify_staff("adminsuite.chatfilter.inform", alert);
    }
    match outcome.block_type {
        FilterBlockType::All => None,
        FilterBlockType::Others => Some((outcome.message, true)),
        FilterBlockType::None => Some((outcome.message, false)),
    }
}

pub fn cmd_ignore(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.ignore") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let Some(target_name) = args.split_whitespace().next() else {
        reply_msg(inv, "&cUsage: /ignore <player>");
        return;
    };
    let Some(rec) = plugin.state.find_user_record(target_name) else {
        reply_msg(inv, &format!("&cPlayer '&6{target_name}&c' not found."));
        return;
    };
    match plugin
        .state
        .storage
        .toggle_ignore(&format_uuid(uuid), &rec.player_uuid)
    {
        Ok((added, list)) => {
            if let Some(mut s) = plugin.state.sessions.get_mut(&uuid.to_u128()) {
                s.ignores = list;
            }
            if added {
                reply_msg(inv, &format!("&eNow ignoring &6{}&e.", rec.username));
            } else {
                reply_msg(inv, &format!("&aNo longer ignoring &6{}&a.", rec.username));
            }
        }
        Err(e) => reply_msg(inv, &format!("&cFailed to update ignore list: {e}")),
    }
}

pub fn cmd_mail(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.mail") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let mut parts = args.splitn(3, char::is_whitespace);
    let sub = parts.next().unwrap_or("read").to_ascii_lowercase();
    match sub.as_str() {
        "read" => {
            let Some(uuid) = require_player(inv) else {
                return;
            };
            let mails = plugin
                .state
                .storage
                .get_user_by_uuid(&format_uuid(uuid))
                .ok()
                .flatten()
                .map(|r| r.mail_list())
                .unwrap_or_default();
            if mails.is_empty() {
                reply_msg(inv, "&eYour mailbox is empty.");
                return;
            }
            reply_msg(inv, &format!("&6=== Mailbox ({}) ===", mails.len()));
            for (i, m) in mails.iter().enumerate() {
                reply_msg(inv, &format!("&e{}. &6{}&7: &f{}", i + 1, m.sender, m.message));
            }
        }
        "clear" => {
            let Some(uuid) = require_player(inv) else {
                return;
            };
            let count = plugin
                .state
                .storage
                .clear_mail(&format_uuid(uuid))
                .unwrap_or(0);
            reply_msg(inv, &format!("&aCleared &e{count} &amail message(s)."));
        }
        "send" => {
            let (Some(target), Some(msg)) = (parts.next(), parts.next()) else {
                reply_msg(inv, "&cUsage: /mail send <player> <message>");
                return;
            };
            let Some(rec) = plugin.state.find_user_record(target) else {
                reply_msg(inv, &format!("&cPlayer '&6{target}&c' not found."));
                return;
            };
            let from = sender_name(inv);
            match plugin
                .state
                .storage
                .send_mail(&rec.player_uuid, &rec.username, &from, msg.trim(), now_ms())
            {
                Ok(()) => reply_msg(inv, &format!("&aMail sent to &6{}&a.", rec.username)),
                Err(e) => reply_msg(inv, &format!("&cFailed to send mail: {e}")),
            }
        }
        _ => reply_msg(inv, "&cUsage: /mail <read|clear|send <player> <msg>>"),
    }
}

pub fn cmd_broadcast(_plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.broadcast") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let msg = args.trim();
    if msg.is_empty() {
        reply_msg(inv, "&cUsage: /broadcast <message>");
        return;
    }
    let _ = soulshale_plugin::server::broadcast(Text::legacy(&format!(
        "&8[&6Broadcast&8] &r{msg}"
    )));
}

pub fn cmd_rules(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.rules") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let page_idx = args
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .saturating_sub(1);
    let pages = plugin.state.config.read().rules_pages.clone();
    if pages.is_empty() {
        reply_msg(inv, "&eNo server rules defined.");
        return;
    }
    let Some(lines) = pages.get(page_idx) else {
        reply_msg(inv, &format!("&cPage {} does not exist (1..={}).", page_idx + 1, pages.len()));
        return;
    };
    reply_msg(inv, &format!("&8=== &6Server Rules ({}/{}) &8===", page_idx + 1, pages.len()));
    for line in lines {
        reply_msg(inv, line);
    }
}

pub fn cmd_clearchat(_plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, _args: &str) {
    if !has_perm(inv, "adminsuite.command.clearchat") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Ok(online) = Player::online() else {
        reply_msg(inv, "&cFailed to query online players.");
        return;
    };
    let count = online.len();
    let blank = Text::plain("");
    for p in online {
        for _ in 0..80 {
            let _ = p.send(blank.clone());
        }
        let _ = p.send(Text::legacy("&7Chat has been cleared by staff."));
    }
    reply_msg(inv, &format!("&aChat cleared for {count} player(s)."));
}
