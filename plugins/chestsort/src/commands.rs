//! `/sort` (`/chestsort`, `/cs`) and `/invsort` (`/isort`) commands and permissions.

use std::sync::Arc;

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, Owner, PermissionDefault, Sender, scheduler};

use crate::ChestSort;
use crate::runtime::{
    PERM_ADMIN, PERM_AUTOMATIC, PERM_HK_DOUBLE, PERM_HK_LEFT, PERM_HK_MIDDLE, PERM_HK_OUTSIDE,
    PERM_HK_RIGHT, PERM_HK_SHIFT, PERM_HK_SHIFT_RIGHT, PERM_RELOAD, PERM_USE, PERM_USE_INV,
    RuntimeState, has_perm, open_settings_gui, sort_player_inventory,
};
use crate::text::to_text;

/// All permissions registered by `chestsort`.
pub const CORE_PERMISSIONS: &[(&str, PermissionDefault)] = &[
    (PERM_USE, PermissionDefault::True),
    (PERM_USE_INV, PermissionDefault::True),
    (PERM_AUTOMATIC, PermissionDefault::True),
    (PERM_HK_MIDDLE, PermissionDefault::True),
    (PERM_HK_SHIFT, PermissionDefault::True),
    (PERM_HK_DOUBLE, PermissionDefault::True),
    (PERM_HK_SHIFT_RIGHT, PermissionDefault::True),
    (PERM_HK_LEFT, PermissionDefault::True),
    (PERM_HK_RIGHT, PermissionDefault::True),
    (PERM_HK_OUTSIDE, PermissionDefault::True),
    (PERM_ADMIN, PermissionDefault::Op),
    (PERM_RELOAD, PermissionDefault::Op),
];

/// Primary chest sort command and aliases.
pub const SORT_COMMANDS: &[&str] = &["sort", "chestsort", "cs"];
/// Primary inventory sort command and aliases.
pub const INVSORT_COMMANDS: &[&str] = &["invsort", "isort", "inventorysort"];

/// Registers all `chestsort.*` permission nodes.
pub fn register_permissions(load: &mut Load<ChestSort, Concurrent>) -> Result<()> {
    for &(node, default) in CORE_PERMISSIONS {
        load.permission(node, default)?;
    }
    Ok(())
}

/// Registers metadata for all `chestsort.*` permission nodes with `permcore`.
pub fn register_perm_meta() {
    use abi_support::perms::register_perm_meta as reg;
    reg(PERM_USE, "Sắp xếp rương tự động và thủ công", "Sort chests automatically and manually", "/cs", 1);
    reg(PERM_USE_INV, "Sắp xếp túi đồ cá nhân", "Sort player inventory", "/invsort", 1);
    reg(PERM_AUTOMATIC, "Bật/tắt tự động sắp xếp rương", "Toggle automatic chest sorting", "/cs", 1);
    reg(PERM_HK_MIDDLE, "Phím tắt chuột giữa để sắp xếp", "Middle-click hotkey sorting", "/cs", 1);
    reg(PERM_HK_SHIFT, "Phím tắt Shift+Click để sắp xếp", "Shift-click hotkey sorting", "/cs", 1);
    reg(PERM_HK_DOUBLE, "Phím tắt nhấp đúp để sắp xếp", "Double-click hotkey sorting", "/cs", 1);
    reg(PERM_HK_SHIFT_RIGHT, "Phím tắt Shift+Chuột phải để sắp xếp", "Shift-right-click hotkey sorting", "/cs", 1);
    reg(PERM_HK_LEFT, "Phím tắt chuột trái để sắp xếp", "Left-click hotkey sorting", "/cs", 1);
    reg(PERM_HK_RIGHT, "Phím tắt chuột phải để sắp xếp", "Right-click hotkey sorting", "/cs", 1);
    reg(PERM_HK_OUTSIDE, "Phím tắt nhấp ngoài rương để sắp xếp", "Click-outside hotkey sorting", "/cs", 1);
    reg(PERM_ADMIN, "Toàn quyền quản trị ChestSort", "Full ChestSort administrator access", "/cs", 2);
    reg(PERM_RELOAD, "Tải lại cấu hình ChestSort", "Reload ChestSort config", "/cs", 2);
}

/// Registers `/sort` (`/chestsort`, `/cs`) and `/invsort` (`/isort`).
pub fn register_commands(load: &mut Load<ChestSort, Concurrent>) -> Result<()> {
    for &root in SORT_COMMANDS {
        let cmd = Command::<ChestSort, Concurrent>::literal(root)
            .executes(|plugin, ctx, inv| {
                handle_sort_sub(&plugin.state, ctx, inv, "gui");
                Ok(1)
            })
            .then(
                Command::<ChestSort, Concurrent>::argument("args", ArgType::GreedyString)
                    .suggests(|_plugin, _ctx, req| Ok(suggest_sort(req.remaining())))
                    .executes(|plugin, ctx, inv| {
                        let args = inv.string("args").unwrap_or("");
                        handle_sort_sub(&plugin.state, ctx, inv, args);
                        Ok(1)
                    }),
            );
        if let Err(e) = load.command(cmd) {
            soulshale_plugin::warn!("chestsort skipped command '/{root}': {e}");
        }
    }

    for &root in INVSORT_COMMANDS {
        let cmd = Command::<ChestSort, Concurrent>::literal(root)
            .executes(|plugin, ctx, inv| {
                handle_invsort_sub(&plugin.state, ctx, inv, "");
                Ok(1)
            })
            .then(
                Command::<ChestSort, Concurrent>::argument("args", ArgType::GreedyString)
                    .suggests(|_plugin, _ctx, req| Ok(suggest_invsort(req.remaining())))
                    .executes(|plugin, ctx, inv| {
                        let args = inv.string("args").unwrap_or("");
                        handle_invsort_sub(&plugin.state, ctx, inv, args);
                        Ok(1)
                    }),
            );
        if let Err(e) = load.command(cmd) {
            soulshale_plugin::warn!("chestsort skipped command '/{root}': {e}");
        }
    }
    Ok(())
}

fn suggest_sort(remaining: &str) -> Vec<String> {
    let prefix = remaining.trim().to_ascii_lowercase();
    [
        "on",
        "off",
        "toggle",
        "gui",
        "hotkeys",
        "reload",
        "resetplayersettings",
        "status",
        "version",
        "help",
    ]
    .into_iter()
    .filter(|s| s.starts_with(&prefix))
    .map(str::to_owned)
    .collect()
}

fn suggest_invsort(remaining: &str) -> Vec<String> {
    let prefix = remaining.trim().to_ascii_lowercase();
    ["hotbar", "all", "on", "off", "toggle", "help"]
        .into_iter()
        .filter(|s| s.starts_with(&prefix))
        .map(str::to_owned)
        .collect()
}

fn has_perm_or_console(inv: &Invocation<'_>, perm: &str) -> bool {
    match inv.sender() {
        Sender::Player(uuid) => soulshale_plugin::Player::new(uuid)
            .has_permission(perm)
            .unwrap_or(false),
        _ => true,
    }
}

fn handle_sort_sub(state: &Arc<RuntimeState>, _ctx: &Ctx<'_>, inv: &Invocation<'_>, raw: &str) {
    let bundle = state.bundle();
    let sub = raw
        .split_whitespace()
        .next()
        .unwrap_or("gui")
        .to_ascii_lowercase();

    match sub.as_str() {
        "reload" => {
            if !has_perm_or_console(inv, PERM_RELOAD) && !has_perm_or_console(inv, PERM_ADMIN) {
                let _ = inv.reply(&to_text(&state.i18n.raw("errors.no_perm")));
                return;
            }
            let fresh = state.reload();
            for w in &fresh.warnings {
                soulshale_plugin::warn!("chestsort reload: {w}");
            }
            let cats = fresh.categories.categories.len().to_string();
            let pats = fresh.categories.total_patterns().to_string();
            let warns = fresh.warnings.len().to_string();
            let _ = inv.reply(&to_text(&state.i18n.get(
                "cmd.reload.ok",
                &[("categories", &cats), ("patterns", &pats), ("warnings", &warns)],
            )));
        }
        "resetplayersettings" => {
            if !has_perm_or_console(inv, PERM_ADMIN) {
                let _ = inv.reply(&to_text(&state.i18n.raw("errors.no_perm")));
                return;
            }
            let removed = state.reset_all_settings().to_string();
            let _ = inv.reply(&to_text(&state.i18n.get("cmd.reset.ok", &[("count", &removed)])));
        }
        "status" => {
            if !has_perm_or_console(inv, PERM_ADMIN) {
                let _ = inv.reply(&to_text(&state.i18n.raw("errors.no_perm")));
                return;
            }
            let cats = bundle.categories.categories.len().to_string();
            let pats = bundle.categories.total_patterns().to_string();
            let players = state.saved_player_count().to_string();
            let cfg_disp = bundle.config_dir.display().to_string();
            let _ = inv.reply(&to_text(&state.i18n.get(
                "cmd.status",
                &[
                    ("categories", &cats),
                    ("patterns", &pats),
                    ("players", &players),
                    ("method", &bundle.config.sorting_method_raw),
                    ("config", &cfg_disp),
                ],
            )));
        }
        "version" => {
            let _ = inv.reply(&to_text(&state.i18n.get(
                "cmd.version",
                &[
                    ("version", env!("CARGO_PKG_VERSION")),
                    ("upstream", &bundle.config.plugin_version),
                ],
            )));
        }
        "help" => {
            let _ = inv.reply(&to_text(&state.i18n.raw("help.sort")));
        }
        "on" | "off" | "toggle" | "gui" | "hotkeys" => {
            if !bundle.config.allow_commands {
                let _ = inv.reply(&to_text(&state.i18n.raw("errors.commands_disabled")));
                return;
            }
            let Sender::Player(player) = inv.sender() else {
                let _ = inv.reply(&to_text(&bundle.config.messages.error_players_only));
                return;
            };
            if !has_perm(&bundle, player, PERM_USE) {
                let _ = inv.reply(&to_text(&state.i18n.raw("errors.no_perm")));
                return;
            }
            match sub.as_str() {
                "on" => {
                    let mut s = state.settings_for(player);
                    s.sorting_enabled = true;
                    state.save_settings(player, s);
                    let _ = inv.reply(&to_text(&bundle.config.messages.sorting_enabled));
                }
                "off" => {
                    let mut s = state.settings_for(player);
                    s.sorting_enabled = false;
                    state.save_settings(player, s);
                    let _ = inv.reply(&to_text(&bundle.config.messages.sorting_disabled));
                }
                "toggle" => {
                    let mut s = state.settings_for(player);
                    s.sorting_enabled = !s.sorting_enabled;
                    let enabled = s.sorting_enabled;
                    state.save_settings(player, s);
                    let msg = if enabled {
                        &bundle.config.messages.sorting_enabled
                    } else {
                        &bundle.config.messages.sorting_disabled
                    };
                    let _ = inv.reply(&to_text(msg));
                }
                _ => {
                    let st = Arc::clone(state);
                    let _ = scheduler::run_on(Owner::of_entity(player), 0, move |pctx| {
                        let _ = open_settings_gui(&st, pctx, player);
                        Ok(())
                    });
                }
            }
        }
        other => {
            let msg = bundle
                .config
                .messages
                .error_invalid_options
                .replacen("%s", other, 1)
                .replacen("%s", "on, off, toggle, gui, reload, status, version", 1);
            let _ = inv.reply(&to_text(&msg));
        }
    }
}

fn handle_invsort_sub(state: &Arc<RuntimeState>, ctx: &Ctx<'_>, inv: &Invocation<'_>, raw: &str) {
    let bundle = state.bundle();
    if !bundle.config.allow_commands {
        let _ = inv.reply(&to_text(&state.i18n.raw("errors.commands_disabled")));
        return;
    }
    let Sender::Player(player) = inv.sender() else {
        let _ = inv.reply(&to_text(&bundle.config.messages.error_players_only));
        return;
    };
    if !has_perm(&bundle, player, PERM_USE_INV) {
        let _ = inv.reply(&to_text(&state.i18n.raw("errors.no_perm")));
        return;
    }

    let sub = raw
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();

    match sub.as_str() {
        "" => {
            let _ = sort_player_inventory(state, ctx, player, true, false);
            let _ = inv.reply(&to_text(&bundle.config.messages.player_inventory_sorted));
        }
        "hotbar" => {
            let _ = sort_player_inventory(state, ctx, player, false, true);
            let _ = inv.reply(&to_text(&bundle.config.messages.player_inventory_sorted));
        }
        "all" => {
            let _ = sort_player_inventory(state, ctx, player, true, true);
            let _ = inv.reply(&to_text(&bundle.config.messages.player_inventory_sorted));
        }
        "on" => {
            let mut s = state.settings_for(player);
            s.inv_sorting_enabled = true;
            state.save_settings(player, s);
            let _ = inv.reply(&to_text(&bundle.config.messages.inv_sorting_enabled));
        }
        "off" => {
            let mut s = state.settings_for(player);
            s.inv_sorting_enabled = false;
            state.save_settings(player, s);
            let _ = inv.reply(&to_text(&bundle.config.messages.inv_sorting_disabled));
        }
        "toggle" => {
            let mut s = state.settings_for(player);
            s.inv_sorting_enabled = !s.inv_sorting_enabled;
            let enabled = s.inv_sorting_enabled;
            state.save_settings(player, s);
            let msg = if enabled {
                &bundle.config.messages.inv_sorting_enabled
            } else {
                &bundle.config.messages.inv_sorting_disabled
            };
            let _ = inv.reply(&to_text(msg));
        }
        "help" => {
            let _ = inv.reply(&to_text(&state.i18n.raw("help.invsort")));
        }
        other => {
            let msg = bundle
                .config
                .messages
                .error_invalid_options
                .replacen("%s", other, 1)
                .replacen("%s", "hotbar, all, on, off, toggle, help", 1);
            let _ = inv.reply(&to_text(&msg));
        }
    }
}
