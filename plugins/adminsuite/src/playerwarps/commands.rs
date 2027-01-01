//! Command registration, permissions, tab completion, and command handlers for `/pw`
//! (`/pwarp`, `/playerwarp`, `/playerwarps`, `/axpw`, `/axplayerwarps`, `/pwarps`) and
//! admin aliases (`/axpwadmin`, `/pwadmin`, etc.).

use std::path::PathBuf;
use std::sync::Arc;

use soulshale_plugin::prelude::*;
use soulshale_plugin::services::{self, Action as ProtAction};
use soulshale_plugin::{Concurrent, Invocation, Load, PermissionDefault, Sender};

use super::config::{PluginConfigBundle, compact_rating_label, format_text};
use super::economy::{self, ChargeOutcome};
use super::gui::{self, Screen, name_err_lang_key};
use super::model::{
    AccessKind, AccessMode, format_uuid, parse_uuid, resolve_warp_limit, sort_warp_views,
};
use super::storage::NewWarp;
use crate::AdminSuite;
use super::{PluginState, teleport};

/// Registers all `adminsuite.playerwarps.*` permissions.
pub fn register_permissions(load: &mut Load<AdminSuite, Concurrent>) -> Result<()> {
    load.permission("adminsuite.playerwarps.use", PermissionDefault::True)?;
    load.permission("adminsuite.playerwarps.create", PermissionDefault::True)?;
    load.permission("adminsuite.playerwarps.delete", PermissionDefault::True)?;
    load.permission("adminsuite.playerwarps.edit", PermissionDefault::True)?;
    load.permission("adminsuite.playerwarps.warp", PermissionDefault::True)?;
    load.permission("adminsuite.playerwarps.rate", PermissionDefault::True)?;
    load.permission("adminsuite.playerwarps.favorite", PermissionDefault::True)?;
    load.permission("adminsuite.playerwarps.info", PermissionDefault::True)?;
    load.permission("adminsuite.playerwarps.list", PermissionDefault::True)?;
    load.permission("adminsuite.playerwarps.delay-bypass", PermissionDefault::Op)?;
    load.permission("adminsuite.playerwarps.bypass-access", PermissionDefault::Op)?;
    load.permission("adminsuite.playerwarps.reload", PermissionDefault::Op)?;
    load.permission("adminsuite.playerwarps.admin", PermissionDefault::Op)?;
    load.permission("adminsuite.playerwarps.warps.*", PermissionDefault::Op)?;
    Ok(())
}

/// Registers `/pw` aliases and `/pwadmin` aliases (removing legacy `axpw` / `axplayerwarps`).
pub fn register_commands(load: &mut Load<AdminSuite, Concurrent>, state: &Arc<PluginState>) -> Result<()> {
    let mut main_aliases: Vec<String> = state
        .bundle
        .read()
        .config
        .main_command_aliases
        .iter()
        .filter(|a| {
            !a.eq_ignore_ascii_case("axpw") && !a.eq_ignore_ascii_case("axplayerwarps")
        })
        .cloned()
        .collect();
    for required in ["pw", "pwarp", "playerwarp", "playerwarps"] {
        if !main_aliases
            .iter()
            .any(|a| a.eq_ignore_ascii_case(required))
        {
            main_aliases.push(required.to_owned());
        }
    }

    for alias in main_aliases {
        let cmd = Command::<AdminSuite, Concurrent>::literal(&alias)
            .executes(|plugin, _ctx, inv| {
                let Sender::Player(uuid) = inv.sender() else {
                    let bundle = plugin.state.playerwarps.bundle.read().clone();
                    let _ = inv.reply(
                        &bundle.prefixed(&bundle.lang.get("commands.player-only", &[])),
                    );
                    return Ok(0);
                };
                if !sender_has(inv, "adminsuite.playerwarps.use") {
                    let bundle = plugin.state.playerwarps.bundle.read().clone();
                    let _ = inv.reply(
                        &bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])),
                    );
                    return Ok(0);
                }
                let pw = Arc::clone(&plugin.state.playerwarps);
                let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                    let _ = gui::open_default_gui(&pw, pctx, uuid);
                    Ok(())
                });
                Ok(1)
            })
            .then(
                Command::<AdminSuite, Concurrent>::argument("args", ArgType::GreedyString)
                    .suggests(|plugin, _ctx, req| Ok(suggest_main(&plugin.state.playerwarps, req.remaining())))
                    .executes(|plugin, ctx, inv| {
                        let raw = inv.string("args").unwrap_or("");
                        dispatch_main(&plugin.state.playerwarps, ctx, inv, raw);
                        Ok(1)
                    }),
            );
        if let Err(e) = load.command(cmd) {
            soulshale_plugin::warn!("playerwarps: skipped command alias '/{alias}': {e}");
        }
    }

    let mut admin_aliases = state.bundle.read().config.admin_command_aliases.clone();
    if !admin_aliases
        .iter()
        .any(|a| a.eq_ignore_ascii_case("pwadmin"))
    {
        admin_aliases.push("pwadmin".to_owned());
    }

    for alias in admin_aliases {
        let cmd = Command::<AdminSuite, Concurrent>::literal(&alias)
            .executes(|plugin, _ctx, inv| {
                let bundle = plugin.state.playerwarps.bundle.read().clone();
                if !sender_has(inv, "adminsuite.playerwarps.admin") {
                    let _ = inv.reply(
                        &bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])),
                    );
                    return Ok(0);
                }
                send_lines(inv, &bundle.lang.admin_help);
                Ok(1)
            })
            .then(
                Command::<AdminSuite, Concurrent>::argument("args", ArgType::GreedyString)
                    .suggests(|plugin, _ctx, req| Ok(suggest_admin(&plugin.state.playerwarps, req.remaining())))
                    .executes(|plugin, _ctx, inv| {
                        let raw = inv.string("args").unwrap_or("");
                        let parts: Vec<&str> = raw.split_whitespace().collect();
                        dispatch_admin(&plugin.state.playerwarps, inv, &parts);
                        Ok(1)
                    }),
            );
        if let Err(e) = load.command(cmd) {
            soulshale_plugin::warn!("playerwarps: skipped admin alias '/{alias}': {e}");
        }
    }

    Ok(())
}

fn sender_has(inv: &Invocation<'_>, perm: &str) -> bool {
    match inv.sender() {
        Sender::Player(uuid) => {
            Player::new(uuid).has_permission(perm).unwrap_or(false)
                || Player::new(uuid)
                    .has_permission("adminsuite.playerwarps.admin")
                    .unwrap_or(false)
        }
        _ => true,
    }
}

fn send_lines(inv: &Invocation<'_>, lines: &[String]) {
    for line in lines {
        let _ = inv.reply(&format_text(line));
    }
}

fn suggest_main(state: &PluginState, remaining: &str) -> Vec<String> {
    let subs = [
        "open",
        "warp",
        "set",
        "create",
        "delete",
        "edit",
        "settings",
        "setdesc",
        "setcategory",
        "setprice",
        "seticon",
        "setaccess",
        "whitelist",
        "blacklist",
        "rate",
        "favorite",
        "info",
        "list",
        "mywarps",
        "reload",
        "admin",
        "help",
    ];
    let parts: Vec<&str> = remaining.split_whitespace().collect();
    if parts.is_empty() || (parts.len() == 1 && !remaining.ends_with(' ')) {
        let prefix = parts.first().copied().unwrap_or("").to_ascii_lowercase();
        let mut out: Vec<String> = subs
            .iter()
            .filter(|s| s.starts_with(&prefix))
            .map(|s| (*s).to_owned())
            .collect();
        if let Ok(views) = state.storage.list_all_warp_views() {
            for v in views {
                if v.warp.name.to_ascii_lowercase().starts_with(&prefix) {
                    out.push(v.warp.name);
                }
            }
        }
        return out;
    }

    let tail = if remaining.ends_with(' ') {
        ""
    } else {
        parts.last().copied().unwrap_or("")
    }
    .to_ascii_lowercase();

    match parts[0].to_ascii_lowercase().as_str() {
        "open" => state
            .bundle
            .read()
            .config
            .categories
            .iter()
            .map(|c| c.id.clone())
            .filter(|c| c.to_ascii_lowercase().starts_with(&tail))
            .collect(),
        "warp" | "delete" | "edit" | "settings" | "setdesc" | "setcategory" | "setprice"
        | "seticon" | "setaccess" | "rate" | "favorite" | "info" => {
            if parts.len() == 1 || (parts.len() == 2 && !remaining.ends_with(' ')) {
                warp_name_suggestions(state, &tail)
            } else if parts[0].eq_ignore_ascii_case("setaccess") {
                ["public", "whitelisted", "private"]
                    .iter()
                    .filter(|s| s.starts_with(&tail))
                    .map(|s| (*s).to_owned())
                    .collect()
            } else if parts[0].eq_ignore_ascii_case("setcategory") {
                state
                    .bundle
                    .read()
                    .config
                    .categories
                    .iter()
                    .map(|c| c.id.clone())
                    .filter(|c| c.to_ascii_lowercase().starts_with(&tail))
                    .collect()
            } else {
                Vec::new()
            }
        }
        "whitelist" | "blacklist" => {
            if parts.len() == 1 || (parts.len() == 2 && !remaining.ends_with(' ')) {
                ["add", "remove", "list", "clear"]
                    .iter()
                    .filter(|s| s.starts_with(&tail))
                    .map(|s| (*s).to_owned())
                    .collect()
            } else if parts.len() == 2 || (parts.len() == 3 && !remaining.ends_with(' ')) {
                warp_name_suggestions(state, &tail)
            } else {
                online_player_suggestions(&tail)
            }
        }
        "admin" => suggest_admin(
            state,
            remaining
                .trim_start()
                .strip_prefix(parts[0])
                .unwrap_or("")
                .trim_start(),
        ),
        _ => Vec::new(),
    }
}

fn suggest_admin(state: &PluginState, remaining: &str) -> Vec<String> {
    let subs = ["delete", "reload", "stats", "export", "import", "setowner", "help"];
    let parts: Vec<&str> = remaining.split_whitespace().collect();
    if parts.is_empty() || (parts.len() == 1 && !remaining.ends_with(' ')) {
        let prefix = parts.first().copied().unwrap_or("").to_ascii_lowercase();
        return subs
            .iter()
            .filter(|s| s.starts_with(&prefix))
            .map(|s| (*s).to_owned())
            .collect();
    }
    let tail = if remaining.ends_with(' ') {
        ""
    } else {
        parts.last().copied().unwrap_or("")
    }
    .to_ascii_lowercase();
    match parts[0].to_ascii_lowercase().as_str() {
        "delete" | "setowner" => warp_name_suggestions(state, &tail),
        _ => Vec::new(),
    }
}

fn warp_name_suggestions(state: &PluginState, prefix: &str) -> Vec<String> {
    state
        .storage
        .list_all_warp_views()
        .unwrap_or_default()
        .into_iter()
        .map(|v| v.warp.name)
        .filter(|n| n.to_ascii_lowercase().starts_with(prefix))
        .collect()
}

fn online_player_suggestions(prefix: &str) -> Vec<String> {
    Player::online()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| p.name().ok())
        .filter(|n| n.to_ascii_lowercase().starts_with(prefix))
        .collect()
}

// ============================================================================
// Main Dispatcher
// ============================================================================

pub fn dispatch_main(
    state: &Arc<PluginState>,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    raw_args: &str,
) {
    let parts: Vec<&str> = raw_args.split_whitespace().collect();
    let Some(&first) = parts.first() else {
        if let Sender::Player(uuid) = inv.sender() {
            let pw = Arc::clone(state);
            let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                let _ = gui::open_default_gui(&pw, pctx, uuid);
                Ok(())
            });
        }
        return;
    };

    let sub = first.to_ascii_lowercase();
    let bundle = state.bundle.read().clone();

    match sub.as_str() {
        "help" => send_lines(inv, &bundle.lang.help),
        "open" => cmd_open(state, ctx, inv, &bundle, parts.get(1).copied()),
        "warp" => {
            let Some(&name) = parts.get(1) else {
                let _ = inv.reply(&format_text("&cUsage: /pw warp <name>"));
                return;
            };
            cmd_warp(state, ctx, inv, &bundle, name);
        }
        "create" => {
            let Some(&name) = parts.get(1) else {
                let _ = inv.reply(&format_text("&cUsage: /pw create <name>"));
                return;
            };
            cmd_create_or_set(state, ctx, inv, &bundle, name, false);
        }
        "set" => {
            let Some(&name) = parts.get(1) else {
                let _ = inv.reply(&format_text("&cUsage: /pw set <name>"));
                return;
            };
            cmd_create_or_set(state, ctx, inv, &bundle, name, true);
        }
        "delete" => {
            let Some(&name) = parts.get(1) else {
                let _ = inv.reply(&format_text("&cUsage: /pw delete <name>"));
                return;
            };
            cmd_delete(state, inv, &bundle, name);
        }
        "edit" | "settings" => {
            let Some(&name) = parts.get(1) else {
                let _ = inv.reply(&format_text("&cUsage: /pw edit <name>"));
                return;
            };
            cmd_edit(state, ctx, inv, &bundle, name);
        }
        "setdesc" => {
            if parts.len() < 3 {
                let _ = inv.reply(&format_text("&cUsage: /pw setdesc <warp> <description>"));
                return;
            }
            let desc = parts[2..].join(" ");
            cmd_setdesc(state, inv, &bundle, parts[1], &desc);
        }
        "setcategory" => {
            let (Some(&name), Some(&cat)) = (parts.get(1), parts.get(2)) else {
                let _ = inv.reply(&format_text("&cUsage: /pw setcategory <warp> <category|none>"));
                return;
            };
            cmd_setcategory(state, inv, &bundle, name, cat);
        }
        "setprice" => {
            let (Some(&name), Some(&amt_str)) = (parts.get(1), parts.get(2)) else {
                let _ = inv.reply(&format_text("&cUsage: /pw setprice <warp> <amount> [currency]"));
                return;
            };
            cmd_setprice(state, inv, &bundle, name, amt_str, parts.get(3).copied());
        }
        "seticon" => {
            let Some(&name) = parts.get(1) else {
                let _ = inv.reply(&format_text("&cUsage: /pw seticon <warp> [material|reset]"));
                return;
            };
            cmd_seticon(state, ctx, inv, &bundle, name, parts.get(2).copied());
        }
        "setaccess" => {
            let (Some(&name), Some(&mode_str)) = (parts.get(1), parts.get(2)) else {
                let _ = inv.reply(&format_text(
                    "&cUsage: /pw setaccess <warp> <public|whitelisted|private>",
                ));
                return;
            };
            cmd_setaccess(state, inv, &bundle, name, mode_str);
        }
        "whitelist" => cmd_access_list(state, inv, &bundle, AccessKind::Whitelist, &parts[1..]),
        "blacklist" => cmd_access_list(state, inv, &bundle, AccessKind::Blacklist, &parts[1..]),
        "rate" => {
            let (Some(&name), Some(&rating_arg)) = (parts.get(1), parts.get(2)) else {
                let _ = inv.reply(&format_text("&cUsage: /pw rate <warp> <1-5|remove>"));
                return;
            };
            cmd_rate(state, inv, &bundle, name, rating_arg);
        }
        "favorite" => {
            let Some(&name) = parts.get(1) else {
                let _ = inv.reply(&format_text("&cUsage: /pw favorite <warp>"));
                return;
            };
            cmd_favorite(state, inv, &bundle, name);
        }
        "info" => {
            let Some(&name) = parts.get(1) else {
                let _ = inv.reply(&format_text("&cUsage: /pw info <warp>"));
                return;
            };
            cmd_info(state, inv, &bundle, name);
        }
        "list" => {
            let page = parts
                .get(1)
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(1)
                .max(1);
            cmd_list(state, inv, &bundle, page);
        }
        "mywarps" => {
            let Sender::Player(uuid) = inv.sender() else {
                let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("commands.player-only", &[])));
                return;
            };
            let pw = Arc::clone(state);
            let sort_index = bundle.config.default_sort_index;
            let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                let _ = gui::open_screen(
                    &pw,
                    pctx,
                    uuid,
                    Screen::MyWarps {
                        page: 0,
                        category: None,
                        search: None,
                        sort_index,
                    },
                    Vec::new(),
                );
                Ok(())
            });
        }
        "reload" => {
            if !sender_has(inv, "adminsuite.playerwarps.reload") {
                let _ =
                    inv.reply(&bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])));
                return;
            }
            cmd_reload(state, inv);
        }
        "admin" => dispatch_admin(state, inv, &parts[1..]),
        _ => {
            // Direct `/pw <name>` shortcut!
            cmd_warp(state, ctx, inv, &bundle, first);
        }
    }
}

fn cmd_open(
    state: &Arc<PluginState>,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    bundle: &PluginConfigBundle,
    category: Option<&str>,
) {
    let Sender::Player(uuid) = inv.sender() else {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("commands.player-only", &[])));
        return;
    };
    if !sender_has(inv, "adminsuite.playerwarps.use") {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])));
        return;
    }
    match category {
        Some(cat) if !cat.eq_ignore_ascii_case("all") => {
            let resolved = bundle
                .config
                .find_category_id(cat)
                .unwrap_or_else(|| cat.to_owned());
            let pw = Arc::clone(state);
            let sort_index = bundle.config.default_sort_index;
            let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                let _ = gui::open_screen(
                    &pw,
                    pctx,
                    uuid,
                    Screen::Warps {
                        page: 0,
                        category: Some(resolved),
                        search: None,
                        sort_index,
                    },
                    Vec::new(),
                );
                Ok(())
            });
        }
        Some(_) => {
            let pw = Arc::clone(state);
            let sort_index = bundle.config.default_sort_index;
            let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                let _ = gui::open_screen(
                    &pw,
                    pctx,
                    uuid,
                    Screen::Warps {
                        page: 0,
                        category: None,
                        search: None,
                        sort_index,
                    },
                    Vec::new(),
                );
                Ok(())
            });
        }
        None => {
            let pw = Arc::clone(state);
            let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                let _ = gui::open_default_gui(&pw, pctx, uuid);
                Ok(())
            });
        }
    }
}

fn cmd_warp(
    state: &Arc<PluginState>,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    bundle: &PluginConfigBundle,
    name: &str,
) {
    let Sender::Player(uuid) = inv.sender() else {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("commands.player-only", &[])));
        return;
    };
    if !sender_has(inv, "adminsuite.playerwarps.warp") {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])));
        return;
    }
    let cs = bundle.config.warp_naming.case_sensitive;
    match state.storage.get_warp_by_name(name, cs) {
        Ok(Some(warp)) => teleport::initiate_teleport(state, ctx, uuid, &warp),
        Ok(None) => {
            let _ = inv.reply(
                &bundle.prefixed(&bundle.lang.get("errors.not-found", &[("warp", name)])),
            );
        }
        Err(e) => {
            let _ = inv.reply(&format_text(&format!("&cDatabase error: {e}")));
        }
    }
}

fn cmd_create_or_set(
    state: &Arc<PluginState>,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    bundle: &PluginConfigBundle,
    name: &str,
    allow_update_existing: bool,
) {
    let Sender::Player(uuid) = inv.sender() else {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("commands.player-only", &[])));
        return;
    };
    if !sender_has(inv, "adminsuite.playerwarps.create") {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])));
        return;
    }

    let Ok(loc) = ctx.player(uuid).location() else {
        let _ = inv.reply(&format_text("&cCould not determine your current location."));
        return;
    };
    let Some(world_name) = super::world_folder_name(loc.world) else {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("errors.invalid-world", &[])));
        return;
    };

    if bundle.config.is_world_disallowed(&world_name) {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("errors.disallowed-world", &[])));
        return;
    }

    // Check protection hook if any protection plugin is enabled in hooks.yml.
    if bundle.hooks.any_protection_enabled() {
        let block_pos = BlockPos {
            x: loc.pos.x.floor() as i32,
            y: loc.pos.y.floor() as i32,
            z: loc.pos.z.floor() as i32,
        };
        if services::may(Some(uuid), ProtAction::Place, World(loc.world), block_pos)
            .is_ok_and(|allowed| !allowed)
        {
            let _ =
                inv.reply(&bundle.prefixed(&bundle.lang.get("errors.cannot-create-here", &[])));
            return;
        }
    }

    let p_uuid_str = format_uuid(uuid);
    let cs = bundle.config.warp_naming.case_sensitive;

    // If `/pw set <existing>` and owned by caller, update its location!
    if allow_update_existing
        && let Ok(Some(existing)) = state.storage.get_warp_by_name(name, cs)
    {
        if existing.owner_uuid.eq_ignore_ascii_case(&p_uuid_str)
            || sender_has(inv, "adminsuite.playerwarps.admin")
        {
            match state.storage.update_location(
                existing.id,
                &world_name,
                loc.pos.x,
                loc.pos.y,
                loc.pos.z,
                loc.yaw,
                loc.pitch,
            ) {
                Ok(_) => {
                    let _ = inv.reply(
                        &bundle.prefixed(&bundle.lang.get("editor.update-location", &[])),
                    );
                }
                Err(e) => {
                    let _ = inv.reply(&format_text(&format!("&cFailed to update warp: {e}")));
                }
            }
            return;
        }
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("errors.not-your-warp", &[])));
        return;
    }

    // Validate name rules
    if let Err(err) = bundle.config.validate_warp_name(name) {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get(name_err_lang_key(err), &[])));
        return;
    }

    if state
        .storage
        .get_warp_by_name(name, cs)
        .ok()
        .flatten()
        .is_some()
    {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("errors.name-exists", &[])));
        return;
    }

    // Check warp limit via permissions (`axplayerwarps.warps.<n>`)
    let current_count = state.storage.player_warp_count(&p_uuid_str).unwrap_or(0);
    let limit = resolve_warp_limit(
        |node| Player::new(uuid).has_permission(node).unwrap_or(false),
        bundle.config.default_warp_limit,
    );
    if let Some(max_warps) = limit
        && current_count >= max_warps
    {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get(
            "errors.limit-reached",
            &[
                ("current", &current_count.to_string()),
                ("limit", &max_warps.to_string()),
            ],
        )));
        return;
    }

    // Creation cost & confirmation
    let cost_cfg = &bundle.config.warp_creation_cost;
    if cost_cfg.enabled && cost_cfg.price > 0.0 {
        let price_str = bundle.format_price(cost_cfg.price, &cost_cfg.currency);
        if !economy::has_balance(
            Some(ctx),
            &bundle.currencies,
            uuid,
            &cost_cfg.currency,
            cost_cfg.price,
        ) {
            let _ = inv.reply(&bundle.prefixed(&bundle.lang.get(
                "errors.create-not-enough-currency",
                &[("price", &price_str)],
            )));
            return;
        }
        if cost_cfg.confirm {
            let key = format!("create:{}", name.to_ascii_lowercase());
            if !state
                .teleports
                .consume_or_arm_confirm(uuid, &key, bundle.config.confirmation_ms)
            {
                let _ = inv.reply(&bundle.prefixed(
                    &bundle
                        .lang
                        .get("create.confirm", &[("price", &price_str)]),
                ));
                return;
            }
        }
        match economy::withdraw(
            Some(ctx),
            &bundle.currencies,
            uuid,
            &cost_cfg.currency,
            cost_cfg.price,
        ) {
            ChargeOutcome::Ok => {}
            ChargeOutcome::InsufficientFunds | ChargeOutcome::Unavailable => {
                let _ = inv.reply(&bundle.prefixed(&bundle.lang.get(
                    "errors.create-not-enough-currency",
                    &[("price", &price_str)],
                )));
                return;
            }
        }
    }

    let owner_name = Player::new(uuid)
        .name()
        .unwrap_or_else(|_| "Player".to_owned());
    let new_warp = NewWarp {
        name: name.to_owned(),
        owner_uuid: p_uuid_str,
        owner_name,
        world: world_name,
        x: loc.pos.x,
        y: loc.pos.y,
        z: loc.pos.z,
        yaw: loc.yaw,
        pitch: loc.pitch,
        currency: bundle.currencies.default_currency_name(),
        is_server_warp: false,
    };
    match state.storage.create_warp(&new_warp, cs) {
        Ok(created) => {
            let _ = inv.reply(
                &bundle.prefixed(&bundle.lang.get("create.created", &[("warp", &created.name)])),
            );
        }
        Err(e) => {
            let _ = inv.reply(&format_text(&format!("&cFailed to create warp: {e}")));
        }
    }
}

fn require_owned_warp(
    state: &PluginState,
    inv: &Invocation<'_>,
    bundle: &PluginConfigBundle,
    name: &str,
) -> Option<super::model::Warp> {
    let cs = bundle.config.warp_naming.case_sensitive;
    let Some(warp) = state.storage.get_warp_by_name(name, cs).ok().flatten() else {
        let _ =
            inv.reply(&bundle.prefixed(&bundle.lang.get("errors.not-found", &[("warp", name)])));
        return None;
    };
    if let Sender::Player(uuid) = inv.sender()
        && !sender_has(inv, "adminsuite.playerwarps.admin")
        && !warp.owner_uuid.eq_ignore_ascii_case(&format_uuid(uuid))
    {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("errors.not-your-warp", &[])));
        return None;
    }
    Some(warp)
}

fn cmd_delete(
    state: &PluginState,
    inv: &Invocation<'_>,
    bundle: &PluginConfigBundle,
    name: &str,
) {
    if !sender_has(inv, "adminsuite.playerwarps.delete") {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])));
        return;
    }
    let Some(warp) = require_owned_warp(state, inv, bundle, name) else {
        return;
    };
    if state.storage.delete_warp(warp.id).unwrap_or(false) {
        let _ = inv.reply(
            &bundle.prefixed(&bundle.lang.get("delete.deleted", &[("warp", &warp.name)])),
        );
    }
}

fn cmd_edit(
    state: &Arc<PluginState>,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    bundle: &PluginConfigBundle,
    name: &str,
) {
    let Sender::Player(uuid) = inv.sender() else {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("commands.player-only", &[])));
        return;
    };
    if !sender_has(inv, "adminsuite.playerwarps.edit") {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])));
        return;
    }
    let Some(warp) = require_owned_warp(state, inv, bundle, name) else {
        return;
    };
    let pw = Arc::clone(state);
    let warp_id = warp.id;
    let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
        let _ = gui::open_screen(&pw, pctx, uuid, Screen::EditWarp { warp_id }, Vec::new());
        Ok(())
    });
}

fn cmd_setdesc(
    state: &PluginState,
    inv: &Invocation<'_>,
    bundle: &PluginConfigBundle,
    name: &str,
    desc: &str,
) {
    if !sender_has(inv, "adminsuite.playerwarps.edit") {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])));
        return;
    }
    let Some(warp) = require_owned_warp(state, inv, bundle, name) else {
        return;
    };
    let normalized = desc.replace("\\n", "\n");
    let lines: Vec<&str> = normalized.lines().collect();
    if lines.len() > bundle.config.warp_description.max_lines {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("errors.max-lines", &[])));
        return;
    }
    for line in &lines {
        if line.chars().count() > bundle.config.warp_description.max_line_length {
            let max_len = bundle.config.warp_description.max_line_length.to_string();
            let _ = inv.reply(
                &bundle.prefixed(&bundle.lang.get("errors.max-length", &[("length", &max_len)])),
            );
            return;
        }
    }
    if state.storage.update_description(warp.id, &normalized).is_ok() {
        let _ = inv.reply(&bundle.prefixed(&format!(
            "&#BBFFDDUpdated description for &#33EEBB{}&#BBFFDD!",
            warp.name
        )));
    }
}

fn cmd_setcategory(
    state: &PluginState,
    inv: &Invocation<'_>,
    bundle: &PluginConfigBundle,
    name: &str,
    cat: &str,
) {
    if !sender_has(inv, "adminsuite.playerwarps.edit") {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])));
        return;
    }
    let Some(warp) = require_owned_warp(state, inv, bundle, name) else {
        return;
    };
    let resolved = if cat.eq_ignore_ascii_case("none") || cat.eq_ignore_ascii_case("clear") {
        String::new()
    } else if let Some(id) = bundle.config.find_category_id(cat) {
        id
    } else {
        let avail: Vec<&str> = bundle
            .config
            .categories
            .iter()
            .map(|c| c.id.as_str())
            .collect();
        let _ = inv.reply(&bundle.prefixed(&format!(
            "&#FF4444Unknown category '{cat}'. Valid: {}",
            avail.join(", ")
        )));
        return;
    };
    if state.storage.update_category(warp.id, &resolved).is_ok() {
        let label = bundle.category_display_name(&resolved);
        let _ = inv.reply(&bundle.prefixed(&format!(
            "&#BBFFDDSet category of &#33EEBB{} &#BBFFDDto &#33EEBB{label}&#BBFFDD!",
            warp.name
        )));
    }
}

fn cmd_setprice(
    state: &PluginState,
    inv: &Invocation<'_>,
    bundle: &PluginConfigBundle,
    name: &str,
    amt_str: &str,
    currency: Option<&str>,
) {
    if !sender_has(inv, "adminsuite.playerwarps.edit") {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])));
        return;
    }
    let Some(warp) = require_owned_warp(state, inv, bundle, name) else {
        return;
    };
    let Ok(amount) = amt_str.parse::<f64>() else {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("errors.not-a-number", &[])));
        return;
    };
    if !amount.is_finite() || amount < 0.0 {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("errors.must-be-positive", &[])));
        return;
    }
    let cur = match currency {
        Some(c) => bundle
            .currencies
            .find(c)
            .map_or_else(|| c.to_owned(), |e| e.id.clone()),
        None if !warp.currency.is_empty() => warp.currency.clone(),
        None => bundle.currencies.default_currency_name(),
    };
    if state.storage.update_price(warp.id, amount, &cur).is_ok() {
        let formatted = bundle.format_price(amount, &cur);
        let _ = inv.reply(&bundle.prefixed(&format!(
            "&#BBFFDDSet teleport price of &#33EEBB{} &#BBFFDDto &#33EEBB{formatted}&#BBFFDD!",
            warp.name
        )));
    }
}

fn cmd_seticon(
    state: &PluginState,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    bundle: &PluginConfigBundle,
    name: &str,
    explicit_mat: Option<&str>,
) {
    if !sender_has(inv, "adminsuite.playerwarps.edit") {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])));
        return;
    }
    let Some(warp) = require_owned_warp(state, inv, bundle, name) else {
        return;
    };

    let new_icon = if let Some(mat) = explicit_mat {
        if mat.eq_ignore_ascii_case("reset") || mat.eq_ignore_ascii_case("clear") {
            String::new()
        } else {
            mat.to_ascii_uppercase()
        }
    } else if let Sender::Player(uuid) = inv.sender() {
        match ctx.player(uuid).entity().slot("weapon.mainhand") {
            Ok(stack) if !stack.is_empty() => stack
                .kind()
                .ok()
                .and_then(|k| k.name().ok())
                .map(|m| m.strip_prefix("minecraft:").unwrap_or(&m).to_ascii_uppercase())
                .unwrap_or_default(),
            _ => String::new(),
        }
    } else {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("commands.player-only", &[])));
        return;
    };

    if state.storage.update_icon(warp.id, &new_icon).is_ok() {
        let key = if new_icon.is_empty() {
            "editor.remove-icon"
        } else {
            "editor.update-icon"
        };
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get(key, &[])));
    }
}

fn cmd_setaccess(
    state: &PluginState,
    inv: &Invocation<'_>,
    bundle: &PluginConfigBundle,
    name: &str,
    mode_str: &str,
) {
    if !sender_has(inv, "adminsuite.playerwarps.edit") {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])));
        return;
    }
    let Some(warp) = require_owned_warp(state, inv, bundle, name) else {
        return;
    };
    let Some(mode) = AccessMode::parse(mode_str) else {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get(
            "commands.invalid-value",
            &[("value", mode_str)],
        )));
        return;
    };
    if state.storage.update_access_mode(warp.id, mode).is_ok() {
        let label = bundle.access_display(mode);
        let _ = inv.reply(&bundle.prefixed(&format!(
            "&#BBFFDDSet access of &#33EEBB{} &#BBFFDDto {label}&#BBFFDD!",
            warp.name
        )));
    }
}

fn cmd_access_list(
    state: &PluginState,
    inv: &Invocation<'_>,
    bundle: &PluginConfigBundle,
    kind: AccessKind,
    args: &[&str],
) {
    if !sender_has(inv, "adminsuite.playerwarps.edit") {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])));
        return;
    }
    let label = kind.as_str();
    let (Some(&op), Some(&warp_name)) = (args.first(), args.get(1)) else {
        let _ = inv.reply(&format_text(&format!(
            "&cUsage: /pw {label} <add|remove|list|clear> <warp> [player]"
        )));
        return;
    };
    let Some(warp) = require_owned_warp(state, inv, bundle, warp_name) else {
        return;
    };

    match op.to_ascii_lowercase().as_str() {
        "list" => {
            let entries = state.storage.list_access(warp.id, kind).unwrap_or_default();
            if entries.is_empty() {
                let _ = inv.reply(&bundle.prefixed(&format!(
                    "&#BBFFDDNo players on &#33EEBB{}&#BBFFDD's {label}.",
                    warp.name
                )));
            } else {
                let names: Vec<&str> = entries
                    .iter()
                    .map(|e| {
                        if e.target_name.is_empty() {
                            e.target_uuid.as_str()
                        } else {
                            e.target_name.as_str()
                        }
                    })
                    .collect();
                let _ = inv.reply(&bundle.prefixed(&format!(
                    "&#33EEBB{} &#BBFFDD{label} ({}): &f{}",
                    warp.name,
                    names.len(),
                    names.join(", ")
                )));
            }
        }
        "clear" => {
            let _ = state.storage.clear_access(warp.id, kind);
            let _ = inv.reply(&bundle.prefixed(&bundle.lang.get(&format!("{label}.clear"), &[])));
        }
        "add" | "remove" => {
            let Some(&player_name) = args.get(2) else {
                let _ = inv.reply(&format_text(&format!(
                    "&cUsage: /pw {label} {op} <warp> <player>"
                )));
                return;
            };
            let Some((target_uuid, real_name)) = super::resolve_player_identity(state, player_name)
            else {
                let _ = inv.reply(&bundle.prefixed(&bundle.lang.get(
                    "errors.player-not-found",
                    &[("player", player_name)],
                )));
                return;
            };
            if op.eq_ignore_ascii_case("add") {
                if let Sender::Player(uuid) = inv.sender()
                    && target_uuid.eq_ignore_ascii_case(&format_uuid(uuid))
                {
                    let _ = inv.reply(
                        &bundle.prefixed(&bundle.lang.get(&format!("errors.{label}-self"), &[])),
                    );
                    return;
                }
                let _ = state
                    .storage
                    .add_access(warp.id, &target_uuid, &real_name, kind);
                let _ = inv.reply(&bundle.prefixed(
                    &bundle
                        .lang
                        .get(&format!("{label}.add"), &[("player", &real_name)]),
                ));
            } else {
                let _ = state.storage.remove_access(warp.id, &target_uuid, kind);
                let _ = inv.reply(&bundle.prefixed(
                    &bundle
                        .lang
                        .get(&format!("{label}.remove"), &[("player", &real_name)]),
                ));
            }
        }
        _ => {
            let _ = inv.reply(&format_text(&format!(
                "&cUsage: /pw {label} <add|remove|list|clear> <warp> [player]"
            )));
        }
    }
}

fn cmd_rate(
    state: &PluginState,
    inv: &Invocation<'_>,
    bundle: &PluginConfigBundle,
    name: &str,
    rating_arg: &str,
) {
    let Sender::Player(uuid) = inv.sender() else {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("commands.player-only", &[])));
        return;
    };
    if !sender_has(inv, "adminsuite.playerwarps.rate") {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])));
        return;
    }
    let cs = bundle.config.warp_naming.case_sensitive;
    let Some(warp) = state.storage.get_warp_by_name(name, cs).ok().flatten() else {
        let _ =
            inv.reply(&bundle.prefixed(&bundle.lang.get("errors.not-found", &[("warp", name)])));
        return;
    };
    let p_uuid_str = format_uuid(uuid);
    if rating_arg.eq_ignore_ascii_case("remove") || rating_arg.eq_ignore_ascii_case("clear") {
        let _ = state.storage.remove_rating(warp.id, &p_uuid_str);
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("rate.remove", &[])));
        return;
    }
    match rating_arg.parse::<u8>() {
        Ok(stars) if (1..=5).contains(&stars) => {
            if state.storage.set_rating(warp.id, &p_uuid_str, stars).is_ok() {
                let _ = inv.reply(&bundle.prefixed(
                    &bundle
                        .lang
                        .get("rate.add", &[("rating", &stars.to_string())]),
                ));
            }
        }
        _ => {
            let _ = inv.reply(&bundle.prefixed(&bundle.lang.get(
                "commands.out-of-range",
                &[("number", rating_arg), ("min", "1"), ("max", "5")],
            )));
        }
    }
}

fn cmd_favorite(
    state: &PluginState,
    inv: &Invocation<'_>,
    bundle: &PluginConfigBundle,
    name: &str,
) {
    let Sender::Player(uuid) = inv.sender() else {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("commands.player-only", &[])));
        return;
    };
    if !sender_has(inv, "adminsuite.playerwarps.favorite") {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])));
        return;
    }
    let cs = bundle.config.warp_naming.case_sensitive;
    let Some(warp) = state.storage.get_warp_by_name(name, cs).ok().flatten() else {
        let _ =
            inv.reply(&bundle.prefixed(&bundle.lang.get("errors.not-found", &[("warp", name)])));
        return;
    };
    let now_fav = state
        .storage
        .toggle_favorite(&format_uuid(uuid), warp.id)
        .unwrap_or(false);
    let key = if now_fav {
        "favorite.add"
    } else {
        "favorite.remove"
    };
    let _ = inv.reply(&bundle.prefixed(&bundle.lang.get(key, &[])));
}

fn cmd_info(
    state: &PluginState,
    inv: &Invocation<'_>,
    bundle: &PluginConfigBundle,
    name: &str,
) {
    if !sender_has(inv, "adminsuite.playerwarps.info") {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])));
        return;
    }
    let cs = bundle.config.warp_naming.case_sensitive;
    let Some(view) = state.storage.get_warp_view_by_name(name, cs).ok().flatten() else {
        let _ =
            inv.reply(&bundle.prefixed(&bundle.lang.get("errors.not-found", &[("warp", name)])));
        return;
    };
    let lines = bundle.expand_warp_lore(&bundle.lang.info, &view, None);
    send_lines(inv, &lines);
}

fn cmd_list(
    state: &PluginState,
    inv: &Invocation<'_>,
    bundle: &PluginConfigBundle,
    page: usize,
) {
    if !sender_has(inv, "adminsuite.playerwarps.list") {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])));
        return;
    }
    let mut views = state.storage.list_all_warp_views().unwrap_or_default();
    if let Sender::Player(uuid) = inv.sender()
        && !sender_has(inv, "adminsuite.playerwarps.bypass-access")
    {
        let u = format_uuid(uuid);
        views.retain(|v| {
            v.warp.access_mode != AccessMode::Private || v.warp.owner_uuid.eq_ignore_ascii_case(&u)
        });
    }
    let sort_mode = bundle.config.default_sort_mode();
    sort_warp_views(&mut views, &sort_mode, None);

    const PER_PAGE: usize = 10;
    let total_pages = views.len().div_ceil(PER_PAGE).max(1);
    let page = page.min(total_pages);
    let _ = inv.reply(&bundle.prefixed(&format!(
        "&#33EEBBPlayer Warps &7({} total, page {page}/{total_pages}):",
        views.len()
    )));
    let start = (page - 1) * PER_PAGE;
    for view in views.iter().skip(start).take(PER_PAGE) {
        let rating = compact_rating_label(&view.stats);
        let price = bundle.format_price(view.warp.teleport_price, &view.warp.currency);
        let _ = inv.reply(&format_text(&format!(
            " &7- &#33EEBB{} &7by &f{} &7| Visits: &f{} &7| Rating: &#FFDD00{rating} &7| Cost: &#BBFFDD{price}",
            view.warp.name, view.warp.owner_name, view.warp.visits
        )));
    }
}

fn cmd_reload(state: &PluginState, inv: &Invocation<'_>) {
    match state.reload_config() {
        Ok(warnings) => {
            let bundle = state.bundle.read().clone();
            let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("reload.success", &[])));
            for w in warnings.iter().take(5) {
                let _ = inv.reply(&format_text(&format!("&e  warn: {w}")));
            }
        }
        Err(e) => {
            let _ = inv.reply(&format_text(&format!("&cReload failed: {e}")));
        }
    }
}

// ============================================================================
// Admin Subcommands
// ============================================================================

fn dispatch_admin(state: &PluginState, inv: &Invocation<'_>, args: &[&str]) {
    let bundle = state.bundle.read().clone();
    if !sender_has(inv, "adminsuite.playerwarps.admin") {
        let _ = inv.reply(&bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])));
        return;
    }

    let sub = args.first().copied().unwrap_or("help").to_ascii_lowercase();
    match sub.as_str() {
        "help" => send_lines(inv, &bundle.lang.admin_help),
        "reload" => cmd_reload(state, inv),
        "delete" => {
            let Some(&name) = args.get(1) else {
                let _ = inv.reply(&format_text("&cUsage: /pw admin delete <warp>"));
                return;
            };
            let cs = bundle.config.warp_naming.case_sensitive;
            match state.storage.get_warp_by_name(name, cs) {
                Ok(Some(warp)) => {
                    let _ = state.storage.delete_warp(warp.id);
                    let _ = inv.reply(&bundle.prefixed(
                        &bundle.lang.get("admin.deleted", &[("warp", &warp.name)]),
                    ));
                }
                Ok(None) => {
                    let _ = inv.reply(
                        &bundle.prefixed(&bundle.lang.get("errors.not-found", &[("warp", name)])),
                    );
                }
                Err(e) => {
                    let _ = inv.reply(&format_text(&format!("&cDatabase error: {e}")));
                }
            }
        }
        "setowner" => {
            let (Some(&warp_name), Some(&player_name)) = (args.get(1), args.get(2)) else {
                let _ = inv.reply(&format_text("&cUsage: /pw admin setowner <warp> <player>"));
                return;
            };
            let cs = bundle.config.warp_naming.case_sensitive;
            let Some(warp) = state.storage.get_warp_by_name(warp_name, cs).ok().flatten() else {
                let _ = inv.reply(&bundle.prefixed(
                    &bundle.lang.get("errors.not-found", &[("warp", warp_name)]),
                ));
                return;
            };
            let Some((target_uuid, real_name)) = super::resolve_player_identity(state, player_name)
            else {
                let _ = inv.reply(&bundle.prefixed(
                    &bundle
                        .lang
                        .get("errors.player-not-found", &[("player", player_name)]),
                ));
                return;
            };
            if state
                .storage
                .transfer_owner(warp.id, &target_uuid, &real_name)
                .is_ok()
            {
                let _ = inv.reply(&bundle.prefixed(&bundle.lang.get(
                    "admin.setowner",
                    &[("warp", &warp.name), ("player", &real_name)],
                )));
                if let Some(u) = parse_uuid(&target_uuid) {
                    let _ = Player::new(u).send(bundle.prefixed(&bundle.lang.get(
                        "editor.new-owner",
                        &[("player", "Admin"), ("warp", &warp.name)],
                    )));
                }
            }
        }
        "stats" => match state.storage.database_stats() {
            Ok(st) => {
                let _ = inv.reply(&bundle.prefixed(&format!(
                    "&#33EEBBStats: &f{} warps &7| &f{} visits &7| &f{} ratings &7| &f{} favorites &7| &f{} access entries &7| Config: &f{}",
                    st.total_warps,
                    st.total_visits,
                    st.total_ratings,
                    st.total_favorites,
                    st.total_access_entries,
                    bundle.config_dir.display()
                )));
            }
            Err(e) => {
                let _ = inv.reply(&format_text(&format!("&cStats error: {e}")));
            }
        },
        "export" => {
            let filename = args.get(1).copied().unwrap_or("warps_export.json");
            let path = resolve_migration_path(&state.data_dir, filename);
            match state.storage.export_to_file(&path) {
                Ok(exported) => {
                    let _ = inv.reply(&bundle.prefixed(&format!(
                        "&#33FF33Exported &f{} warps, {} ratings, {} favorites, {} recents, {} access entries &#33FF33to &f{}",
                        exported.warps.len(),
                        exported.ratings.len(),
                        exported.favorites.len(),
                        exported.recents.len(),
                        exported.access.len(),
                        path.display()
                    )));
                }
                Err(e) => {
                    let _ = inv.reply(&format_text(&format!("&cExport failed: {e}")));
                }
            }
        }
        "import" => {
            let Some(&filename) = args.get(1) else {
                let _ = inv.reply(&format_text(
                    "&cUsage: /pw admin import <filename.json|filename.yml>",
                ));
                return;
            };
            let path = resolve_migration_path(&state.data_dir, filename);
            match state.storage.import_from_file(&path) {
                Ok(rep) => {
                    let _ = inv.reply(&bundle.prefixed(&format!(
                        "&#33FF33Imported &f{} warps, {} ratings, {} favorites, {} recents, {} access entries &#33FF33from &f{}",
                        rep.warps,
                        rep.ratings,
                        rep.favorites,
                        rep.recents,
                        rep.access,
                        path.display()
                    )));
                }
                Err(e) => {
                    let _ = inv.reply(&format_text(&format!("&cImport failed: {e}")));
                }
            }
        }
        _ => send_lines(inv, &bundle.lang.admin_help),
    }
}

/// Resolves a migration filename safely inside `data_dir` (preventing path traversal outside `data_dir`
/// while permitting filenames in `data_dir`).
fn resolve_migration_path(data_dir: &std::path::Path, filename: &str) -> PathBuf {
    let clean = std::path::Path::new(filename)
        .file_name()
        .map_or_else(|| "warps_export.json".to_owned(), |f| f.to_string_lossy().into_owned());
    data_dir.join(clean)
}
