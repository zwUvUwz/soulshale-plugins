//! Command registration for `statboard`:
//! - `/stb`, `/statboard`, `/stats` `[player] [detail|gui|top|reload|status]`
//! - `/statboardhelp`
//! - Permissions: `playerstats.view.self` (default: true), `playerstats.view.other` (default: op),
//!   `playerstats.admin` (default: op).

use std::sync::Arc;

use abi_support::ffi::uuid_to_bytes;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, PermissionDefault, Player, Sender};
use uuid::Uuid as StdUuid;

use crate::StatBoard;
use crate::format::{
    DETAIL_OPTIONS, format_detail, format_summary, format_top, resolve_detail_key,
};

/// Permission to view one's own statistics (default: allowed).
pub const PERM_VIEW_SELF: &str = "statboard.view.self";
/// Permission to view another player's statistics (default: OP).
pub const PERM_VIEW_OTHER: &str = "statboard.view.other";
/// Permission for admin subcommands (`reload`, `status`) (default: OP).
pub const PERM_ADMIN: &str = "statboard.admin";

const ROOT_COMMANDS: &[&str] = &["stb", "statboard", "stats", "playerstats", "ps"];
const HELP_COMMANDS: &[&str] = &["statboardhelp", "playerstatshelp", "pshelp"];
const TOP_METRICS: &[&str] = &[
    "playtime",
    "blocks_broken",
    "blocks_placed",
    "walk_distance",
    "sprint_distance",
    "sneak_distance",
    "distance",
    "jumps",
    "deaths",
    "joins",
];

/// Registers `statboard.*` (and legacy `playerstats.*` compat) permissions.
pub fn register_permissions(load: &mut Load<StatBoard, Concurrent>) -> Result<()> {
    load.permission(PERM_VIEW_SELF, PermissionDefault::True)?;
    load.permission(PERM_VIEW_OTHER, PermissionDefault::Op)?;
    load.permission(PERM_ADMIN, PermissionDefault::Op)?;
    load.permission("playerstats.view.self", PermissionDefault::True)?;
    load.permission("playerstats.view.other", PermissionDefault::Op)?;
    load.permission("playerstats.admin", PermissionDefault::Op)?;
    Ok(())
}

/// Registers `/stb`, `/statboard`, `/stats`, and `/statboardhelp`.
pub fn register_commands(load: &mut Load<StatBoard, Concurrent>) -> Result<()> {
    for &root in ROOT_COMMANDS {
        let cmd = Command::<StatBoard, Concurrent>::literal(root)
            .executes(|plugin, _ctx, inv| {
                handle_self(plugin, inv);
                Ok(1)
            })
            .then(
                Command::<StatBoard, Concurrent>::argument("args", ArgType::GreedyString)
                    .suggests(|plugin, _ctx, req| Ok(suggest_args(plugin, req.remaining())))
                    .executes(|plugin, _ctx, inv| {
                        let raw = inv.string("args").unwrap_or("");
                        dispatch_args(plugin, inv, raw);
                        Ok(1)
                    }),
            );
        load.command(cmd)?;
    }

    for &help_cmd in HELP_COMMANDS {
        let cmd = Command::<StatBoard, Concurrent>::literal(help_cmd).executes(|plugin, _ctx, inv| {
            let keys = DETAIL_OPTIONS
                .iter()
                .map(|o| o.key)
                .collect::<Vec<_>>()
                .join(", ");
            let _ = inv.reply(&Text::legacy(&plugin.i18n().get("help.text", &[("keys", &keys)])));
            Ok(1)
        });
        load.command(cmd)?;
    }
    Ok(())
}

fn has_perm(inv: &Invocation<'_>, node: &str) -> bool {
    match inv.sender() {
        Sender::Player(u) => {
            let p = Player::new(u);
            let legacy = node
                .strip_prefix("statboard.")
                .map(|rest| format!("playerstats.{rest}"));
            p.has_permission(PERM_ADMIN).unwrap_or(false)
                || p.has_permission("playerstats.admin").unwrap_or(false)
                || p.has_permission(node).unwrap_or(false)
                || legacy
                    .as_deref()
                    .is_some_and(|l| p.has_permission(l).unwrap_or(false))
        }
        Sender::Console | Sender::CommandBlock(_, _) | Sender::Entity(_) => true,
        _ => true,
    }
}

fn sender_std_uuid(inv: &Invocation<'_>) -> Option<StdUuid> {
    match inv.sender() {
        Sender::Player(u) => Some(StdUuid::from_bytes(uuid_to_bytes(u))),
        _ => None,
    }
}

fn handle_self(plugin: &StatBoard, inv: &Invocation<'_>) {
    if !has_perm(inv, PERM_VIEW_SELF) {
        let _ = inv.reply(&Text::legacy(&plugin.i18n().raw("errors.no_perm_self")));
        return;
    }
    let Some(uuid) = sender_std_uuid(inv) else {
        let _ = inv.reply(&Text::legacy(&plugin.i18n().raw("errors.console_usage")));
        return;
    };
    let Some(snap) = plugin.stats().snapshot(uuid) else {
        let _ = inv.reply(&Text::legacy(&plugin.i18n().raw("errors.no_stats_self")));
        return;
    };
    let limit = plugin.runtime().settings.display.top_limit;
    let _ = inv.reply(&Text::legacy(&format_summary(&snap, limit)));
}

fn dispatch_args(plugin: &StatBoard, inv: &Invocation<'_>, raw_args: &str) {
    let parts: Vec<&str> = raw_args.split_whitespace().collect();
    let Some(&first) = parts.first() else {
        handle_self(plugin, inv);
        return;
    };

    match first.to_ascii_lowercase().as_str() {
        "help" => {
            let keys = DETAIL_OPTIONS
                .iter()
                .map(|o| o.key)
                .collect::<Vec<_>>()
                .join(", ");
            let _ = inv.reply(&Text::legacy(&plugin.i18n().get("help.text", &[("keys", &keys)])));
        }
        "reload" => handle_reload(plugin, inv),
        "status" => handle_status(plugin, inv),
        "top" => handle_top(plugin, inv, parts.get(1).copied()),
        "gui" => handle_gui_self(plugin, inv, None),
        other => {
            if let Some(detail_key) = resolve_detail_key(other) {
                handle_self_detail(plugin, inv, detail_key);
            } else {
                handle_target(plugin, inv, other, parts.get(1).copied());
            }
        }
    }
}

fn handle_reload(plugin: &StatBoard, inv: &Invocation<'_>) {
    if !has_perm(inv, PERM_ADMIN) {
        let _ = inv.reply(&Text::legacy(&plugin.i18n().raw("errors.no_perm_reload")));
        return;
    }
    let rt = plugin.reload_runtime();
    let top_limit = rt.settings.display.top_limit.to_string();
    let detail_limit = rt.settings.display.detail_limit.to_string();
    let flush = rt.settings.storage.flush_interval_ticks.to_string();
    let _ = inv.reply(&Text::legacy(&plugin.i18n().get(
        "cmd.reload_ok",
        &[
            ("top_limit", &top_limit),
            ("detail_limit", &detail_limit),
            ("flush", &flush),
        ],
    )));
    if let Some(warn) = &rt.warning {
        soulshale_plugin::warn!("statboard: {warn}");
    }
}

fn handle_status(plugin: &StatBoard, inv: &Invocation<'_>) {
    if !has_perm(inv, PERM_ADMIN) {
        let _ = inv.reply(&Text::legacy(&plugin.i18n().raw("errors.no_perm_status")));
        return;
    }
    let rt = plugin.runtime();
    let db = rt.db_path.display().to_string();
    let total = plugin
        .stats()
        .storage()
        .total_player_count()
        .unwrap_or(0)
        .to_string();
    let cached = plugin.stats().cached_count().to_string();
    let online = plugin.stats().online_count().to_string();
    let flush_ms = rt.settings.flush_interval_ms().to_string();
    let _ = inv.reply(&Text::legacy(&plugin.i18n().get(
        "cmd.status",
        &[
            ("version", env!("CARGO_PKG_VERSION")),
            ("db", &db),
            ("total", &total),
            ("cached", &cached),
            ("online", &online),
            ("flush_ms", &flush_ms),
        ],
    )));
}

fn handle_top(plugin: &StatBoard, inv: &Invocation<'_>, metric_opt: Option<&str>) {
    if !has_perm(inv, PERM_VIEW_SELF) {
        let _ = inv.reply(&Text::legacy(&plugin.i18n().raw("errors.no_perm_top")));
        return;
    }
    let metric = metric_opt.unwrap_or("playtime");
    let limit = plugin.runtime().settings.display.detail_limit;
    match plugin.stats().top_players(metric, limit) {
        Ok(entries) => {
            let _ = inv.reply(&Text::legacy(&format_top(metric, &entries)));
        }
        Err(e) => {
            let err_s = e.to_string();
            let _ = inv.reply(&Text::legacy(
                &plugin.i18n().get("errors.top_failed", &[("err", &err_s)]),
            ));
        }
    }
}

fn handle_self_detail(plugin: &StatBoard, inv: &Invocation<'_>, detail_key: &'static str) {
    if !has_perm(inv, PERM_VIEW_SELF) {
        let _ = inv.reply(&Text::legacy(&plugin.i18n().raw("errors.no_perm_self")));
        return;
    }
    let Some(uuid) = sender_std_uuid(inv) else {
        let _ = inv.reply(&Text::legacy(&plugin.i18n().raw("errors.console_specify_player")));
        return;
    };
    let Some(snap) = plugin.stats().snapshot(uuid) else {
        let _ = inv.reply(&Text::legacy(&plugin.i18n().raw("errors.no_stats_self")));
        return;
    };
    let limit = plugin.runtime().settings.display.detail_limit;
    let _ = inv.reply(&Text::legacy(&format_detail(&snap, detail_key, limit)));
}

fn handle_gui_self(
    plugin: &StatBoard,
    inv: &Invocation<'_>,
    detail_key: Option<&'static str>,
) {
    if !has_perm(inv, PERM_VIEW_SELF) {
        let _ = inv.reply(&Text::legacy(&plugin.i18n().raw("errors.no_perm_gui")));
        return;
    }
    let Sender::Player(viewer) = inv.sender() else {
        let _ = inv.reply(&Text::legacy(&plugin.i18n().raw("errors.only_player_gui")));
        return;
    };
    let uuid = StdUuid::from_bytes(uuid_to_bytes(viewer));
    let Some(snap) = plugin.stats().snapshot(uuid) else {
        let _ = inv.reply(&Text::legacy(&plugin.i18n().raw("errors.no_stats_self")));
        return;
    };
    let gui = Arc::clone(plugin.gui());
    let i18n = Arc::clone(plugin.i18n());
    if let Err(e) = scheduler::run_on(Owner::of_entity(viewer), 0, move |pctx| {
        if let Err(err) = gui.open_for(pctx, viewer, &snap, detail_key) {
            let err_s = err.to_string();
            let _ = Player::new(viewer)
                .send(Text::legacy(&i18n.get("errors.gui_failed", &[("err", &err_s)])));
        }
        Ok(())
    }) {
        let err_s = e.to_string();
        let _ = inv.reply(&Text::legacy(
            &plugin.i18n().get("errors.gui_failed", &[("err", &err_s)]),
        ));
    }
}

fn handle_target(
    plugin: &StatBoard,
    inv: &Invocation<'_>,
    target_name: &str,
    sub_opt: Option<&str>,
) {
    let is_self = sender_std_uuid(inv)
        .and_then(|u| plugin.stats().snapshot(u))
        .is_some_and(|s| s.name.eq_ignore_ascii_case(target_name));

    if !is_self && !has_perm(inv, PERM_VIEW_OTHER) {
        let _ = inv.reply(&Text::legacy(&plugin.i18n().raw("errors.no_perm_other")));
        return;
    }

    let Some(snap) = plugin.stats().snapshot_by_name(target_name) else {
        let _ = inv.reply(&Text::legacy(
            &plugin
                .i18n()
                .get("errors.no_stats_player", &[("player", target_name)]),
        ));
        return;
    };

    match sub_opt.map(|s| s.to_ascii_lowercase()).as_deref() {
        None => {
            let limit = plugin.runtime().settings.display.top_limit;
            let _ = inv.reply(&Text::legacy(&format_summary(&snap, limit)));
        }
        Some("gui") => {
            let Sender::Player(viewer) = inv.sender() else {
                let _ = inv.reply(&Text::legacy(&plugin.i18n().raw("errors.only_player_gui")));
                return;
            };
            let gui = Arc::clone(plugin.gui());
            let i18n = Arc::clone(plugin.i18n());
            if let Err(e) = scheduler::run_on(Owner::of_entity(viewer), 0, move |pctx| {
                if let Err(err) = gui.open_for(pctx, viewer, &snap, None) {
                    let err_s = err.to_string();
                    let _ = Player::new(viewer)
                        .send(Text::legacy(&i18n.get("errors.gui_failed", &[("err", &err_s)])));
                }
                Ok(())
            }) {
                let err_s = e.to_string();
                let _ = inv.reply(&Text::legacy(
                    &plugin.i18n().get("errors.gui_failed", &[("err", &err_s)]),
                ));
            }
        }
        Some(sub) => {
            if let Some(detail_key) = resolve_detail_key(sub) {
                let limit = plugin.runtime().settings.display.detail_limit;
                let _ = inv.reply(&Text::legacy(&format_detail(&snap, detail_key, limit)));
            } else {
                let keys = DETAIL_OPTIONS
                    .iter()
                    .map(|o| o.key)
                    .collect::<Vec<_>>()
                    .join(", ");
                let _ = inv.reply(&Text::legacy(
                    &plugin
                        .i18n()
                        .get("errors.unknown_detail", &[("key", sub), ("keys", &keys)]),
                ));
            }
        }
    }
}

fn suggest_args(plugin: &StatBoard, remaining: &str) -> Vec<String> {
    let trimmed = remaining.trim_start();
    let parts: Vec<&str> = trimmed.split_whitespace().collect();
    let ends_with_space = remaining.ends_with(' ');

    if parts.is_empty() || (parts.len() == 1 && !ends_with_space) {
        let prefix = parts.first().copied().unwrap_or("").to_ascii_lowercase();
        let mut out: Vec<String> = ["gui", "top", "help", "status", "reload"]
            .into_iter()
            .filter(|s| s.starts_with(&prefix))
            .map(str::to_owned)
            .collect();
        for opt in DETAIL_OPTIONS {
            if opt.key.starts_with(&prefix) {
                out.push(opt.key.to_owned());
            }
        }
        if let Ok(names) = plugin.stats().storage().list_player_names(&prefix, 20) {
            for name in names {
                if !out.iter().any(|x| x.eq_ignore_ascii_case(&name)) {
                    out.push(name);
                }
            }
        }
        return out;
    }

    let first = parts[0].to_ascii_lowercase();
    let prefix = if ends_with_space {
        ""
    } else {
        parts.get(1).copied().unwrap_or("")
    }
    .to_ascii_lowercase();

    if first == "top" {
        return TOP_METRICS
            .iter()
            .filter(|m| m.starts_with(&prefix))
            .map(|m| (*m).to_owned())
            .collect();
    }

    let mut out = Vec::new();
    if "gui".starts_with(&prefix) {
        out.push("gui".to_owned());
    }
    for opt in DETAIL_OPTIONS {
        if opt.key.starts_with(&prefix) {
            out.push(opt.key.to_owned());
        }
    }
    out
}
