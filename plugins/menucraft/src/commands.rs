//! `/dm` (`/deluxemenus`, `/deluxemenu`, `/dmenu`), exact `deluxemenus.*` permissions,
//! and dynamic `open_command` registration for loaded menus.

use std::sync::Arc;

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, PermissionDefault, Player, Sender, raw};

use crate::MenuCraft;
use crate::config::{MenuRegistry, MetaValue};
use crate::runtime::{MenuState, execute_action_list, open_menu_for_player};

/// Registers all standard `deluxemenus.*` permission nodes.
pub fn register_permissions(load: &mut Load<MenuCraft, Concurrent>) -> Result<()> {
    load.permission("menucraft.admin", PermissionDefault::Op)?;
    load.permission("menucraft.open", PermissionDefault::Op)?;
    load.permission("menucraft.open.others", PermissionDefault::Op)?;
    load.permission("menucraft.open.bypass", PermissionDefault::Op)?;
    load.permission("menucraft.list", PermissionDefault::Op)?;
    load.permission("menucraft.reload", PermissionDefault::Op)?;
    load.permission("menucraft.execute", PermissionDefault::Op)?;
    load.permission("menucraft.meta", PermissionDefault::Op)?;
    load.permission("menucraft.dump", PermissionDefault::Op)?;
    load.permission("menucraft.menu.*", PermissionDefault::Op)?;
    Ok(())
}

/// Registers metadata for all `deluxemenus.*` permission nodes with `permcore`.
pub fn register_perm_meta() {
    use abi_support::perms::register_perm_meta as reg;
    reg("menucraft.admin", "Toàn quyền quản trị MenuCraft", "Full MenuCraft administrator access", "/mc", 2);
    reg("menucraft.open", "Mở menu tùy chỉnh", "Open a custom menu", "/mc", 2);
    reg("menucraft.open.others", "Mở menu cho người chơi khác", "Open menus for other players", "/mc", 2);
    reg("menucraft.open.bypass", "Bỏ qua điều kiện mở menu", "Bypass menu open requirements", "/mc", 2);
    reg("menucraft.list", "Xem danh sách menu đã nạp", "List loaded menus", "/mc", 2);
    reg("menucraft.reload", "Tải lại cấu hình menu", "Reload menu configurations", "/mc", 2);
    reg("menucraft.execute", "Chạy hành động menu từ lệnh", "Execute menu actions via command", "/mc", 2);
    reg("menucraft.meta", "Quản lý metadata người chơi", "Manage player menu metadata", "/mc", 2);
    reg("menucraft.dump", "Xuất dữ liệu debug menu", "Dump menu debug info", "/mc", 2);
    reg("menucraft.menu.*", "Quyền mở tất cả menu tùy chỉnh", "Wildcard permission to open all menus", "/mc", 2);
}

/// Registers `/mc`, `/menucraft`, `/menus`, and dynamic `open_command`s.
pub fn register_commands(load: &mut Load<MenuCraft, Concurrent>, state: &Arc<MenuState>) -> Result<()> {
    for root in ["mc", "menucraft", "menus"] {
        let cmd = Command::<MenuCraft, Concurrent>::literal(root)
            .executes(|plugin, ctx, inv| {
                let msg = dispatch_dm(&plugin.state, ctx, inv, "help");
                if !msg.is_empty() {
                    let _ = inv.reply(&Text::legacy(&msg));
                }
                Ok(1)
            })
            .then(
                Command::<MenuCraft, Concurrent>::argument("args", ArgType::GreedyString)
                    .suggests(|plugin, _ctx, req| Ok(suggest_dm(&plugin.state, req.remaining())))
                    .executes(|plugin, ctx, inv| {
                        let raw_args = inv.string("args").unwrap_or("");
                        let msg = dispatch_dm(&plugin.state, ctx, inv, raw_args);
                        if !msg.is_empty() {
                            let _ = inv.reply(&Text::legacy(&msg));
                        }
                        Ok(1)
                    }),
            );
        load.command(cmd)?;
    }

    // Dynamic `open_command` literals for loaded menus
    let open_cmds = state.registry.read().registerable_open_commands();
    for cmd_name in open_cmds {
        let target_alias = cmd_name.clone();
        let target_alias_args = cmd_name.clone();
        let cmd = Command::<MenuCraft, Concurrent>::literal(&cmd_name)
            .executes(move |plugin, _ctx, inv| {
                if let Sender::Player(uuid) = inv.sender() {
                    if !has_perm(inv, "menucraft.open")
                        && !has_perm(inv, &format!("menucraft.menu.{}", target_alias.to_ascii_lowercase()))
                    {
                        let _ = inv.reply(&Text::legacy(&plugin.state.i18n.raw("errors.no_perm_open")));
                        return Ok(0);
                    }
                    let st = Arc::clone(&plugin.state);
                    let alias = target_alias.clone();
                    let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                        if let Err(e) = open_menu_for_player(&st, pctx, uuid, &alias, Vec::new()) {
                            let err_s = e.to_string();
                            let _ = Player::new(uuid).send(Text::legacy(
                                &st.i18n.get("errors.open_failed", &[("err", &err_s)]),
                            ));
                        }
                        Ok(())
                    });
                    return Ok(1);
                }
                let _ = inv.reply(&Text::legacy(&plugin.state.i18n.raw("errors.only_player_gui")));
                Ok(0)
            })
            .then(
                Command::<MenuCraft, Concurrent>::argument("args", ArgType::GreedyString)
                    .executes(move |plugin, _ctx, inv| {
                        if let Sender::Player(uuid) = inv.sender() {
                            if !has_perm(inv, "menucraft.open")
                                && !has_perm(inv, &format!("menucraft.menu.{}", target_alias_args.to_ascii_lowercase()))
                            {
                                let _ = inv.reply(&Text::legacy(&plugin.state.i18n.raw("errors.no_perm_open")));
                                return Ok(0);
                            }
                            let args: Vec<String> = inv
                                .string("args")
                                .unwrap_or("")
                                .split_whitespace()
                                .map(str::to_owned)
                                .collect();
                            let st = Arc::clone(&plugin.state);
                            let alias = target_alias_args.clone();
                            let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                                if let Err(e) =
                                    open_menu_for_player(&st, pctx, uuid, &alias, args)
                                {
                                    let err_s = e.to_string();
                                    let _ = Player::new(uuid).send(Text::legacy(
                                        &st.i18n.get("errors.open_failed", &[("err", &err_s)]),
                                    ));
                                }
                                Ok(())
                            });
                            return Ok(1);
                        }
                        Ok(0)
                    }),
            );
        if let Err(e) = load.command(cmd) {
            soulshale_plugin::warn!(
                "menucraft skipped open_command '/{cmd_name}': {e}"
            );
        }
    }

    Ok(())
}

fn suggest_dm(state: &Arc<MenuState>, remaining: &str) -> Vec<String> {
    let subs = ["open", "list", "reload", "execute", "meta", "dump", "help"];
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
        "open" | "reload" => state
            .registry
            .read()
            .menu_order
            .iter()
            .filter(|m| m.to_ascii_lowercase().starts_with(&tail))
            .cloned()
            .collect(),
        "meta" => ["set", "add", "subtract", "remove", "show"]
            .iter()
            .filter(|s| s.starts_with(&tail))
            .map(|s| (*s).to_owned())
            .collect(),
        _ => Vec::new(),
    }
}

fn has_perm(inv: &Invocation<'_>, node: &str) -> bool {
    match inv.sender() {
        Sender::Player(uuid) => {
            raw::commands::has_permission(uuid, node).unwrap_or(false)
                || raw::commands::has_permission(uuid, "menucraft.admin").unwrap_or(false)
        }
        _ => true,
    }
}

fn dispatch_dm(
    state: &Arc<MenuState>,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    raw_args: &str,
) -> String {
    let parts: Vec<&str> = raw_args.split_whitespace().collect();
    let sub = parts.first().copied().unwrap_or("help").to_ascii_lowercase();

    match sub.as_str() {
        "help" => state.i18n.raw("help.text"),
        "list" => {
            if !has_perm(inv, "menucraft.list") {
                return state.i18n.get("errors.no_perm", &[("perm", "menucraft.list")]);
            }
            let reg = state.registry.read();
            let count_s = reg.menu_order.len().to_string();
            let dir_s = reg.config_dir.display().to_string();
            let mut out = state
                .i18n
                .get("cmd.list_header", &[("count", &count_s), ("dir", &dir_s)]);
            for id in &reg.menu_order {
                if let Some(m) = reg.get(id) {
                    let size_s = m.size.to_string();
                    let items_s = m.items.len().to_string();
                    let cmds_s = m.open_commands_aliases.join(", ");
                    out.push_str(&state.i18n.get(
                        "cmd.list_entry",
                        &[
                            ("id", &m.id),
                            ("size", &size_s),
                            ("items", &items_s),
                            ("cmds", &cmds_s),
                        ],
                    ));
                }
            }
            if !reg.warnings.is_empty() {
                let w_s = reg.warnings.len().to_string();
                out.push_str(&state.i18n.get("cmd.list_warnings", &[("count", &w_s)]));
            }
            out
        }
        "reload" => {
            if !has_perm(inv, "menucraft.reload") {
                return state.i18n.get("errors.no_perm", &[("perm", "menucraft.reload")]);
            }
            state.i18n.reload();
            if let Some(target) = parts.get(1) {
                match state.registry.write().reload_single(target) {
                    Ok(id) => state.i18n.get("cmd.reload_single_ok", &[("id", &id)]),
                    Err(e) => {
                        let err_s = e.to_string();
                        state.i18n.get("errors.reload_failed", &[("err", &err_s)])
                    }
                }
            } else {
                let dir = MenuRegistry::resolve_config_dir(&state.data_dir);
                match MenuRegistry::load_from_dir(&dir) {
                    Ok(reg) => {
                        let count = reg.menu_order.len().to_string();
                        let warns = reg.warnings.len().to_string();
                        state.cancel_all_update_tasks();
                        *state.registry.write() = reg;
                        state
                            .i18n
                            .get("cmd.reload_all_ok", &[("count", &count), ("warnings", &warns)])
                    }
                    Err(e) => {
                        let err_s = e.to_string();
                        state.i18n.get("errors.reload_failed", &[("err", &err_s)])
                    }
                }
            }
        }
        "open" => {
            let Some(menu_name) = parts.get(1) else {
                return state.i18n.raw("cmd.open_usage");
            };
            let (target_uuid, arg_start) = if let Some(candidate) = parts.get(2)
                && let Ok(p) = Player::find(candidate)
            {
                if matches!(inv.sender(), Sender::Player(_))
                    && !has_perm(inv, "menucraft.open.others")
                {
                    return state
                        .i18n
                        .get("errors.no_perm", &[("perm", "menucraft.open.others")]);
                }
                (Some(p.uuid()), 3usize)
            } else if let Sender::Player(uuid) = inv.sender() {
                (Some(uuid), 2usize)
            } else {
                (None, 2usize)
            };

            let Some(player) = target_uuid else {
                return state.i18n.raw("errors.console_open_usage");
            };
            if matches!(inv.sender(), Sender::Player(u) if u.to_u128() == player.to_u128())
                && !has_perm(inv, "menucraft.open")
                && !has_perm(inv, &format!("menucraft.menu.{}", menu_name.to_ascii_lowercase()))
            {
                return state.i18n.raw("errors.no_perm_open");
            }

            let menu_args: Vec<String> = parts
                .get(arg_start..)
                .unwrap_or(&[])
                .iter()
                .map(|s| (*s).to_owned())
                .collect();
            let st = Arc::clone(state);
            let menu_owned = (*menu_name).to_owned();
            let _ = scheduler::run_on(Owner::of_entity(player), 0, move |pctx| {
                match open_menu_for_player(&st, pctx, player, &menu_owned, menu_args) {
                    Ok(true) => {}
                    Ok(false) => {
                        let _ = Player::new(player).send(Text::legacy(
                            &st.i18n.get("errors.open_menu_could_not", &[("menu", &menu_owned)]),
                        ));
                    }
                    Err(e) => {
                        let err_s = e.to_string();
                        let _ = Player::new(player).send(Text::legacy(
                            &st.i18n.get(
                                "errors.open_menu_failed",
                                &[("menu", &menu_owned), ("err", &err_s)],
                            ),
                        ));
                    }
                }
                Ok(())
            });
            String::new()
        }
        "execute" => {
            if !has_perm(inv, "menucraft.execute") {
                return state.i18n.get("errors.no_perm", &[("perm", "menucraft.execute")]);
            }
            if parts.len() < 3 {
                return state.i18n.raw("cmd.execute_usage");
            }
            let Ok(target) = Player::find(parts[1]) else {
                return state
                    .i18n
                    .get("errors.player_not_online", &[("player", parts[1])]);
            };
            let action_str = parts[2..].join(" ");
            let st = Arc::clone(state);
            let target_uuid = target.uuid();
            let _ = scheduler::run_on(Owner::of_entity(target_uuid), 0, move |pctx| {
                execute_action_list(&st, pctx, target_uuid, &[action_str], &[], &[]);
                Ok(())
            });
            state.i18n.get("cmd.execute_ok", &[("player", parts[1])])
        }
        "meta" => {
            if !has_perm(inv, "menucraft.meta") {
                return state.i18n.get("errors.no_perm", &[("perm", "menucraft.meta")]);
            }
            handle_meta_cmd(state, &parts[1..])
        }
        "dump" => {
            if !has_perm(inv, "menucraft.dump") {
                return state.i18n.get("errors.no_perm", &[("perm", "menucraft.dump")]);
            }
            let reg = state.registry.read();
            let total_items: usize = reg.menus.values().map(|m| m.items.len()).sum();
            let open_cmds = reg.registerable_open_commands();
            let dir_s = reg.config_dir.display().to_string();
            let menus_s = reg.menu_order.len().to_string();
            let items_s = total_items.to_string();
            let cmd_count_s = open_cmds.len().to_string();
            let cmds_s = open_cmds.join(", ");
            let sessions_s = state.sessions.len().to_string();
            let warns_s = reg.warnings.len().to_string();
            state.i18n.get(
                "cmd.dump",
                &[
                    ("dir", &dir_s),
                    ("menus", &menus_s),
                    ("items", &items_s),
                    ("cmd_count", &cmd_count_s),
                    ("cmds", &cmds_s),
                    ("sessions", &sessions_s),
                    ("warnings", &warns_s),
                ],
            )
        }
        _ => state.i18n.raw("help.text"),
    }
}

fn handle_meta_cmd(state: &Arc<MenuState>, args: &[&str]) -> String {
    let Some(player_name) = args.first() else {
        return state.i18n.raw("cmd.meta_usage");
    };
    let Ok(player) = Player::find(player_name) else {
        return state
            .i18n
            .get("errors.player_not_online", &[("player", player_name)]);
    };
    let uuid = player.uuid();
    let op = args.get(1).copied().unwrap_or("show").to_ascii_lowercase();
    match op.as_str() {
        "show" | "list" => {
            let entries = state.meta.read().list(uuid);
            if entries.is_empty() {
                return state
                    .i18n
                    .get("cmd.meta_empty", &[("player", player_name)]);
            }
            let mut out = state
                .i18n
                .get("cmd.meta_header", &[("player", player_name)]);
            for (k, v) in entries {
                out.push_str(&format!("\n&8- &f{k}&7 = &a{}", v.display_string()));
            }
            out
        }
        "remove" | "delete" => {
            let Some(key) = args.get(2) else {
                return state.i18n.raw("cmd.meta_remove_usage");
            };
            let removed = state.meta.write().remove(uuid, key);
            state.save_meta();
            if removed.is_some() {
                state
                    .i18n
                    .get("cmd.meta_removed", &[("key", key), ("player", player_name)])
            } else {
                state
                    .i18n
                    .get("cmd.meta_not_set", &[("key", key), ("player", player_name)])
            }
        }
        "set" => {
            let (Some(key), Some(mtype)) = (args.get(2), args.get(3)) else {
                return state.i18n.raw("cmd.meta_set_usage");
            };
            let val = args.get(4..).unwrap_or(&[]).join(" ");
            match MetaValue::parse(mtype, &val) {
                Ok(mv) => {
                    state.meta.write().set(uuid, key, mv.clone());
                    state.save_meta();
                    let disp = mv.display_string();
                    state.i18n.get(
                        "cmd.meta_set_ok",
                        &[("key", key), ("value", &disp), ("player", player_name)],
                    )
                }
                Err(e) => state.i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "add" | "subtract" | "sub" => {
            let (Some(key), Some(mtype), Some(raw_num)) = (args.get(2), args.get(3), args.get(4))
            else {
                return state.i18n.raw("cmd.meta_add_usage");
            };
            let Ok(num) = raw_num.parse::<f64>() else {
                return state
                    .i18n
                    .get("errors.invalid_number", &[("value", raw_num)]);
            };
            let delta = if op == "add" { num } else { -num };
            match state.meta.write().add(uuid, key, mtype, delta) {
                Ok(next) => {
                    state.save_meta();
                    let disp = next.display_string();
                    state.i18n.get(
                        "cmd.meta_updated",
                        &[("key", key), ("value", &disp), ("player", player_name)],
                    )
                }
                Err(e) => state.i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        _ => state.i18n.raw("errors.unknown_meta_op"),
    }
}
