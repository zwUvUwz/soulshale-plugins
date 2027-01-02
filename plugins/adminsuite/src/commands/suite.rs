//! `/as <subcmd>` master dispatcher plus standalone `/hologram` & `/holo` aliases.
//!
//! Subcommands: `tps`, `status`, `reload`, `version`, `info`, `seen`, `whois`, `playtime`,
//! `homes`, `warp`, `warps`, `pw`, `kits`, `worth`, `ban`, `mute`, `jail`, `afk`, `vanish`,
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
    register_alias(load, "tps", cmd_tps_alias);
    register_alias(load, "hologram", cmd_hologram);
    register_alias(load, "holo", cmd_hologram);
    Ok(())
}

/// Max samples retained for the 15-minute TPS timeline graph (`180 * 5s = 900s = 15m`).
const TPS_HISTORY_CAP: usize = 180;
/// Number of vertical `|` bars rendered in the `AVG [...]` timeline graph.
const TPS_GRAPH_BARS: usize = 80;

static TPS_HISTORY: std::sync::OnceLock<parking_lot::Mutex<std::collections::VecDeque<f64>>> =
    std::sync::OnceLock::new();

fn tps_history() -> &'static parking_lot::Mutex<std::collections::VecDeque<f64>> {
    TPS_HISTORY.get_or_init(|| {
        parking_lot::Mutex::new(std::collections::VecDeque::with_capacity(TPS_HISTORY_CAP))
    })
}

/// Records one TPS sample into the 15-minute rolling history buffer.
pub fn record_tps_sample(tps: f64) {
    let mut hist = tps_history().lock();
    if hist.len() >= TPS_HISTORY_CAP {
        let _ = hist.pop_front();
    }
    hist.push_back(tps.clamp(0.0, 20.0));
}

/// Starts the lightweight 5-second TPS history sampler (180 samples = 15 minutes).
pub fn start_tps_sampler() -> Result<soulshale_plugin::scheduler::TaskId> {
    if let Ok(s) = soulshale_plugin::server::stats() {
        record_tps_sample(s.tps);
    }
    soulshale_plugin::scheduler::every(
        soulshale_plugin::Owner::Global,
        100,
        100,
        move |_ctx| {
            if let Ok(s) = soulshale_plugin::server::stats() {
                record_tps_sample(s.tps);
            }
            Ok(())
        },
    )
}

/// 4 evenly spaced color tiers (steps of 5 TPS):
/// `15..=20` => `§a`, `10..15` => `§e`, `5..10` => `§6`, `0..5` => `§c`.
fn color_for_tps(tps: f64) -> &'static str {
    let v = tps.clamp(0.0, 20.0);
    if v >= 15.0 {
        "§a"
    } else if v >= 10.0 {
        "§e"
    } else if v >= 5.0 {
        "§6"
    } else {
        "§c"
    }
}

fn format_tps_num(tps: f64) -> String {
    let v = tps.clamp(0.0, 20.0);
    if v >= 19.95 {
        "20".to_owned()
    } else {
        format!("{v:.1}")
    }
}

/// Renders an 80-bar CMI-style 15-minute TPS timeline graph using only colored `|` glyphs.
/// Oldest samples sit on the left, newest on the right; unrecorded buckets render in `§8|`.
fn tps_timeline_graph(samples: &[f64], width: usize) -> String {
    let mut out = String::with_capacity(width * 2 + 16);
    let mut last_col = "";
    let total = samples.len();
    for i in 0..width {
        let bucket = if total == 0 {
            None
        } else if total <= width {
            let offset = width - total;
            if i < offset {
                None
            } else {
                Some(samples[i - offset])
            }
        } else {
            let start = i * total / width;
            let end = ((i + 1) * total / width).max(start + 1).min(total);
            let sum: f64 = samples[start..end].iter().sum();
            Some(sum / ((end - start) as f64))
        };
        let col = match bucket {
            Some(v) => color_for_tps(v),
            None => "§8",
        };
        if col != last_col {
            out.push_str(col);
            last_col = col;
        }
        out.push('|');
    }
    out
}

fn cmd_tps_alias(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, _args: &str) {
    show_tps(plugin, inv);
}

fn show_tps(plugin: &AdminSuite, inv: &Invocation<'_>) {
    if !has_perm(inv, "adminsuite.command.tps") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    match soulshale_plugin::server::stats() {
        Ok(s) => {
            use soulshale_plugin::raw;
            let base = s.tps.clamp(0.0, 20.0);
            let w5s = raw::server::tick_window(100, 95.0).ok();
            let w1m = raw::server::tick_window(1200, 95.0).ok();
            let w5m = raw::server::tick_window(6000, 95.0).ok();
            let w15m = raw::server::tick_window(18000, 95.0).ok();

            let t5s = w5s.as_ref().map_or(base, |w| w.tps.clamp(0.0, 20.0));
            let t1m = w1m.as_ref().map_or(base, |w| w.tps.clamp(0.0, 20.0));
            let t5m = w5m.as_ref().map_or(base, |w| w.tps.clamp(0.0, 20.0));
            let t15m = w15m.as_ref().map_or(base, |w| w.tps.clamp(0.0, 20.0));

            let snapshot: Vec<f64> = {
                let mut hist = tps_history().lock();
                if hist.is_empty() {
                    hist.push_back(t5s);
                }
                hist.iter().copied().collect()
            };
            let graph = tps_timeline_graph(&snapshot, TPS_GRAPH_BARS);

            let mspt_col = if s.mspt <= 40.0 {
                "§a"
            } else if s.mspt <= 50.0 {
                "§e"
            } else {
                "§c"
            };
            let res_line = match soulshale_plugin::server::resources() {
                Ok(r) => {
                    let ram = match (r.memory_used, r.memory_limit) {
                        (Some(u), Some(l)) => {
                            format!("{}/{}M", u / (1024 * 1024), l / (1024 * 1024))
                        }
                        (Some(u), None) => format!("{}M", u / (1024 * 1024)),
                        _ => "n/a".to_owned(),
                    };
                    let cpu = match (r.cpu_used, r.cpu_cores) {
                        (Some(u), Some(c)) => format!("{u:.2}/{c:.0}"),
                        (Some(u), None) => format!("{u:.2}"),
                        _ => "n/a".to_owned(),
                    };
                    format!(" §8| §7RAM: §f{ram} §8| §7CPU: §f{cpu}")
                }
                Err(_) => String::new(),
            };

            reply_msg(inv, "§8§m──────────§r §6TPS Monitor §8§m──────────");
            reply_msg(
                inv,
                &format!(
                    "§7TPS: §f5s: {}{} §8| §f1m: {}{} §8| §f5m: {}{} §8| §f15m: {}{}",
                    color_for_tps(t5s),
                    format_tps_num(t5s),
                    color_for_tps(t1m),
                    format_tps_num(t1m),
                    color_for_tps(t5m),
                    format_tps_num(t5m),
                    color_for_tps(t15m),
                    format_tps_num(t15m),
                ),
            );
            reply_msg(inv, &format!("§7AVG §8[{graph}§8]"));
            reply_msg(
                inv,
                &format!(
                    "§7MSPT: {mspt_col}{:.2}ms §8| §7Online: §f{}/{}{res_line}",
                    s.mspt, s.online, s.max_players
                ),
            );
        }
        Err(e) => {
            let err = e.to_string();
            reply_msg(inv, &tr(plugin, "suite.tps.err", &[("err", &err)]));
        }
    }
}

fn tr(plugin: &AdminSuite, key: &str, vars: &[(&str, &str)]) -> String {
    plugin.state.i18n.get(key, vars)
}

fn cmd_cmi(plugin: &AdminSuite, ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    let mut parts = args.splitn(2, char::is_whitespace);
    let sub = parts.next().unwrap_or("help").to_ascii_lowercase();
    let rest = parts.next().map(str::trim).unwrap_or("");

    match sub.as_str() {
        "" | "help" => show_help(plugin, inv),
        "tps" => {
            show_tps(plugin, inv);
        }
        "status" | "info" => {
            if !has_perm(inv, "adminsuite.command.status") {
                reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
                return;
            }
            let users = plugin.state.storage.count_users().unwrap_or(0).to_string();
            let online = plugin.state.sessions.len().to_string();
            let kits = plugin.state.config.read().kits.len().to_string();
            let worth = plugin.state.config.read().worth.len().to_string();
            let warps = plugin.state.playerwarps.storage.total_warp_count().unwrap_or(0).to_string();
            let holos = plugin.state.holograms.list().len().to_string();
            let ranks = plugin.state.ranks.read().order.len().to_string();
            let scheds = plugin.state.schedules.list().len().to_string();
            let source = plugin.state.source_dir.display().to_string();
            reply_msg(inv, &tr(plugin, "suite.status.header", &[]));
            reply_msg(inv, &tr(plugin, "suite.status.source", &[("source", &source)]));
            reply_msg(
                inv,
                &tr(
                    plugin,
                    "suite.status.users",
                    &[("users", &users), ("online", &online), ("warps", &warps)],
                ),
            );
            reply_msg(
                inv,
                &tr(
                    plugin,
                    "suite.status.modules",
                    &[
                        ("kits", &kits),
                        ("worth", &worth),
                        ("holos", &holos),
                        ("ranks", &ranks),
                        ("schedules", &scheds),
                    ],
                ),
            );
        }
        "reload" => {
            if !has_perm(inv, "adminsuite.command.reload") {
                reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
                return;
            }
            let warnings = plugin.state.reload_configs();
            let cfg = plugin.state.config.read();
            let kits = cfg.kits.len().to_string();
            let worth = cfg.worth.len().to_string();
            let warps = plugin.state.playerwarps.storage.total_warp_count().unwrap_or(0).to_string();
            let holos = plugin.state.holograms.list().len().to_string();
            let ranks = plugin.state.ranks.read().order.len().to_string();
            let schedules = plugin.state.schedules.list().len().to_string();
            let warns = warnings.len().to_string();
            reply_msg(
                inv,
                &tr(
                    plugin,
                    "suite.reload.ok",
                    &[
                        ("kits", &kits),
                        ("worth", &worth),
                        ("warps", &warps),
                        ("holos", &holos),
                        ("ranks", &ranks),
                        ("schedules", &schedules),
                        ("warnings", &warns),
                    ],
                ),
            );
        }
        "version" => {
            reply_msg(inv, &tr(plugin, "suite.version", &[]));
        }
        "gc" => {
            if !has_perm(inv, "adminsuite.command.gc") {
                reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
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
            }
            .to_string();
            let sessions = plugin.state.sessions.len().to_string();
            reply_msg(
                inv,
                &tr(plugin, "suite.gc.ok", &[("expired", &expired_tpa), ("sessions", &sessions)]),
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
        _ => show_help(plugin, inv),
    }
}

fn cmd_hologram(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.hologram") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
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
                reply_msg(inv, &tr(plugin, "suite.holo.empty", &[]));
                return;
            }
            let names: Vec<String> = list
                .iter()
                .map(|h| format!("{} ({} lines)", h.name, h.lines.len()))
                .collect();
            let count = list.len().to_string();
            let joined = names.join(", ");
            reply_msg(inv, &tr(plugin, "suite.holo.list", &[("count", &count), ("list", &joined)]));
        }
        "info" => {
            let Some(name) = arg1.filter(|s| !s.is_empty()) else {
                reply_msg(inv, &tr(plugin, "suite.holo.usage_info", &[]));
                return;
            };
            let Some(h) = plugin.state.holograms.get(name) else {
                reply_msg(inv, &tr(plugin, "suite.holo.not_found", &[("name", name)]));
                return;
            };
            let loc = h.location.format_cmi();
            reply_msg(inv, &tr(plugin, "suite.holo.info_header", &[("name", &h.name)]));
            reply_msg(inv, &tr(plugin, "suite.holo.info_loc", &[("loc", &loc)]));
            for (i, line) in h.lines.iter().enumerate() {
                reply_msg(inv, &format!("&7{}. &r{line}", i + 1));
            }
        }
        "create" => {
            let Some(uuid) = require_player(inv) else {
                return;
            };
            let Some(name) = arg1.filter(|s| !s.is_empty()) else {
                reply_msg(inv, &tr(plugin, "suite.holo.usage_create", &[]));
                return;
            };
            let Some(loc) = player_location(uuid) else {
                reply_msg(inv, &tr(plugin, "common.location_unknown", &[]));
                return;
            };
            let first_line = arg2
                .filter(|s| !s.is_empty())
                .unwrap_or("&6New Hologram")
                .to_owned();
            let def = HologramDef::new(name, loc, vec![first_line]);
            match plugin.state.holograms.create(def) {
                Ok(()) => {
                    reply_msg(inv, &tr(plugin, "suite.holo.created", &[("name", name)]));
                }
                Err(e) => {
                    let err = e.to_string();
                    reply_msg(inv, &tr(plugin, "suite.holo.create_err", &[("err", &err)]));
                }
            }
        }
        "delete" | "remove" => {
            let Some(name) = arg1.filter(|s| !s.is_empty()) else {
                reply_msg(inv, &tr(plugin, "suite.holo.usage_delete", &[]));
                return;
            };
            match plugin.state.holograms.delete(name) {
                Ok(true) => reply_msg(inv, &tr(plugin, "suite.holo.deleted", &[("name", name)])),
                Ok(false) => reply_msg(inv, &tr(plugin, "suite.holo.not_found", &[("name", name)])),
                Err(e) => {
                    let err = e.to_string();
                    reply_msg(inv, &tr(plugin, "suite.holo.delete_err", &[("err", &err)]));
                }
            }
        }
        "movehere" => {
            let Some(uuid) = require_player(inv) else {
                return;
            };
            let Some(name) = arg1.filter(|s| !s.is_empty()) else {
                reply_msg(inv, &tr(plugin, "suite.holo.usage_movehere", &[]));
                return;
            };
            let Some(loc) = player_location(uuid) else {
                reply_msg(inv, &tr(plugin, "common.location_unknown", &[]));
                return;
            };
            match plugin.state.holograms.move_to(name, loc) {
                Ok(true) => reply_msg(inv, &tr(plugin, "suite.holo.moved", &[("name", name)])),
                Ok(false) => reply_msg(inv, &tr(plugin, "suite.holo.not_found", &[("name", name)])),
                Err(e) => {
                    let err = e.to_string();
                    reply_msg(inv, &tr(plugin, "suite.holo.move_err", &[("err", &err)]));
                }
            }
        }
        "addline" => {
            let (Some(name), Some(text)) = (arg1, arg2.filter(|s| !s.is_empty())) else {
                reply_msg(inv, &tr(plugin, "suite.holo.usage_addline", &[]));
                return;
            };
            match plugin.state.holograms.add_line(name, text.to_owned()) {
                Ok(Some(n)) => {
                    let line_s = n.to_string();
                    reply_msg(
                        inv,
                        &tr(plugin, "suite.holo.addline_ok", &[("line", &line_s), ("name", name)]),
                    );
                }
                Ok(None) => reply_msg(inv, &tr(plugin, "suite.holo.not_found", &[("name", name)])),
                Err(e) => {
                    let err = e.to_string();
                    reply_msg(inv, &tr(plugin, "suite.holo.op_err", &[("err", &err)]));
                }
            }
        }
        "setline" => {
            let (Some(name), Some(rest_text)) = (arg1, arg2) else {
                reply_msg(inv, &tr(plugin, "suite.holo.usage_setline", &[]));
                return;
            };
            let mut subp = rest_text.splitn(2, char::is_whitespace);
            let (Some(idx_s), Some(text)) = (subp.next(), subp.next()) else {
                reply_msg(inv, &tr(plugin, "suite.holo.usage_setline", &[]));
                return;
            };
            let Ok(idx) = idx_s.parse::<usize>() else {
                reply_msg(inv, &tr(plugin, "suite.holo.idx_invalid", &[]));
                return;
            };
            match plugin.state.holograms.set_line(name, idx, text.trim().to_owned()) {
                Ok(true) => {
                    let line_s = idx.to_string();
                    reply_msg(
                        inv,
                        &tr(plugin, "suite.holo.setline_ok", &[("line", &line_s), ("name", name)]),
                    );
                }
                Ok(false) => reply_msg(inv, &tr(plugin, "suite.holo.line_not_found", &[])),
                Err(e) => {
                    let err = e.to_string();
                    reply_msg(inv, &tr(plugin, "suite.holo.op_err", &[("err", &err)]));
                }
            }
        }
        "delline" => {
            let (Some(name), Some(idx_s)) = (arg1, arg2) else {
                reply_msg(inv, &tr(plugin, "suite.holo.usage_delline", &[]));
                return;
            };
            let Ok(idx) = idx_s.parse::<usize>() else {
                reply_msg(inv, &tr(plugin, "suite.holo.idx_invalid", &[]));
                return;
            };
            match plugin.state.holograms.del_line(name, idx) {
                Ok(true) => {
                    let line_s = idx.to_string();
                    reply_msg(
                        inv,
                        &tr(plugin, "suite.holo.delline_ok", &[("line", &line_s), ("name", name)]),
                    );
                }
                Ok(false) => reply_msg(inv, &tr(plugin, "suite.holo.line_not_found", &[])),
                Err(e) => {
                    let err = e.to_string();
                    reply_msg(inv, &tr(plugin, "suite.holo.op_err", &[("err", &err)]));
                }
            }
        }
        "reload" => {
            let n = plugin.state.holograms.reload().to_string();
            reply_msg(inv, &tr(plugin, "suite.holo.reloaded", &[("count", &n)]));
        }
        _ => reply_msg(inv, &tr(plugin, "suite.holo.usage", &[])),
    }
}

fn cmd_rankinfo(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.rankinfo") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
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
        reply_msg(inv, &tr(plugin, "suite.rank.record_missing", &[]));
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
    let next_s = if nexts.is_empty() {
        "Max".to_owned()
    } else {
        nexts.join(", ")
    };
    reply_msg(
        inv,
        &tr(
            plugin,
            "suite.rank.info",
            &[("player", &user.username), ("rank", cur), ("next", &next_s)],
        ),
    );
}

fn cmd_rankset(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.rankset") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    let mut parts = args.split_whitespace();
    let (Some(target), Some(rank_name)) = (parts.next(), parts.next()) else {
        reply_msg(inv, &tr(plugin, "suite.rank.set_usage", &[]));
        return;
    };
    let (uuid, uname) = if let Some((u, n)) = resolve_online_player(&plugin.state, target) {
        (u, n)
    } else if let Some(rec) = plugin.state.find_user_record(target)
        && let Some(u) = crate::model::parse_uuid(&rec.player_uuid)
    {
        (u, rec.username)
    } else {
        reply_msg(inv, &tr(plugin, "common.player_not_found", &[("player", target)]));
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
            reply_msg(
                inv,
                &tr(plugin, "suite.rank.set_ok", &[("player", &uname), ("rank", &resolved_name)]),
            );
            let notify = tr(plugin, "suite.rank.set_notify", &[("rank", &resolved_name)]);
            let _ = Player::new(uuid).send(Text::legacy(&notify));
        }
        Err(e) => {
            let err = e.to_string();
            reply_msg(inv, &tr(plugin, "suite.rank.set_err", &[("err", &err)]));
        }
    }
}

fn cmd_schedule(plugin: &AdminSuite, _ctx: &Ctx<'_>, inv: &Invocation<'_>, args: &str) {
    if !has_perm(inv, "adminsuite.command.schedule") {
        reply_msg(inv, &tr(plugin, "common.no_permission", &[]));
        return;
    }
    let mut parts = args.split_whitespace();
    let sub = parts.next().unwrap_or("list").to_ascii_lowercase();
    let target = parts.next();

    match sub.as_str() {
        "list" => {
            let list = plugin.state.schedules.list();
            if list.is_empty() {
                reply_msg(inv, &tr(plugin, "suite.schedule.empty", &[]));
                return;
            }
            let summary: Vec<String> = list
                .iter()
                .map(|s| {
                    let st = if s.enabled { "&aON" } else { "&cOFF" };
                    format!("{}&7[{st}&7]", s.name)
                })
                .collect();
            let count = list.len().to_string();
            let joined = summary.join(", ");
            reply_msg(
                inv,
                &tr(plugin, "suite.schedule.list", &[("count", &count), ("list", &joined)]),
            );
        }
        "info" => {
            let Some(name) = target else {
                reply_msg(inv, &tr(plugin, "suite.schedule.usage_info", &[]));
                return;
            };
            let Some(s) = plugin.state.schedules.get(name) else {
                reply_msg(inv, &tr(plugin, "suite.schedule.not_found", &[("name", name)]));
                return;
            };
            let enabled = s.enabled.to_string();
            let delay = s.delay_secs.to_string();
            let repeat = s.repeat.to_string();
            let perform_on = s.perform_on.len().to_string();
            let cmds = s.commands.len().to_string();
            reply_msg(
                inv,
                &tr(
                    plugin,
                    "suite.schedule.info",
                    &[
                        ("name", &s.name),
                        ("enabled", &enabled),
                        ("delay", &delay),
                        ("repeat", &repeat),
                        ("perform_on", &perform_on),
                        ("cmds", &cmds),
                    ],
                ),
            );
        }
        "run" => {
            let Some(name) = target else {
                reply_msg(inv, &tr(plugin, "suite.schedule.usage_run", &[]));
                return;
            };
            let Some(s) = plugin.state.schedules.get(name) else {
                reply_msg(inv, &tr(plugin, "suite.schedule.not_found", &[("name", name)]));
                return;
            };
            plugin.state.schedules.execute_schedule(&s);
            reply_msg(inv, &tr(plugin, "suite.schedule.triggered", &[("name", &s.name)]));
        }
        "enable" => {
            let Some(name) = target else {
                reply_msg(inv, &tr(plugin, "suite.schedule.usage_enable", &[]));
                return;
            };
            if plugin.state.schedules.set_enabled(name, true) {
                reply_msg(inv, &tr(plugin, "suite.schedule.enabled", &[("name", name)]));
            } else {
                reply_msg(inv, &tr(plugin, "suite.schedule.not_found", &[("name", name)]));
            }
        }
        "disable" => {
            let Some(name) = target else {
                reply_msg(inv, &tr(plugin, "suite.schedule.usage_disable", &[]));
                return;
            };
            if plugin.state.schedules.set_enabled(name, false) {
                reply_msg(inv, &tr(plugin, "suite.schedule.disabled", &[("name", name)]));
            } else {
                reply_msg(inv, &tr(plugin, "suite.schedule.not_found", &[("name", name)]));
            }
        }
        "reload" => {
            let n = plugin.state.schedules.reload().to_string();
            reply_msg(inv, &tr(plugin, "suite.schedule.reloaded", &[("count", &n)]));
        }
        _ => reply_msg(inv, &tr(plugin, "suite.schedule.usage", &[])),
    }
}

fn show_help(plugin: &AdminSuite, inv: &Invocation<'_>) {
    reply_msg(inv, &tr(plugin, "suite.help.header", &[]));
    reply_msg(inv, &tr(plugin, "suite.help.line1", &[]));
    reply_msg(inv, &tr(plugin, "suite.help.line2", &[]));
    reply_msg(inv, &tr(plugin, "suite.help.line3", &[]));
}
