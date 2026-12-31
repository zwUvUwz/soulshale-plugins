//! Homes, Spawn, Warps, Back, TPA, Teleport, Kits, Worth, Sell, and Bal commands.

use soulshale_plugin::abi::{ItemStack as AbiItem, Uuid, item_stack};
use soulshale_plugin::prelude::*;
use soulshale_plugin::services::Economy;
use soulshale_plugin::{Concurrent, Invocation, ItemStack, Load, Player, World, raw};

use crate::AdminSuite;
use crate::commands::{has_perm, register_alias, reply_msg, require_player, resolve_online_player};
use crate::gui_kits::claim_kit_for_player;
use crate::model::{TpaKind, format_uuid, now_ms};
use crate::playerwarps::storage::NewWarp;
use crate::runtime::{
    compute_top_location, player_location, run_rankup_commands, teleport_with_back,
    world_spawn_location,
};

/// Registers all essentials/teleport/economy commands.
pub fn register(load: &mut Load<AdminSuite, Concurrent>) -> Result<()> {
    // Homes
    register_alias(load, "home", cmd_home);
    register_alias(load, "sethome", cmd_sethome);
    register_alias(load, "delhome", cmd_delhome);
    register_alias(load, "homes", cmd_homes);

    // Spawn & Warps
    register_alias(load, "spawn", cmd_spawn);
    register_alias(load, "setspawn", cmd_setspawn);
    register_alias(load, "warp", cmd_warp);
    register_alias(load, "setwarp", cmd_setwarp);
    register_alias(load, "delwarp", cmd_delwarp);
    register_alias(load, "warps", cmd_warps);

    // Back & Death Back
    register_alias(load, "back", cmd_back);
    register_alias(load, "dback", cmd_dback);

    // TPA & Direct Teleports
    register_alias(load, "tpa", cmd_tpa);
    register_alias(load, "tpahere", cmd_tpahere);
    register_alias(load, "tpaccept", cmd_tpaccept);
    register_alias(load, "tpdeny", cmd_tpdeny);
    register_alias(load, "tpcancel", cmd_tpcancel);
    register_tp_command(load)?;
    register_alias(load, "tphere", cmd_tphere);
    register_alias(load, "top", cmd_top);

    // Kits / Worth / Sell / Balance / Ranks
    register_alias(load, "kit", cmd_kit);
    register_alias(load, "kits", cmd_kits);
    register_alias(load, "worth", cmd_worth);
    register_alias(load, "sell", cmd_sell);
    register_alias(load, "bal", cmd_bal);
    register_alias(load, "rankup", cmd_rankup);
    register_alias(load, "ranks", cmd_ranks);

    Ok(())
}

pub fn cmd_home(plugin: &AdminSuite, ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.home") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let uuid_str = format_uuid(uuid);
    let mut parts = args.split_whitespace();
    let first = parts.next();

    // Rich home subcommands: gui, edit, seticon, setdesc, favorite
    if let Some(sub) = first {
        match sub.to_ascii_lowercase().as_str() {
            "gui" => {
                let st = std::sync::Arc::clone(&plugin.state);
                let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                    let _ = st.homes_gui.open_list(&st, pctx, uuid, 0);
                    Ok(())
                });
                return;
            }
            "edit" => {
                let Some(hname) = parts.next() else {
                    reply_msg(inv, "&cUsage: /home edit <name>");
                    return;
                };
                let st = std::sync::Arc::clone(&plugin.state);
                let hname_owned = hname.to_owned();
                let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                    let _ = st.homes_gui.open_edit(&st, pctx, uuid, &hname_owned, false);
                    Ok(())
                });
                return;
            }
            "seticon" => {
                let Some(hname) = parts.next() else {
                    reply_msg(inv, "&cUsage: /home seticon <name> [material]");
                    return;
                };
                let mat = if let Some(m) = parts.next() {
                    m.to_ascii_uppercase()
                } else if let Ok(hand) = ctx.entity(uuid).slot("weapon.mainhand")
                    && !hand.is_empty()
                    && let Ok(key) = hand.kind()
                    && let Ok(kname) = key.name()
                {
                    kname
                        .strip_prefix("minecraft:")
                        .unwrap_or(&kname)
                        .to_ascii_uppercase()
                } else {
                    reply_msg(inv, "&cHold an item or specify a material name.");
                    return;
                };
                let _ = plugin.state.ext_storage.set_icon(&uuid_str, hname, &mat);
                reply_msg(inv, &format!("&aSet icon for home &6{hname}&a to &e{mat}&a."));
                return;
            }
            "setdesc" => {
                let Some(hname) = parts.next() else {
                    reply_msg(inv, "&cUsage: /home setdesc <name> <description>");
                    return;
                };
                let desc: Vec<&str> = parts.collect();
                let desc_str = desc.join(" ");
                let _ = plugin
                    .state
                    .ext_storage
                    .set_description(&uuid_str, hname, &desc_str);
                reply_msg(inv, &format!("&aUpdated description for home &6{hname}&a."));
                return;
            }
            "favorite" | "fav" => {
                let Some(hname) = parts.next() else {
                    reply_msg(inv, "&cUsage: /home favorite <name>");
                    return;
                };
                let fav = plugin
                    .state
                    .ext_storage
                    .toggle_favorite(&uuid_str, hname)
                    .unwrap_or(false);
                reply_msg(
                    inv,
                    &format!(
                        "&eHome &6{hname} &efavorite: {}",
                        if fav { "&6★ ON" } else { "&7OFF" }
                    ),
                );
                return;
            }
            _ => {}
        }
    }

    let cfg = plugin.state.config.read().homes.clone();
    let Ok(Some(rec)) = plugin.state.storage.get_user_by_uuid(&uuid_str) else {
        reply_msg(inv, "&cYou have no homes set.");
        return;
    };
    let homes = rec.homes_map();
    if homes.is_empty() {
        reply_msg(inv, "&cYou have no homes set.");
        return;
    }

    // Bare `/home` with >1 home opens Homes Chest GUI when Homes.Gui.Use is true
    if first.is_none() && homes.len() > 1 && cfg.gui_use {
        let st = std::sync::Arc::clone(&plugin.state);
        let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
            let _ = st.homes_gui.open_list(&st, pctx, uuid, 0);
            Ok(())
        });
        return;
    }

    let wanted = first.unwrap_or(&cfg.default_name);
    let found = homes
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(wanted))
        .or_else(|| if first.is_none() { homes.iter().next() } else { None });
    let Some((name, loc)) = found else {
        reply_msg(inv, &format!("&cHome '&6{wanted}&c' not found."));
        return;
    };
    match teleport_with_back(&plugin.state, uuid, loc) {
        Ok(()) => {
            let _ = plugin.state.ext_storage.record_visit(&uuid_str, name);
            reply_msg(inv, &format!("&aTeleported to home &6{name}&a."));
        }
        Err(e) => reply_msg(inv, &format!("&cTeleport failed: {e}")),
    }
}

pub fn cmd_sethome(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.sethome") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let cfg = plugin.state.config.read().homes.clone();
    let name = args.split_whitespace().next().unwrap_or(&cfg.default_name);
    if let Some(ref bad_re) = cfg.invalid_name_regex
        && bad_re.is_match(name)
    {
        reply_msg(inv, "&cInvalid home name. Use only letters, numbers, '-' or '_'.");
        return;
    }
    let username = Player::new(uuid).name().unwrap_or_else(|_| "Player".to_owned());
    let uuid_str = format_uuid(uuid);
    let existing_homes = plugin
        .state
        .storage
        .get_user_by_uuid(&uuid_str)
        .ok()
        .flatten()
        .map(|r| r.homes_map())
        .unwrap_or_default();
    let already_exists = existing_homes.keys().any(|k| k.eq_ignore_ascii_case(name));
    if !already_exists
        && let Some(limit) = crate::runtime::resolve_home_limit(&plugin.state, uuid)
        && existing_homes.len() >= limit
    {
        reply_msg(
            inv,
            &format!("&cHome limit reached ({}/{limit}).", existing_homes.len()),
        );
        return;
    }
    let Some(loc) = player_location(uuid) else {
        reply_msg(inv, "&cCould not determine your location.");
        return;
    };
    match plugin.state.storage.set_home(&uuid_str, &username, name, &loc) {
        Ok(count) => {
            let _ = plugin.state.ext_storage.ensure_home(&uuid_str, name);
            if let Some(mut s) = plugin.state.sessions.get_mut(&uuid.to_u128()) {
                s.home_count = count;
            }
            reply_msg(inv, &format!("&aHome &6{name}&a set! (&e{count}&a total)"));
        }
        Err(e) => reply_msg(inv, &format!("&cFailed to save home: {e}")),
    }
}

pub fn cmd_delhome(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.delhome") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let Some(name) = args.split_whitespace().next() else {
        reply_msg(inv, "&cUsage: /delhome <name>");
        return;
    };
    match plugin.state.storage.delete_home(&format_uuid(uuid), name) {
        Ok((true, rem)) => {
            let _ = plugin.state.ext_storage.delete_home(&format_uuid(uuid), name);
            if let Some(mut s) = plugin.state.sessions.get_mut(&uuid.to_u128()) {
                s.home_count = rem;
            }
            reply_msg(inv, &format!("&aDeleted home &6{name}&a."));
        }
        Ok((false, _)) => reply_msg(inv, &format!("&cHome '&6{name}&c' not found.")),
        Err(e) => reply_msg(inv, &format!("&cFailed to delete home: {e}")),
    }
}

pub fn cmd_homes(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, _args: &str) {
    if !has_perm(inv, "adminsuite.command.homes") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let st = std::sync::Arc::clone(&plugin.state);
    let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
        let _ = st.homes_gui.open_list(&st, pctx, uuid, 0);
        Ok(())
    });
}

pub fn cmd_spawn(plugin: &AdminSuite, ctx: &Ctx<'_>, inv: &Invocation<'_>, _args: &str) {
    if !has_perm(inv, "adminsuite.command.spawn") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    if let Some(ref spawn_loc) = *plugin.state.spawn_override.read() {
        match teleport_with_back(&plugin.state, uuid, spawn_loc) {
            Ok(()) => reply_msg(inv, "&aTeleported to spawn."),
            Err(e) => reply_msg(inv, &format!("&cTeleport failed: {e}")),
        }
        return;
    }
    let Ok(world) = World::find("world").or_else(|_| {
        World::all()
            .and_then(|v| v.into_iter().next().ok_or_else(|| Error::msg("no world")))
    }) else {
        reply_msg(inv, "&cSpawn world not loaded.");
        return;
    };
    if let Some(prev) = player_location(uuid) {
        plugin.state.record_back_location(uuid, &prev);
    }
    if let Some(spawn) = world_spawn_location(ctx, world.0) {
        let _ = Player::new(uuid).move_to(&spawn);
        reply_msg(inv, "&aTeleported to spawn.");
    } else {
        reply_msg(inv, "&cNo spawn location set. An admin can use &6/setspawn&c.");
    }
}

pub fn cmd_setspawn(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, _args: &str) {
    if !has_perm(inv, "adminsuite.command.setspawn") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let Some(loc) = player_location(uuid) else {
        reply_msg(inv, "&cCould not determine your location.");
        return;
    };
    match plugin.state.set_spawn_override(loc.clone()) {
        Ok(()) => reply_msg(
            inv,
            &format!(
                "&aSpawn set to &e{} ({:.1}, {:.1}, {:.1})&a.",
                loc.world, loc.x, loc.y, loc.z
            ),
        ),
        Err(e) => reply_msg(inv, &format!("&cFailed to set spawn: {e}")),
    }
}

pub fn cmd_warp(plugin: &AdminSuite, ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.warp") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let Some(name) = args.split_whitespace().next() else {
        let pw = std::sync::Arc::clone(&plugin.state.playerwarps);
        let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
            let _ = crate::playerwarps::gui::open_default_gui(&pw, pctx, uuid);
            Ok(())
        });
        return;
    };
    let pw = &plugin.state.playerwarps;
    let cs = pw.bundle.read().config.warp_naming.case_sensitive;
    let Ok(Some(warp)) = pw.storage.get_warp_by_name(name, cs) else {
        reply_msg(inv, &format!("&cWarp '&6{name}&c' does not exist."));
        return;
    };
    if warp.is_server_warp
        && plugin.state.config.read().core.warp_require_perm
        && !has_perm(inv, &format!("adminsuite.command.warp.{}", warp.name.to_ascii_lowercase()))
    {
        reply_msg(inv, "&cNo permission for this warp.");
        return;
    }
    if let Some(prev) = player_location(uuid) {
        plugin.state.record_back_location(uuid, &prev);
    }
    crate::playerwarps::teleport::initiate_teleport(pw, ctx, uuid, &warp);
}

pub fn cmd_setwarp(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.setwarp") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let Some(name) = args.split_whitespace().next() else {
        reply_msg(inv, "&cUsage: /setwarp <name>");
        return;
    };
    let Some(loc) = player_location(uuid) else {
        reply_msg(inv, "&cCould not determine your location.");
        return;
    };
    let pw = &plugin.state.playerwarps;
    let cs = pw.bundle.read().config.warp_naming.case_sensitive;
    if let Ok(Some(existing)) = pw.storage.get_warp_by_name(name, cs) {
        if !existing.is_server_warp {
            reply_msg(inv, &format!("&cA player warp named '&6{}&c' already exists. Delete it first with /pw admin delete.", existing.name));
            return;
        }
        let _ = pw.storage.update_location(
            existing.id,
            &loc.world,
            loc.x,
            loc.y,
            loc.z,
            loc.yaw,
            loc.pitch,
        );
        reply_msg(inv, &format!("&aUpdated server warp &6{}&a.", existing.name));
        return;
    }
    let creator = Player::new(uuid).name().unwrap_or_else(|_| "Server".to_owned());
    let new_warp = NewWarp {
        name: name.to_owned(),
        owner_uuid: "00000000-0000-0000-0000-000000000000".to_owned(),
        owner_name: creator,
        world: loc.world,
        x: loc.x,
        y: loc.y,
        z: loc.z,
        yaw: loc.yaw,
        pitch: loc.pitch,
        currency: String::new(),
        is_server_warp: true,
    };
    match pw.storage.create_warp(&new_warp, cs) {
        Ok(created) => {
            let _ = pw.storage.update_category(created.id, "server");
            let _ = pw.storage.update_icon(created.id, "BEACON");
            reply_msg(inv, &format!("&aServer warp &6{}&a created!", created.name));
        }
        Err(e) => reply_msg(inv, &format!("&cFailed to save warp: {e}")),
    }
}

pub fn cmd_delwarp(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.delwarp") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(name) = args.split_whitespace().next() else {
        reply_msg(inv, "&cUsage: /delwarp <name>");
        return;
    };
    let pw = &plugin.state.playerwarps;
    let cs = pw.bundle.read().config.warp_naming.case_sensitive;
    match pw.storage.get_warp_by_name(name, cs) {
        Ok(Some(w)) => match pw.storage.delete_warp(w.id) {
            Ok(_) => reply_msg(inv, &format!("&aDeleted warp &6{}&a.", w.name)),
            Err(e) => reply_msg(inv, &format!("&cFailed to delete warp: {e}")),
        },
        Ok(None) => reply_msg(inv, &format!("&cWarp '&6{name}&c' not found.")),
        Err(e) => reply_msg(inv, &format!("&cFailed to lookup warp: {e}")),
    }
}

pub fn cmd_warps(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, _args: &str) {
    if !has_perm(inv, "adminsuite.command.warps") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    if let soulshale_plugin::Sender::Player(uuid) = inv.sender() {
        let pw = std::sync::Arc::clone(&plugin.state.playerwarps);
        let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
            let _ = crate::playerwarps::gui::open_default_gui(&pw, pctx, uuid);
            Ok(())
        });
        return;
    }
    let views = plugin
        .state
        .playerwarps
        .storage
        .list_all_warp_views()
        .unwrap_or_default();
    if views.is_empty() {
        reply_msg(inv, "&eNo warps are set.");
        return;
    }
    let names: Vec<String> = views
        .iter()
        .map(|v| {
            if v.warp.is_server_warp {
                format!("[Server] {}", v.warp.name)
            } else {
                v.warp.name.clone()
            }
        })
        .collect();
    reply_msg(
        inv,
        &format!("&6Warps (&e{}&6): &f{}", names.len(), names.join(", ")),
    );
}

pub fn cmd_back(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, _args: &str) {
    if !has_perm(inv, "adminsuite.command.back") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let dest = plugin
        .state
        .sessions
        .get(&uuid.to_u128())
        .and_then(|s| s.back_location.clone());
    let Some(loc) = dest else {
        reply_msg(inv, "&cNo previous location saved.");
        return;
    };
    match teleport_with_back(&plugin.state, uuid, &loc) {
        Ok(()) => reply_msg(inv, "&aReturned to your previous location."),
        Err(e) => reply_msg(inv, &format!("&cTeleport failed: {e}")),
    }
}

pub fn cmd_dback(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, _args: &str) {
    if !has_perm(inv, "adminsuite.command.dback") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let dest = plugin
        .state
        .sessions
        .get(&uuid.to_u128())
        .and_then(|s| s.death_location.clone());
    let Some(loc) = dest else {
        reply_msg(inv, "&cNo death location recorded.");
        return;
    };
    match teleport_with_back(&plugin.state, uuid, &loc) {
        Ok(()) => reply_msg(inv, "&aReturned to your last death location."),
        Err(e) => reply_msg(inv, &format!("&cTeleport failed: {e}")),
    }
}

pub fn cmd_tpa(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    send_tpa(plugin, inv, args, TpaKind::ToTarget, "adminsuite.command.tpa");
}

pub fn cmd_tpahere(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    send_tpa(plugin, inv, args, TpaKind::Here, "adminsuite.command.tpahere");
}

fn send_tpa(plugin: &AdminSuite, inv: &Invocation<'_>, args: &str, kind: TpaKind, perm: &str) {
    if !has_perm(inv, perm) {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(sender) = require_player(inv) else {
        return;
    };
    let Some(target_name) = args.split_whitespace().next() else {
        reply_msg(inv, "&cUsage: /tpa <player>");
        return;
    };
    let Some((target, actual_name)) = resolve_online_player(&plugin.state, target_name) else {
        reply_msg(inv, &format!("&cPlayer '&6{target_name}&c' is not online."));
        return;
    };
    if target.to_u128() == sender.to_u128() {
        reply_msg(inv, "&cYou cannot send a teleport request to yourself.");
        return;
    }
    if plugin.state.is_ignoring(target, sender) {
        reply_msg(inv, "&cThat player is ignoring you.");
        return;
    }
    let sender_name = Player::new(sender).name().unwrap_or_else(|_| "Player".to_owned());
    plugin.state.create_tpa(sender, &sender_name, target, kind);
    reply_msg(inv, &format!("&aTeleport request sent to &6{actual_name}&a."));
    let prompt = match kind {
        TpaKind::ToTarget => format!(
            "&6{sender_name} &ewants to teleport to you. &a/tpaccept &7| &c/tpdeny"
        ),
        TpaKind::Here => format!(
            "&6{sender_name} &ewants you to teleport to them. &a/tpaccept &7| &c/tpdeny"
        ),
    };
    let _ = Player::new(target).send(Text::legacy(&prompt));
}

pub fn cmd_tpaccept(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, _args: &str) {
    if !has_perm(inv, "adminsuite.command.tpaccept") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(target) = require_player(inv) else {
        return;
    };
    let Some(req) = plugin.state.take_tpa(target, now_ms()) else {
        reply_msg(inv, "&cNo pending teleport request.");
        return;
    };
    let (mover, dest_player) = match req.kind {
        TpaKind::ToTarget => (req.sender, target),
        TpaKind::Here => (target, req.sender),
    };
    let Some(dest_loc) = player_location(dest_player) else {
        reply_msg(inv, "&cThe other player is no longer online.");
        return;
    };
    match teleport_with_back(&plugin.state, mover, &dest_loc) {
        Ok(()) => {
            reply_msg(inv, "&aTeleport request accepted.");
            let _ = Player::new(req.sender)
                .send(Text::legacy("&aYour teleport request was accepted."));
        }
        Err(e) => reply_msg(inv, &format!("&cTeleport failed: {e}")),
    }
}

pub fn cmd_tpdeny(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, _args: &str) {
    if !has_perm(inv, "adminsuite.command.tpdeny") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(target) = require_player(inv) else {
        return;
    };
    let Some(req) = plugin.state.take_tpa(target, now_ms()) else {
        reply_msg(inv, "&cNo pending teleport request.");
        return;
    };
    reply_msg(inv, &format!("&cDenied teleport request from &6{}&c.", req.sender_name));
    let _ = Player::new(req.sender)
        .send(Text::legacy("&cYour teleport request was denied."));
}

pub fn cmd_tpcancel(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, _args: &str) {
    if !has_perm(inv, "adminsuite.command.tpcancel") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(sender) = require_player(inv) else {
        return;
    };
    if let Some(target) = plugin.state.cancel_tpa_by_sender(sender) {
        reply_msg(inv, "&eTeleport request cancelled.");
        let _ = Player::new(target).send(Text::legacy("&ePending teleport request was cancelled."));
    } else {
        reply_msg(inv, "&cYou have no outgoing teleport request.");
    }
}

pub(crate) fn suggest_online_players_pub(
    plugin: &AdminSuite,
    _ctx: &Ctx<'_>,
    req: &soulshale_plugin::SuggestRequest<'_>,
) -> Result<Vec<String>> {
    suggest_online_players(plugin, req)
}

fn suggest_online_players(
    plugin: &AdminSuite,
    req: &soulshale_plugin::SuggestRequest<'_>,
) -> Result<Vec<String>> {
    let prefix = req.remaining().to_ascii_lowercase();
    let mut names: Vec<String> = plugin
        .state
        .sessions
        .iter()
        .map(|s| s.username.clone())
        .collect();
    for entry in plugin.state.online_names.iter() {
        let lower = entry.key();
        if !names.iter().any(|n| n.eq_ignore_ascii_case(lower)) {
            names.push(lower.clone());
        }
    }
    names.retain(|n| n.to_ascii_lowercase().starts_with(&prefix));
    names.sort();
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    Ok(names)
}

fn parse_coord_token(token: &str, base: f64) -> Option<f64> {
    let t = token.trim();
    if let Some(rest) = t.strip_prefix('~') {
        if rest.is_empty() {
            Some(base)
        } else {
            rest.parse::<f64>().ok().map(|d| base + d)
        }
    } else {
        t.parse::<f64>().ok()
    }
}

fn register_tp_command(load: &mut Load<AdminSuite, Concurrent>) -> Result<()> {
    let cmd = Command::<AdminSuite, Concurrent>::literal("tp")
        .executes(|plugin, ctx, inv| {
            cmd_tp(plugin, ctx, inv, "");
            Ok(1)
        })
        .then(
            Command::<AdminSuite, Concurrent>::argument("arg1", ArgType::Word)
                .suggests(|plugin, _ctx, req| suggest_online_players(plugin, req))
                .executes(|plugin, ctx, inv| {
                    let a1 = inv.string("arg1").unwrap_or("");
                    cmd_tp(plugin, ctx, inv, a1);
                    Ok(1)
                })
                .then(
                    Command::<AdminSuite, Concurrent>::argument("arg2", ArgType::Word)
                        .suggests(|plugin, _ctx, req| suggest_online_players(plugin, req))
                        .executes(|plugin, ctx, inv| {
                            let a1 = inv.string("arg1").unwrap_or("");
                            let a2 = inv.string("arg2").unwrap_or("");
                            cmd_tp(plugin, ctx, inv, &format!("{a1} {a2}"));
                            Ok(1)
                        })
                        .then(
                            Command::<AdminSuite, Concurrent>::argument("rest", ArgType::GreedyString)
                                .executes(|plugin, ctx, inv| {
                                    let a1 = inv.string("arg1").unwrap_or("");
                                    let a2 = inv.string("arg2").unwrap_or("");
                                    let rest = inv.string("rest").unwrap_or("");
                                    cmd_tp(plugin, ctx, inv, &format!("{a1} {a2} {rest}"));
                                    Ok(1)
                                }),
                        ),
                ),
        );
    if let Err(e) = load.command(cmd) {
        soulshale_plugin::warn!("adminsuite: skipped command '/tp': {e}");
    }
    Ok(())
}

pub fn cmd_tp(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.tp") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let parts: Vec<&str> = args.split_whitespace().collect();
    match parts.as_slice() {
        [target_name] => {
            let Some(sender) = require_player(inv) else {
                return;
            };
            let Some((target, name)) = resolve_online_player(&plugin.state, target_name) else {
                reply_msg(inv, &format!("&cPlayer '&6{target_name}&c' is not online."));
                return;
            };
            let Some(loc) = player_location(target) else {
                reply_msg(inv, "&cTarget location unavailable.");
                return;
            };
            match teleport_with_back(&plugin.state, sender, &loc) {
                Ok(()) => reply_msg(inv, &format!("&aTeleported to &6{name}&a.")),
                Err(e) => reply_msg(inv, &format!("&cTeleport failed: {e}")),
            }
        }
        [from_name, to_name] => {
            let Some((from_u, fn_name)) = resolve_online_player(&plugin.state, from_name) else {
                reply_msg(inv, &format!("&cPlayer '&6{from_name}&c' is not online."));
                return;
            };
            let Some((to_u, tn_name)) = resolve_online_player(&plugin.state, to_name) else {
                reply_msg(inv, &format!("&cPlayer '&6{to_name}&c' is not online."));
                return;
            };
            let Some(loc) = player_location(to_u) else {
                reply_msg(inv, "&cTarget location unavailable.");
                return;
            };
            match teleport_with_back(&plugin.state, from_u, &loc) {
                Ok(()) => reply_msg(inv, &format!("&aTeleported &6{fn_name}&a to &6{tn_name}&a.")),
                Err(e) => reply_msg(inv, &format!("&cTeleport failed: {e}")),
            }
        }
        [xs, ys, zs] => {
            let Some(sender) = require_player(inv) else {
                return;
            };
            let Some(mut loc) = player_location(sender) else {
                reply_msg(inv, "&cCurrent location unavailable.");
                return;
            };
            let (Some(x), Some(y), Some(z)) = (
                parse_coord_token(xs, loc.x),
                parse_coord_token(ys, loc.y),
                parse_coord_token(zs, loc.z),
            ) else {
                reply_msg(inv, "&cUsage: /tp <player> [target] | /tp [player] <x> <y> <z>");
                return;
            };
            loc.x = x;
            loc.y = y;
            loc.z = z;
            match teleport_with_back(&plugin.state, sender, &loc) {
                Ok(()) => reply_msg(
                    inv,
                    &format!("&aTeleported to &e{x:.1}, {y:.1}, {z:.1}&a."),
                ),
                Err(e) => reply_msg(inv, &format!("&cTeleport failed: {e}")),
            }
        }
        [target_name, xs, ys, zs] => {
            let Some((target, name)) = resolve_online_player(&plugin.state, target_name) else {
                reply_msg(inv, &format!("&cPlayer '&6{target_name}&c' is not online."));
                return;
            };
            let Some(mut loc) = player_location(target) else {
                reply_msg(inv, "&cTarget location unavailable.");
                return;
            };
            let (Some(x), Some(y), Some(z)) = (
                parse_coord_token(xs, loc.x),
                parse_coord_token(ys, loc.y),
                parse_coord_token(zs, loc.z),
            ) else {
                reply_msg(inv, "&cUsage: /tp <player> [target] | /tp [player] <x> <y> <z>");
                return;
            };
            loc.x = x;
            loc.y = y;
            loc.z = z;
            match teleport_with_back(&plugin.state, target, &loc) {
                Ok(()) => reply_msg(
                    inv,
                    &format!("&aTeleported &6{name}&a to &e{x:.1}, {y:.1}, {z:.1}&a."),
                ),
                Err(e) => reply_msg(inv, &format!("&cTeleport failed: {e}")),
            }
        }
        _ => reply_msg(inv, "&cUsage: /tp <player> [target] | /tp [player] <x> <y> <z>"),
    }
}

pub fn cmd_tphere(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.tphere") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(sender) = require_player(inv) else {
        return;
    };
    let Some(target_name) = args.split_whitespace().next() else {
        reply_msg(inv, "&cUsage: /tphere <player>");
        return;
    };
    let Some((target, name)) = resolve_online_player(&plugin.state, target_name) else {
        reply_msg(inv, &format!("&cPlayer '&6{target_name}&c' is not online."));
        return;
    };
    let Some(loc) = player_location(sender) else {
        reply_msg(inv, "&cCould not determine your location.");
        return;
    };
    match teleport_with_back(&plugin.state, target, &loc) {
        Ok(()) => reply_msg(inv, &format!("&aTeleported &6{name}&a to you.")),
        Err(e) => reply_msg(inv, &format!("&cTeleport failed: {e}")),
    }
}

pub fn cmd_top(plugin: &AdminSuite, ctx: &Ctx<'_>, inv: &Invocation<'_>, _args: &str) {
    if !has_perm(inv, "adminsuite.command.top") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let Some(top_loc) = compute_top_location(ctx, uuid) else {
        reply_msg(inv, "&cUnable to find surface above you.");
        return;
    };
    match teleport_with_back(&plugin.state, uuid, &top_loc) {
        Ok(()) => reply_msg(inv, "&aTeleported to the surface."),
        Err(e) => reply_msg(inv, &format!("&cTeleport failed: {e}")),
    }
}

pub fn cmd_kit(plugin: &AdminSuite, ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.kit") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let Some(kit_name) = args.split_whitespace().next() else {
        let st = std::sync::Arc::clone(&plugin.state);
        let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
            let _ = st.kits_gui.open_list(&st, pctx, uuid, 0);
            Ok(())
        });
        return;
    };
    let msg = claim_kit_for_player(&plugin.state, ctx, uuid, kit_name);
    reply_msg(inv, &msg);
}

pub fn cmd_kits(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, _args: &str) {
    if !has_perm(inv, "adminsuite.command.kits") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    if let soulshale_plugin::Sender::Player(uuid) = inv.sender() {
        let st = std::sync::Arc::clone(&plugin.state);
        let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
            let _ = st.kits_gui.open_list(&st, pctx, uuid, 0);
            Ok(())
        });
        return;
    }
    let names: Vec<String> = plugin
        .state
        .config
        .read()
        .kits
        .values()
        .map(|k| k.name.clone())
        .collect();
    if names.is_empty() {
        reply_msg(inv, "&eNo kits configured.");
        return;
    }
    reply_msg(
        inv,
        &format!("&6Available kits (&e{}&6): &f{}", names.len(), names.join(", ")),
    );
}

pub fn cmd_worth(plugin: &AdminSuite, ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.worth") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    if let Some(material) = args.split_whitespace().next() {
        match plugin.state.config.read().lookup_worth(material) {
            Some(price) => reply_msg(
                inv,
                &format!("&6{} &eis worth &a{:.2} &eeach.", material.to_ascii_uppercase(), price),
            ),
            None => reply_msg(inv, &format!("&cNo worth price set for '&6{material}&c'.")),
        }
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let Ok(stack) = ctx.entity(uuid).slot("weapon.mainhand") else {
        reply_msg(inv, "&cHold an item or specify /worth <material>.");
        return;
    };
    if stack.is_empty() {
        reply_msg(inv, "&cHold an item or specify /worth <material>.");
        return;
    }
    let Ok(key) = stack.kind() else {
        reply_msg(inv, "&cUnable to inspect item.");
        return;
    };
    let Ok(id) = key.name() else {
        reply_msg(inv, "&cUnable to resolve item key.");
        return;
    };
    let count = stack.count().unwrap_or(1);
    match plugin.state.config.read().lookup_worth(&id) {
        Some(unit) => {
            let total = unit * f64::from(count);
            reply_msg(
                inv,
                &format!(
                    "&6{id} x{count} &eis worth &a{total:.2} &e(&7{unit:.2} each&e)."
                ),
            );
        }
        None => reply_msg(inv, &format!("&c'{id}' has no sell price.")),
    }
}

pub fn cmd_sell(plugin: &AdminSuite, ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.sell") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let mode = args.split_whitespace().next().unwrap_or("hand").to_ascii_lowercase();
    let empty_stack = ItemStack::from_handle(item_stack::EMPTY);
    let mut pending_slots: Vec<(String, u32, f64)> = Vec::new();
    let mut sold_count = 0u32;
    let mut earned = 0.0f64;

    if mode == "all" {
        let holder = soulshale_plugin::abi::inventories::Holder {
            size: soulshale_plugin::abi::size_of::<soulshale_plugin::abi::inventories::Holder>(),
            kind: soulshale_plugin::abi::inventories::holder::ENTITY,
            entity: uuid,
            pos: soulshale_plugin::abi::BlockPos { x: 0, y: 0, z: 0 },
            world: soulshale_plugin::abi::WorldHandle::NONE,
            container: 0,
        };
        let mut raw_slots: [AbiItem; 36] = [item_stack::EMPTY; 36];
        if raw::inventories::slots(ctx, &holder, 0, &mut raw_slots).is_err() {
            reply_msg(inv, "&cFailed to read inventory.");
            return;
        }
        let cfg = plugin.state.config.read();
        for (i, handle) in raw_slots.iter().enumerate() {
            if *handle == item_stack::EMPTY {
                continue;
            }
            let stack = ItemStack::from_handle(*handle);
            let Ok(key) = stack.kind() else {
                continue;
            };
            let Ok(id) = key.name() else {
                continue;
            };
            if let Some(unit) = cfg.lookup_worth(&id)
                && unit > 0.0
            {
                let count = stack.count().unwrap_or(0);
                if count > 0 {
                    let value = unit * f64::from(count);
                    pending_slots.push((format!("container.{i}"), count, value));
                    sold_count += count;
                    earned += value;
                }
            }
        }
    } else {
        let Ok(stack) = ctx.entity(uuid).slot("weapon.mainhand") else {
            reply_msg(inv, "&cHold an item to sell.");
            return;
        };
        if stack.is_empty() {
            reply_msg(inv, "&cHold an item to sell.");
            return;
        }
        let Ok(key) = stack.kind() else {
            reply_msg(inv, "&cCannot sell that item.");
            return;
        };
        let Ok(id) = key.name() else {
            reply_msg(inv, "&cCannot resolve item key.");
            return;
        };
        let Some(unit) = plugin.state.config.read().lookup_worth(&id) else {
            reply_msg(inv, &format!("&c'{id}' cannot be sold."));
            return;
        };
        if unit <= 0.0 {
            reply_msg(inv, &format!("&c'{id}' cannot be sold."));
            return;
        }
        let count = stack.count().unwrap_or(0);
        if count > 0 {
            let value = unit * f64::from(count);
            pending_slots.push(("weapon.mainhand".to_owned(), count, value));
            sold_count = count;
            earned = value;
        }
    }

    if sold_count == 0 || !earned.is_finite() || earned <= 0.0 || pending_slots.is_empty() {
        reply_msg(inv, "&cNothing sellable found.");
        return;
    }

    // Confirm deposit succeeds BEFORE removing any items so failed/unavailable economy never causes item loss.
    match Economy::deposit(uuid, "", earned) {
        Ok(out) if out.is_done() => {}
        Ok(_) => {
            reply_msg(inv, "&cEconomy rejected deposit. Your items were not removed.");
            return;
        }
        Err(e) => {
            reply_msg(
                inv,
                &format!("&cEconomy unavailable ({e}). Your items were not removed."),
            );
            return;
        }
    }

    let mut deferred_slots: Vec<String> = Vec::new();
    for (slot_name, _, _) in pending_slots {
        match ctx.entity(uuid).set_slot(&slot_name, &empty_stack) {
            Ok(()) => {}
            Err(e) if e.code() == soulshale_plugin::ErrorCode::WrongOwner => {
                deferred_slots.push(slot_name);
            }
            Err(e) => {
                soulshale_plugin::warn!(
                    "adminsuite: failed to clear sold slot {slot_name} for {uuid:?}: {e}"
                );
            }
        }
    }
    if !deferred_slots.is_empty() {
        let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
            let empty = ItemStack::from_handle(item_stack::EMPTY);
            for slot_name in deferred_slots {
                let _ = pctx.entity(uuid).set_slot(&slot_name, &empty);
            }
            Ok(())
        });
    }

    reply_msg(
        inv,
        &format!("&aSold &e{sold_count} &aitem(s) for &6{earned:.2}&a!"),
    );
}

pub fn cmd_bal(_plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.bal") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let target_uuid: Uuid = if let Some(name) = args.split_whitespace().next() {
        if let Ok(p) = Player::find(name) {
            p.uuid()
        } else {
            reply_msg(inv, &format!("&cPlayer '&6{name}&c' is not online."));
            return;
        }
    } else if let Some(u) = require_player(inv) {
        u
    } else {
        return;
    };
    match Economy::balance(target_uuid, "") {
        Ok(bal) => {
            let formatted = Economy::format("", bal).unwrap_or_else(|_| format!("{bal:.2}"));
            reply_msg(inv, &format!("&6Balance: &a{formatted}"));
        }
        Err(_) => reply_msg(inv, "&cEconomy service (vaultcore) is not available."),
    }
}

pub fn cmd_ranks(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, _args: &str) {
    if !has_perm(inv, "adminsuite.command.ranks") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let reg = plugin.state.ranks.read();
    if reg.order.is_empty() {
        reply_msg(inv, "&eNo ranks configured in Settings/Ranks.yml.");
        return;
    }
    reply_msg(inv, &format!("&8=== &6Server Ranks ({}) &8===", reg.order.len()));
    for key in &reg.order {
        if let Some(r) = reg.ranks.get(key) {
            let next = if r.next_ranks.is_empty() {
                "Max".to_owned()
            } else {
                r.next_ranks.join(", ")
            };
            reply_msg(
                inv,
                &format!(
                    "&e{} &r({}) &7| Cost: &6{:.0} &7| Next: &f{next}",
                    r.name, r.display_name, r.money_cost
                ),
            );
        }
    }
}

pub fn cmd_rankup(plugin: &AdminSuite, ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.rankup") {
        reply_msg(inv, "&cNo permission.");
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let p = Player::new(uuid);
    let username = p.name().unwrap_or_else(|_| "Player".to_owned());
    let now = now_ms();
    let (cur_rank, playtime_secs) = if let Some(s) = plugin.state.sessions.get(&uuid.to_u128()) {
        (s.rank.clone(), s.live_playtime_ms(now) / 1_000)
    } else {
        let rec = plugin.state.storage.get_user_by_uuid(&format_uuid(uuid)).ok().flatten();
        (
            rec.as_ref().and_then(|r| r.rank.clone()),
            rec.map_or(0, |r| r.total_play_time / 1_000),
        )
    };
    let reg = plugin.state.ranks.read().clone();
    let nexts = reg.next_ranks_for(cur_rank.as_deref());
    if nexts.is_empty() {
        reply_msg(inv, "&aYou are already at the highest rank!");
        return;
    }
    let chosen = if let Some(wanted) = args.split_whitespace().next() {
        nexts.into_iter().find(|r| r.name.eq_ignore_ascii_case(wanted))
    } else if nexts.len() == 1 {
        Some(nexts[0])
    } else {
        let opts: Vec<&str> = nexts.iter().map(|r| r.name.as_str()).collect();
        reply_msg(
            inv,
            &format!("&eMultiple next ranks available: &6{}&e. Use &a/rankup <rank>&e.", opts.join(", ")),
        );
        return;
    };
    let Some(target) = chosen else {
        reply_msg(inv, "&cInvalid next rank specified.");
        return;
    };

    let balance = Economy::balance(uuid, "").unwrap_or(0.0);
    let xp_levels = ctx.player(uuid).xp_level().unwrap_or(0);
    let rank_ctx = crate::ranks::PlayerRankContext {
        current_rank: cur_rank,
        playtime_secs,
        balance,
        xp_levels,
        votes: 0,
        permissions: Vec::new(),
    };
    let Some(check) = reg.check_eligibility(&rank_ctx, &target.name, |node| {
        p.has_permission(node).unwrap_or(false)
    }) else {
        reply_msg(inv, "&cTarget rank is disabled.");
        return;
    };
    if !check.eligible {
        reply_msg(
            inv,
            &format!("&cCannot rank up to &6{}&c. Missing: &e{}", target.name, check.missing.join(", ")),
        );
        return;
    }
    if target.money_cost > 0.0 {
        if !target.money_cost.is_finite() {
            reply_msg(inv, "&cInvalid rankup cost configured.");
            return;
        }
        match Economy::withdraw(uuid, "", target.money_cost) {
            Ok(out) if out.is_done() => {}
            _ => {
                reply_msg(inv, "&cFailed to charge rankup cost (economy unavailable or insufficient funds).");
                return;
            }
        }
    }
    if target.exp_cost > 0 {
        let _ = ctx.player(uuid).set_xp_level(xp_levels.saturating_sub(target.exp_cost).max(0));
    }
    if let Err(e) = plugin.state.set_rank(uuid, &username, &target.name) {
        reply_msg(inv, &format!("&cFailed to save rank: {e}"));
        return;
    }
    run_rankup_commands(&target.commands, &username, &target.display_name);
    reply_msg(
        inv,
        &format!("&aCongratulations! Ranked up to &r{}&a!", target.display_name),
    );
}

#[cfg(test)]
mod tests {
    use super::parse_coord_token;

    #[test]
    fn parse_coord_token_supports_absolute_and_relative() {
        assert_eq!(parse_coord_token("621.5", 10.0), Some(621.5));
        assert_eq!(parse_coord_token("-42", 10.0), Some(-42.0));
        assert_eq!(parse_coord_token("~", 140.0), Some(140.0));
        assert_eq!(parse_coord_token("~12.5", 100.0), Some(112.5));
        assert_eq!(parse_coord_token("~-5", 100.0), Some(95.0));
        assert_eq!(parse_coord_token("Player09543", 10.0), None);
        assert_eq!(parse_coord_token("~abc", 10.0), None);
    }
}
