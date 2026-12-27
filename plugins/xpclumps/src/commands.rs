//! `/clumps` command tree and permission registration.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, PermissionDefault, Sender};

use crate::XpClumps;
use crate::runtime::{PERM_ADMIN, PERM_RELOAD, RuntimeState, schedule_merge_tasks};
use crate::text::to_text;

/// Static permissions registered by `xpclumps`.
pub const CORE_PERMISSIONS: &[(&str, PermissionDefault)] = &[
    (PERM_ADMIN, PermissionDefault::Op),
    (PERM_RELOAD, PermissionDefault::Op),
];

/// Registers `clumps.admin` and `clumps.reload`.
pub fn register_permissions(load: &mut Load<XpClumps, Concurrent>) -> Result<()> {
    for &(node, default) in CORE_PERMISSIONS {
        load.permission(node, default)?;
    }
    Ok(())
}

/// Registers `/xpc`, `/xpclumps`, and `/clumps` with subcommands `reload`, `status`, `version`, and Clumps 6.0 `showconfig` / `set-*` / `toggle-*`.
pub fn register_commands(load: &mut Load<XpClumps, Concurrent>) -> Result<()> {
    for root in ["xpc", "xpclumps", "clumps"] {
        let cmd = Command::<XpClumps, Concurrent>::literal(root)
            .executes(|plugin, _ctx, inv| {
                let reply = format_status(&plugin.state, inv);
                let _ = inv.reply(&to_text(&reply));
                Ok(1)
            })
            .then(
                Command::<XpClumps, Concurrent>::argument("args", ArgType::GreedyString)
                    .suggests(|_plugin, _ctx, req| Ok(suggest_subcommands(req.remaining())))
                    .executes(|plugin, _ctx, inv| {
                        let raw_args = inv.string("args").unwrap_or("");
                        let reply = dispatch_command(&plugin.state, inv, raw_args);
                        if !reply.is_empty() {
                            let _ = inv.reply(&to_text(&reply));
                        }
                        Ok(1)
                    }),
            );
        if let Err(e) = load.command(cmd) {
            soulshale_plugin::warn!("xpclumps skipped command '/{root}': {e}");
        }
    }
    Ok(())
}

fn suggest_subcommands(remaining: &str) -> Vec<String> {
    let prefix = remaining.trim().to_ascii_lowercase();
    [
        "reload",
        "status",
        "showconfig",
        "version",
        "set-merge-radius",
        "set-min-xp-to-merge",
        "set-merge-interval",
        "set-xp-boost-multiplier",
        "toggle-merging",
        "toggle-instant-collect",
        "toggle-xp-boost",
        "toggle-merge-animations",
        "toggle-orb-duplication",
    ]
    .into_iter()
    .filter(|s| s.starts_with(&prefix))
    .map(str::to_owned)
    .collect()
}

fn dispatch_command(state: &Arc<RuntimeState>, inv: &Invocation<'_>, raw_args: &str) -> String {
    let mut parts = raw_args.split_whitespace();
    let sub = parts.next().unwrap_or("").to_ascii_lowercase();
    let arg = parts.next();

    match sub.as_str() {
        "" | "status" | "showconfig" => format_status(state, inv),
        "set-merge-radius" => {
            if !has_perm_or_console(inv, PERM_ADMIN) {
                return state.i18n.raw("errors.no_perm");
            }
            let Some(Ok(val)) = arg.map(str::parse::<f64>) else {
                return "&cUsage: /clumps set-merge-radius <value>".to_owned();
            };
            state.update_config(|c| c.merge_radius = val);
            format!("&aUpdated merge-radius to &f{val:.2}&a.")
        }
        "set-min-xp-to-merge" => {
            if !has_perm_or_console(inv, PERM_ADMIN) {
                return state.i18n.raw("errors.no_perm");
            }
            let Some(Ok(val)) = arg.map(str::parse::<i32>) else {
                return "&cUsage: /clumps set-min-xp-to-merge <value>".to_owned();
            };
            state.update_config(|c| c.min_xp_to_merge = val);
            format!("&aUpdated min-xp-to-merge to &f{val}&a.")
        }
        "set-merge-interval" => {
            if !has_perm_or_console(inv, PERM_ADMIN) {
                return state.i18n.raw("errors.no_perm");
            }
            let Some(Ok(val)) = arg.map(str::parse::<u64>) else {
                return "&cUsage: /clumps set-merge-interval <seconds>".to_owned();
            };
            state.update_config(|c| c.merge_interval_seconds = val);
            schedule_merge_tasks(state);
            format!("&aUpdated merge-interval-seconds to &f{val}s&a.")
        }
        "set-xp-boost-multiplier" => {
            if !has_perm_or_console(inv, PERM_ADMIN) {
                return state.i18n.raw("errors.no_perm");
            }
            let Some(Ok(val)) = arg.map(str::parse::<f64>) else {
                return "&cUsage: /clumps set-xp-boost-multiplier <value>".to_owned();
            };
            state.update_config(|c| c.xp_boost_multiplier = val);
            format!("&aUpdated xp-boost-multiplier to &f{val:.2}x&a.")
        }
        "toggle-merging" => {
            if !has_perm_or_console(inv, PERM_ADMIN) {
                return state.i18n.raw("errors.no_perm");
            }
            let mut now = false;
            state.update_config(|c| {
                c.enable_merging = !c.enable_merging;
                now = c.enable_merging;
            });
            format!("&aenable-merging = &f{now}")
        }
        "toggle-instant-collect" => {
            if !has_perm_or_console(inv, PERM_ADMIN) {
                return state.i18n.raw("errors.no_perm");
            }
            let mut now = false;
            state.update_config(|c| {
                c.enable_instant_collect = !c.enable_instant_collect;
                now = c.enable_instant_collect;
            });
            format!("&aenable-instant-collect = &f{now}")
        }
        "toggle-xp-boost" => {
            if !has_perm_or_console(inv, PERM_ADMIN) {
                return state.i18n.raw("errors.no_perm");
            }
            let mut now = false;
            state.update_config(|c| {
                c.enable_xp_boost = !c.enable_xp_boost;
                now = c.enable_xp_boost;
            });
            format!("&aenable-xp-boost = &f{now}")
        }
        "toggle-merge-animations" => {
            if !has_perm_or_console(inv, PERM_ADMIN) {
                return state.i18n.raw("errors.no_perm");
            }
            let mut now = false;
            state.update_config(|c| {
                c.enable_merge_animations = !c.enable_merge_animations;
                now = c.enable_merge_animations;
            });
            format!("&aenable-merge-animations = &f{now}")
        }
        "toggle-orb-duplication" => {
            if !has_perm_or_console(inv, PERM_ADMIN) {
                return state.i18n.raw("errors.no_perm");
            }
            let mut now = false;
            state.update_config(|c| {
                c.prevent_orb_duplication = !c.prevent_orb_duplication;
                now = c.prevent_orb_duplication;
            });
            format!("&aprevent-orb-duplication = &f{now}")
        }
        "reload" => {
            if !has_perm_or_console(inv, PERM_RELOAD) && !has_perm_or_console(inv, PERM_ADMIN) {
                return state.i18n.raw("errors.no_perm");
            }
            let fresh = state.reload();
            schedule_merge_tasks(state);
            for w in &fresh.warnings {
                soulshale_plugin::warn!("xpclumps reload: {w}");
            }
            if !fresh.warnings.is_empty() {
                let count_s = fresh.warnings.len().to_string();
                return state
                    .i18n
                    .get("cmd.reload.warning", &[("count", &count_s)]);
            }
            let radius_s = format!("{:.1}", fresh.config.merge_radius);
            let interval_s = fresh.config.merge_interval_seconds.to_string();
            let worlds_s = fresh.config.world_settings.len().to_string();
            state.i18n.get(
                "cmd.reload.ok",
                &[
                    ("radius", &radius_s),
                    ("interval", &interval_s),
                    ("worlds", &worlds_s),
                ],
            )
        }
        "version" => state
            .i18n
            .get("cmd.version", &[("version", env!("CARGO_PKG_VERSION"))]),
        _ => state.i18n.raw("help.usage"),
    }
}

fn format_status(state: &Arc<RuntimeState>, inv: &Invocation<'_>) -> String {
    let bundle = state.bundle();
    if !has_perm_or_console(inv, PERM_ADMIN) {
        return state.i18n.raw("errors.no_perm");
    }
    let cfg = &bundle.config;
    let merging_s = cfg.enable_merging.to_string();
    let radius_s = format!("{:.1}", cfg.merge_radius);
    let min_xp_s = cfg.min_xp_to_merge.to_string();
    let interval_s = cfg.merge_interval_seconds.to_string();
    let max_val_s = cfg.max_orb_value.to_string();
    let instant_s = cfg.enable_instant_collect.to_string();
    let boost_s = cfg.enable_xp_boost.to_string();
    let boost_mult_s = format!("{:.2}", cfg.xp_boost_multiplier);
    let merged_s = state.merged_count.load(Ordering::Relaxed).to_string();
    let boosted_s = state.boosted_xp_total.load(Ordering::Relaxed).to_string();
    let instant_pk_s = state
        .instant_collect_count
        .load(Ordering::Relaxed)
        .to_string();
    let world_ov_s = cfg.world_settings.len().to_string();
    let blacklist_s = cfg.world_blacklist.len().to_string();
    state.i18n.get(
        "cmd.status",
        &[
            ("merging", &merging_s),
            ("radius", &radius_s),
            ("min_xp", &min_xp_s),
            ("interval", &interval_s),
            ("max_val", &max_val_s),
            ("instant", &instant_s),
            ("boost", &boost_s),
            ("boost_mult", &boost_mult_s),
            ("merged_orbs", &merged_s),
            ("boosted_xp", &boosted_s),
            ("instant_pickups", &instant_pk_s),
            ("world_overrides", &world_ov_s),
            ("blacklist", &blacklist_s),
        ],
    )
}

fn has_perm_or_console(inv: &Invocation<'_>, perm: &str) -> bool {
    match inv.sender() {
        Sender::Player(uuid) => soulshale_plugin::Player::new(uuid)
            .has_permission(perm)
            .unwrap_or(false),
        _ => true,
    }
}
