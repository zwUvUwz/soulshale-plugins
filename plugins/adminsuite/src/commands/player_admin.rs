//! Player admin commands: fly, god, heal, feed, speed, gm/gamemode, nick, invsee,
//! ender, clear, repair, hat, workbench, anvil, trash, seen, whois, afk,
//! suicide, ptime, pweather (`/as playtime` lives in `suite.rs` so the dedicated
//! `playtime` plugin owns `/playtime` cleanly without collision).

use soulshale_plugin::abi::game_mode;
use soulshale_plugin::abi::inventories::{Holder, holder};
use soulshale_plugin::abi::item_stack;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, ItemStack, Load, Menu, Player, raw};

use crate::AdminSuite;
use crate::commands::{
    has_perm, register_alias, register_alias_with_suggest, reply_msg, require_player,
    resolve_online_player,
};
use crate::model::{format_duration_ms, format_uuid, now_ms};

/// Registers all player admin commands.
pub fn register(load: &mut Load<AdminSuite, Concurrent>) -> Result<()> {
    register_alias(load, "fly", cmd_fly);
    register_alias(load, "god", cmd_god);
    register_alias(load, "heal", cmd_heal);
    register_alias(load, "feed", cmd_feed);
    register_alias(load, "speed", cmd_speed);
    register_alias_with_suggest(load, "gm", cmd_gamemode, |_p, _c, _req| {
        Ok(vec![
            "0".into(),
            "1".into(),
            "2".into(),
            "3".into(),
            "survival".into(),
            "creative".into(),
            "adventure".into(),
            "spectator".into(),
        ])
    });
    register_alias(load, "gamemode", cmd_gamemode);
    register_alias(load, "nick", cmd_nick);
    register_alias(load, "invsee", cmd_invsee);
    register_alias(load, "ender", cmd_ender);
    register_alias(load, "clear", cmd_clear);
    register_alias(load, "repair", cmd_repair);
    register_alias(load, "hat", cmd_hat);
    register_alias(load, "workbench", cmd_workbench);
    register_alias(load, "anvil", cmd_anvil);
    register_alias(load, "trash", cmd_trash);
    register_alias(load, "seen", cmd_seen);
    register_alias(load, "whois", cmd_whois);
    register_alias(load, "afk", cmd_afk);
    register_alias(load, "suicide", cmd_suicide);
    register_alias(load, "ptime", cmd_ptime);
    register_alias(load, "pweather", cmd_pweather);
    Ok(())
}

fn tr(plugin: &AdminSuite, key: &str, vars: &[(&str, &str)]) -> String {
    plugin.state.i18n.get(key, vars)
}

fn target_self_or_arg(
    plugin: &AdminSuite,
    inv: &Invocation<'_>,
    args: &str,
) -> Option<(soulshale_plugin::abi::Uuid, String)> {
    if let Some(name) = args.split_whitespace().next() {
        let found = resolve_online_player(&plugin.state, name);
        if found.is_none() {
            reply_msg(inv, &tr(plugin, "common.player_offline", &[("player", name)]));
        }
        found
    } else {
        let u = require_player(inv)?;
        let name = Player::new(u).name().unwrap_or_else(|_| "Player".to_owned());
        Some((u, name))
    }
}

pub fn cmd_fly(plugin: &AdminSuite, ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.fly") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    let Some((target, name)) = target_self_or_arg(plugin, inv, args) else {
        return;
    };
    let pm = ctx.player(target);
    if let Ok(cur) = pm.may_fly() {
        let next = !cur;
        let _ = pm.set_may_fly(next);
        if !next {
            let _ = pm.set_flying(false);
        }
        plugin.state.set_flying(target, next);
        let state_txt = tr(
            plugin,
            if next { "common.enabled" } else { "common.disabled" },
            &[],
        );
        reply_msg(
            inv,
            &tr(plugin, "cmd.fly.toggled", &[("state", &state_txt), ("player", &name)]),
        );
        return;
    }
    let st = std::sync::Arc::clone(&plugin.state);
    let _ = scheduler::run_on(Owner::of_entity(target), 0, move |pctx| {
        let pm = pctx.player(target);
        let next = !pm.may_fly().unwrap_or(false);
        let _ = pm.set_may_fly(next);
        if !next {
            let _ = pm.set_flying(false);
        }
        st.set_flying(target, next);
        Ok(())
    });
    reply_msg(inv, &tr(plugin, "cmd.fly.queued", &[("player", &name)]));
}

pub fn cmd_god(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.god") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    let Some((target, name)) = target_self_or_arg(plugin, inv, args) else {
        return;
    };
    let next = !plugin.state.is_god(target);
    plugin.state.set_god(target, next);
    let state_txt = tr(
        plugin,
        if next { "common.enabled" } else { "common.disabled" },
        &[],
    );
    reply_msg(
        inv,
        &tr(plugin, "cmd.god.toggled", &[("state", &state_txt), ("player", &name)]),
    );
}

pub fn cmd_heal(plugin: &AdminSuite, ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.heal") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    let Some((target, name)) = target_self_or_arg(plugin, inv, args) else {
        return;
    };
    let pm = ctx.player(target);
    if let Ok(max_hp) = pm.max_health() {
        let _ = pm.set_health(max_hp);
        let _ = pm.set_food(20);
        let _ = pm.set_saturation(20.0);
        let _ = pm.set_fire_ticks(0);
    } else {
        let _ = scheduler::run_on(Owner::of_entity(target), 0, move |pctx| {
            let pm = pctx.player(target);
            let max_hp = pm.max_health().unwrap_or(20.0);
            let _ = pm.set_health(max_hp);
            let _ = pm.set_food(20);
            let _ = pm.set_saturation(20.0);
            let _ = pm.set_fire_ticks(0);
            Ok(())
        });
    }
    reply_msg(inv, &tr(plugin, "cmd.heal.ok", &[("player", &name)]));
}

pub fn cmd_feed(plugin: &AdminSuite, ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.feed") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    let Some((target, name)) = target_self_or_arg(plugin, inv, args) else {
        return;
    };
    let pm = ctx.player(target);
    if pm.set_food(20).is_ok() {
        let _ = pm.set_saturation(20.0);
        let _ = pm.set_exhaustion(0.0);
    } else {
        let _ = scheduler::run_on(Owner::of_entity(target), 0, move |pctx| {
            let pm = pctx.player(target);
            let _ = pm.set_food(20);
            let _ = pm.set_saturation(20.0);
            let _ = pm.set_exhaustion(0.0);
            Ok(())
        });
    }
    reply_msg(inv, &tr(plugin, "cmd.feed.ok", &[("player", &name)]));
}

pub fn cmd_speed(plugin: &AdminSuite, ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.speed") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let mut parts = args.split_whitespace();
    let Some(val_str) = parts.next() else {
        reply_msg(inv, &tr(plugin, "cmd.speed.usage", &[]));
        return;
    };
    let Ok(level) = val_str.parse::<f64>() else {
        reply_msg(inv, &tr(plugin, "cmd.speed.invalid", &[]));
        return;
    };
    if !level.is_finite() {
        reply_msg(inv, &tr(plugin, "cmd.speed.invalid", &[]));
        return;
    }
    let clamped = level.clamp(0.0, 10.0);
    let speed_str = format!("{clamped:.1}");
    let target = if let Some(tname) = parts.next() {
        let Some((u, _)) = resolve_online_player(&plugin.state, tname) else {
            reply_msg(inv, &tr(plugin, "common.player_offline", &[("player", tname)]));
            return;
        };
        u
    } else {
        uuid
    };
    let pm = ctx.player(target);
    if let Ok(is_flying) = pm.flying() {
        if is_flying {
            let _ = pm.set_fly_speed((0.05 * (clamped / 1.0)).clamp(0.0, 1.0));
            reply_msg(inv, &tr(plugin, "cmd.speed.fly_set", &[("speed", &speed_str)]));
        } else {
            let _ = pm.set_walk_speed((0.1 * (clamped / 1.0)).clamp(0.0, 1.0));
            reply_msg(inv, &tr(plugin, "cmd.speed.walk_set", &[("speed", &speed_str)]));
        }
        return;
    }
    let _ = scheduler::run_on(Owner::of_entity(target), 0, move |pctx| {
        let pm = pctx.player(target);
        if pm.flying().unwrap_or(false) {
            let _ = pm.set_fly_speed((0.05 * (clamped / 1.0)).clamp(0.0, 1.0));
        } else {
            let _ = pm.set_walk_speed((0.1 * (clamped / 1.0)).clamp(0.0, 1.0));
        }
        Ok(())
    });
    reply_msg(inv, &tr(plugin, "cmd.speed.set", &[("speed", &speed_str)]));
}

pub fn cmd_gamemode(plugin: &AdminSuite, ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.gm") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    let mut parts = args.split_whitespace();
    let Some(mode_str) = parts.next() else {
        reply_msg(inv, &tr(plugin, "cmd.gamemode.usage", &[]));
        return;
    };
    let (mode, label) = match mode_str.to_ascii_lowercase().as_str() {
        "0" | "s" | "survival" => (game_mode::SURVIVAL, "Survival"),
        "1" | "c" | "creative" => (game_mode::CREATIVE, "Creative"),
        "2" | "a" | "adventure" => (game_mode::ADVENTURE, "Adventure"),
        "3" | "sp" | "spectator" => (game_mode::SPECTATOR, "Spectator"),
        _ => {
            reply_msg(inv, &tr(plugin, "cmd.gamemode.unknown", &[]));
            return;
        }
    };
    let target = if let Some(tname) = parts.next() {
        let Some((u, n)) = resolve_online_player(&plugin.state, tname) else {
            reply_msg(inv, &tr(plugin, "common.player_offline", &[("player", tname)]));
            return;
        };
        (u, n)
    } else {
        let Some(u) = require_player(inv) else {
            return;
        };
        let n = Player::new(u).name().unwrap_or_else(|_| "Player".to_owned());
        (u, n)
    };
    if ctx.player(target.0).set_game_mode(i64::from(mode)).is_err() {
        let t_uuid = target.0;
        let _ = scheduler::run_on(Owner::of_entity(t_uuid), 0, move |pctx| {
            let _ = pctx.player(t_uuid).set_game_mode(i64::from(mode));
            Ok(())
        });
    }
    reply_msg(
        inv,
        &tr(plugin, "cmd.gamemode.set", &[("player", &target.1), ("mode", label)]),
    );
}

pub fn cmd_nick(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.nick") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let trimmed = args.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("off") || trimmed.eq_ignore_ascii_case("reset") {
        plugin.state.set_nickname(uuid, None);
        reply_msg(inv, &tr(plugin, "cmd.nick.reset", &[]));
    } else {
        let nick_cfg = plugin.state.config.read().core.nickname.clone();
        let plain_len = trimmed.chars().count();
        if !has_perm(inv, "adminsuite.command.nick.bypass") {
            if plain_len < nick_cfg.min_length || plain_len > nick_cfg.max_length {
                let min_s = nick_cfg.min_length.to_string();
                let max_s = nick_cfg.max_length.to_string();
                reply_msg(
                    inv,
                    &tr(plugin, "cmd.nick.length", &[("min", &min_s), ("max", &max_s)]),
                );
                return;
            }
            if nick_cfg.blacklist.contains(&trimmed.to_ascii_lowercase()) {
                reply_msg(inv, &tr(plugin, "cmd.nick.blacklisted", &[]));
                return;
            }
        }
        plugin.state.set_nickname(uuid, Some(trimmed));
        reply_msg(inv, &tr(plugin, "cmd.nick.set", &[("nick", trimmed)]));
    }
}

pub fn cmd_invsee(plugin: &AdminSuite, ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.invsee") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    let Some(viewer) = require_player(inv) else {
        return;
    };
    let Some(target_name) = args.split_whitespace().next() else {
        reply_msg(inv, &tr(plugin, "cmd.invsee.usage", &[]));
        return;
    };
    let Some((target, actual_name)) = resolve_online_player(&plugin.state, target_name) else {
        reply_msg(inv, &tr(plugin, "common.player_offline", &[("player", target_name)]));
        return;
    };
    let holder = Holder {
        size: soulshale_plugin::abi::size_of::<Holder>(),
        kind: holder::ENTITY,
        entity: target,
        pos: soulshale_plugin::abi::BlockPos { x: 0, y: 0, z: 0 },
        world: soulshale_plugin::abi::WorldHandle::NONE,
        container: 0,
    };
    let mut raw_slots = [item_stack::EMPTY; 41];
    let _ = raw::inventories::slots(ctx, &holder, 0, &mut raw_slots);
    let title = tr(plugin, "cmd.invsee.title", &[("player", &actual_name)]);
    let mut menu = Menu::chest(5, Text::legacy(&title));
    for (idx, h) in raw_slots.iter().enumerate() {
        if *h != item_stack::EMPTY {
            menu = menu.set(idx as u32, ItemStack::from_handle(*h));
        }
    }
    let st = std::sync::Arc::clone(&plugin.state);
    let _ = scheduler::run_on(Owner::of_entity(viewer), 0, move |pctx| {
        if let Ok(cid) = pctx.player(viewer).open(&menu) {
            st.admin_menus.open(
                viewer,
                cid,
                "invsee",
                "minecraft:generic_9x5",
                crate::state::AdminMenuKind::InvSee,
            );
        }
        Ok(())
    });
}

pub fn cmd_ender(plugin: &AdminSuite, ctx: &Ctx<'_>, inv: &Invocation<'_>, _args: &str) {
    if !has_perm(inv, "adminsuite.command.ender") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let title = tr(plugin, "cmd.ender.title", &[]);
    let mut menu = Menu::chest(3, Text::legacy(&title));
    for i in 0..27u32 {
        if let Ok(stack) = ctx.entity(uuid).slot(&format!("enderchest.{i}"))
            && !stack.is_empty()
        {
            menu = menu.set(i, stack);
        }
    }
    let st = std::sync::Arc::clone(&plugin.state);
    let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
        if let Ok(cid) = pctx.player(uuid).open(&menu) {
            st.admin_menus.open(
                uuid,
                cid,
                "ender",
                "minecraft:generic_9x3",
                crate::state::AdminMenuKind::EnderChest,
            );
        }
        Ok(())
    });
}

pub fn cmd_clear(plugin: &AdminSuite, ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.clear") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    let Some((target, name)) = target_self_or_arg(plugin, inv, args) else {
        return;
    };
    let empty = ItemStack::from_handle(item_stack::EMPTY);
    let mut cleared = 0u32;
    let mut wrong_owner = false;
    for i in 0..36 {
        let slot = format!("container.{i}");
        match ctx.entity(target).set_slot(&slot, &empty) {
            Ok(()) => cleared += 1,
            Err(e) if e.code() == soulshale_plugin::ErrorCode::WrongOwner => {
                wrong_owner = true;
                break;
            }
            Err(_) => {}
        }
    }
    if wrong_owner {
        let _ = scheduler::run_on(Owner::of_entity(target), 0, move |pctx| {
            let empty = ItemStack::from_handle(item_stack::EMPTY);
            for i in 0..36 {
                let _ = pctx.entity(target).set_slot(&format!("container.{i}"), &empty);
            }
            Ok(())
        });
        reply_msg(inv, &tr(plugin, "cmd.clear.queued", &[("player", &name)]));
        return;
    }
    let cleared_s = cleared.to_string();
    reply_msg(
        inv,
        &tr(plugin, "cmd.clear.ok", &[("player", &name), ("slots", &cleared_s)]),
    );
}

pub fn cmd_repair(plugin: &AdminSuite, ctx: &Ctx<'_>, inv: &Invocation<'_>, _args: &str) {
    if !has_perm(inv, "adminsuite.command.repair") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let Ok(stack) = ctx.entity(uuid).slot("weapon.mainhand") else {
        reply_msg(inv, &tr(plugin, "cmd.repair.hold_item", &[]));
        return;
    };
    if stack.is_empty() {
        reply_msg(inv, &tr(plugin, "cmd.repair.hold_item", &[]));
        return;
    }
    let _ = stack.set_component("minecraft:damage", "0");
    let _ = ctx.entity(uuid).set_slot("weapon.mainhand", &stack);
    reply_msg(inv, &tr(plugin, "cmd.repair.ok", &[]));
}

pub fn cmd_hat(plugin: &AdminSuite, ctx: &Ctx<'_>, inv: &Invocation<'_>, _args: &str) {
    if !has_perm(inv, "adminsuite.command.hat") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let _ = raw::inventories::swap_slots(ctx, uuid, "weapon.mainhand", "armor.head");
    reply_msg(inv, &tr(plugin, "cmd.hat.ok", &[]));
}

pub fn cmd_workbench(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, _args: &str) {
    if !has_perm(inv, "adminsuite.command.workbench") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let title = tr(plugin, "cmd.workbench.title", &[]);
    let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
        let menu = Menu::new("minecraft:crafting", Text::plain(&title));
        let _ = pctx.player(uuid).open(&menu);
        Ok(())
    });
}

pub fn cmd_anvil(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, _args: &str) {
    if !has_perm(inv, "adminsuite.command.anvil") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let title = tr(plugin, "cmd.anvil.title", &[]);
    let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
        let menu = Menu::new("minecraft:anvil", Text::plain(&title));
        let _ = pctx.player(uuid).open(&menu);
        Ok(())
    });
}

pub fn cmd_trash(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, _args: &str) {
    if !has_perm(inv, "adminsuite.command.trash") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let title = tr(plugin, "cmd.trash.title", &[]);
    let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
        let menu = Menu::chest(4, Text::legacy(&title));
        let _ = pctx.player(uuid).open(&menu);
        Ok(())
    });
}

pub fn cmd_seen(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.seen") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    let Some(target) = args.split_whitespace().next() else {
        reply_msg(inv, &tr(plugin, "cmd.seen.usage", &[]));
        return;
    };
    let Some(rec) = plugin.state.find_user_record(target) else {
        reply_msg(inv, &tr(plugin, "common.no_record", &[("player", target)]));
        return;
    };
    let now = now_ms();
    let online = plugin.state.online_names.contains_key(&rec.username.to_ascii_lowercase());
    let status = tr(
        plugin,
        if online { "cmd.seen.online" } else { "cmd.seen.offline" },
        &[],
    );
    let last_ts = if online { rec.last_login_time } else { rec.last_logoff_time.max(rec.last_login_time) };
    let ago = if last_ts > 0 {
        let dur = format_duration_ms((now - last_ts).max(1_000));
        tr(plugin, "cmd.seen.ago", &[("duration", &dur)])
    } else {
        tr(plugin, "cmd.seen.never", &[])
    };
    let playtime = format_duration_ms(rec.total_play_time);
    reply_msg(
        inv,
        &tr(
            plugin,
            "cmd.seen.line",
            &[
                ("player", &rec.username),
                ("status", &status),
                ("ago", &ago),
                ("playtime", &playtime),
            ],
        ),
    );
}

pub fn cmd_whois(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.whois") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    let Some(target) = args.split_whitespace().next() else {
        reply_msg(inv, &tr(plugin, "cmd.whois.usage", &[]));
        return;
    };
    let Some(rec) = plugin.state.find_user_record(target) else {
        reply_msg(inv, &tr(plugin, "common.no_record", &[("player", target)]));
        return;
    };
    let now = now_ms();
    let nick = rec.nickname.as_deref().unwrap_or(&rec.username);
    let homes = rec.homes_map().len().to_string();
    let playtime = format_duration_ms(rec.total_play_time);
    let banned = rec.is_banned(now).to_string();
    let muted = rec.active_mute(now).is_some().to_string();
    let jailed = rec.is_jailed(now).to_string();
    reply_msg(inv, &tr(plugin, "cmd.whois.header", &[("player", &rec.username)]));
    reply_msg(inv, &tr(plugin, "cmd.whois.uuid", &[("uuid", &rec.player_uuid)]));
    reply_msg(
        inv,
        &tr(
            plugin,
            "cmd.whois.summary",
            &[("nick", nick), ("homes", &homes), ("playtime", &playtime)],
        ),
    );
    reply_msg(
        inv,
        &tr(
            plugin,
            "cmd.whois.flags",
            &[("banned", &banned), ("muted", &muted), ("jailed", &jailed)],
        ),
    );
    if let Some(ref loc) = rec.logout_location {
        reply_msg(inv, &tr(plugin, "cmd.whois.last_loc", &[("loc", loc)]));
    }
}

pub fn cmd_playtime(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.playtime") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    let now = now_ms();
    if let Some(name) = args.split_whitespace().next() {
        let Some(rec) = plugin.state.find_user_record(name) else {
            reply_msg(inv, &tr(plugin, "common.no_record", &[("player", name)]));
            return;
        };
        let pt = format_duration_ms(rec.total_play_time);
        reply_msg(
            inv,
            &tr(plugin, "cmd.playtime.other", &[("player", &rec.username), ("playtime", &pt)]),
        );
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let ms = if let Some(s) = plugin.state.sessions.get(&uuid.to_u128()) {
        s.live_playtime_ms(now)
    } else {
        plugin
            .state
            .storage
            .get_user_by_uuid(&format_uuid(uuid))
            .ok()
            .flatten()
            .map_or(0, |r| r.total_play_time)
    };
    let pt = format_duration_ms(ms);
    reply_msg(inv, &tr(plugin, "cmd.playtime.self", &[("playtime", &pt)]));
}

pub fn cmd_afk(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, _args: &str) {
    if !has_perm(inv, "adminsuite.command.afk") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let now_afk = plugin.state.toggle_afk(uuid);
    let name = Player::new(uuid).name().unwrap_or_else(|_| "Player".to_owned());
    let key = if now_afk { "cmd.afk.on" } else { "cmd.afk.off" };
    let msg = tr(plugin, key, &[("player", &name)]);
    let _ = soulshale_plugin::server::broadcast(Text::legacy(&msg));
}

pub fn cmd_suicide(plugin: &AdminSuite, ctx: &Ctx<'_>, inv: &Invocation<'_>, _args: &str) {
    if !has_perm(inv, "adminsuite.command.suicide") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let _ = ctx.entity(uuid).set_health(0.0);
}

pub fn cmd_ptime(plugin: &AdminSuite, ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.ptime") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let token = args.split_whitespace().next().unwrap_or("reset").to_ascii_lowercase();
    let pm = ctx.player(uuid);
    match token.as_str() {
        "reset" | "world" => {
            let _ = pm.set_time(0);
            let _ = plugin.state.storage.set_ptime(&format_uuid(uuid), -1);
            reply_msg(inv, &tr(plugin, "cmd.ptime.reset", &[]));
        }
        "day" => {
            let _ = pm.set_time_fixed(1_000);
            let _ = plugin.state.storage.set_ptime(&format_uuid(uuid), 1_000);
            reply_msg(inv, &tr(plugin, "cmd.ptime.fixed", &[("time", "day")]));
        }
        "noon" => {
            let _ = pm.set_time_fixed(6_000);
            let _ = plugin.state.storage.set_ptime(&format_uuid(uuid), 6_000);
            reply_msg(inv, &tr(plugin, "cmd.ptime.fixed", &[("time", "noon")]));
        }
        "night" => {
            let _ = pm.set_time_fixed(13_000);
            let _ = plugin.state.storage.set_ptime(&format_uuid(uuid), 13_000);
            reply_msg(inv, &tr(plugin, "cmd.ptime.fixed", &[("time", "night")]));
        }
        "midnight" => {
            let _ = pm.set_time_fixed(18_000);
            let _ = plugin.state.storage.set_ptime(&format_uuid(uuid), 18_000);
            reply_msg(inv, &tr(plugin, "cmd.ptime.fixed", &[("time", "midnight")]));
        }
        other => match other.parse::<i64>() {
            Ok(ticks) => {
                let _ = pm.set_time_fixed(ticks);
                let _ = plugin.state.storage.set_ptime(&format_uuid(uuid), ticks);
                let t = ticks.to_string();
                reply_msg(inv, &tr(plugin, "cmd.ptime.set", &[("ticks", &t)]));
            }
            Err(_) => reply_msg(inv, &tr(plugin, "cmd.ptime.usage", &[])),
        },
    }
}

pub fn cmd_pweather(plugin: &AdminSuite, ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.pweather") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    let Some(uuid) = require_player(inv) else {
        return;
    };
    let token = args.split_whitespace().next().unwrap_or("reset").to_ascii_lowercase();
    let pm = ctx.player(uuid);
    match token.as_str() {
        "reset" | "world" => {
            let _ = pm.set_weather(0);
            reply_msg(inv, &tr(plugin, "cmd.pweather.reset", &[]));
        }
        "clear" | "sun" => {
            let _ = pm.set_weather(1);
            reply_msg(inv, &tr(plugin, "cmd.pweather.set", &[("weather", "clear")]));
        }
        "rain" | "storm" | "downfall" => {
            let _ = pm.set_weather(2);
            reply_msg(inv, &tr(plugin, "cmd.pweather.set", &[("weather", "rain")]));
        }
        _ => reply_msg(inv, &tr(plugin, "cmd.pweather.usage", &[])),
    }
}
