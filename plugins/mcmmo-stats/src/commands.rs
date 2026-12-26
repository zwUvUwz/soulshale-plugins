//! Command suite and permission matrix for `mcmmo-stats`:
//! `/mcmmostats` (`/mstats`, `/rpgstats`):
//! - (no args): open Stats Allocation GUI
//! - `add <stat> <amount>`
//! - `reset [player]`
//! - `give <player> <points>`
//! - `info [player]`
//! - `claim`
//! - `reload`
//! - `status`
//! - `version`

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, Player, Sender};

use crate::McMmoStats;
use crate::engine::AllocateResult;
use crate::gui::open_main_gui;
use crate::storage::parse_uuid;
use crate::text::{apply_player_attributes, to_text};

/// Permission: base user access (`/mcmmostats`, GUI, `add`, `claim`, `info`).
pub const PERM_USER: &str = "mcmmostats.user";
/// Permission: reset own stats.
pub const PERM_RESET: &str = "mcmmostats.reset";
/// Permission: bypass reset cost.
pub const PERM_BYPASS_RESETCOST: &str = "mcmmostats.bypass.resetcost";
/// Permission: admin commands (`give`, `reset <player>`, `info <player>`, `reload`, `status`).
pub const PERM_ADMIN: &str = "mcmmostats.admin";

type Cmd = Command<McMmoStats, Concurrent>;

/// Registers all `mcmmostats.*` permissions.
pub fn register_permissions(load: &mut Load<McMmoStats, Concurrent>) -> Result<()> {
    load.permission(PERM_USER, PermissionDefault::True)?;
    load.permission(PERM_RESET, PermissionDefault::True)?;
    load.permission(PERM_BYPASS_RESETCOST, PermissionDefault::Op)?;
    load.permission(PERM_ADMIN, PermissionDefault::Op)?;
    Ok(())
}

/// Registers `/mcmmostats`, `/mstats`, and `/rpgstats`.
pub fn register_commands(load: &mut Load<McMmoStats, Concurrent>) -> Result<()> {
    for name in ["mcmmostats", "mstats", "rpgstats"] {
        let tree = Cmd::literal(name)
            .executes(cmd_mcmmostats)
            .then(
                Cmd::argument("args", ArgType::GreedyString)
                    .suggests(|_plugin, _ctx, req| Ok(suggest_args(req.remaining())))
                    .executes(cmd_mcmmostats),
            );
        if let Err(err) = load.command(tree) {
            soulshale_plugin::warn!("mcmmo-stats: command '/{name}' skipped: {err}");
        }
    }
    Ok(())
}

/// Tab-completion suggestions for `/mcmmostats`.
#[must_use]
pub fn suggest_args(remaining: &str) -> Vec<String> {
    let parts: Vec<&str> = remaining.split_whitespace().collect();
    if parts.len() <= 1 {
        let prefix = parts.first().copied().unwrap_or("").to_ascii_lowercase();
        let subs = [
            "add", "reset", "give", "info", "claim", "reload", "status", "version",
        ];
        return subs
            .iter()
            .filter(|s| s.starts_with(&prefix))
            .map(|s| (*s).to_owned())
            .collect();
    }
    if parts[0].eq_ignore_ascii_case("add") && parts.len() == 2 {
        let prefix = parts[1].to_ascii_lowercase();
        return crate::config::ALL_STATS
            .iter()
            .map(|s| s.to_ascii_lowercase())
            .filter(|s| s.starts_with(&prefix))
            .collect();
    }
    Vec::new()
}

fn reply(inv: &Invocation<'_>, msg: &str) {
    let _ = inv.reply(&to_text(msg));
}

fn has_admin(inv: &Invocation<'_>) -> bool {
    match inv.sender() {
        Sender::Player(uuid) => Player::new(uuid).has_permission(PERM_ADMIN).unwrap_or(false),
        _ => true,
    }
}

fn resolve_target_player(plugin: &McMmoStats, name: &str) -> Option<(Uuid, String)> {
    if let Ok(p) = Player::find(name) {
        let resolved_name = p.name().unwrap_or_else(|_| name.to_owned());
        return Some((p.uuid(), resolved_name));
    }
    if let Ok(Some(uuid_str)) = plugin.state.engine.store().find_uuid_by_name(name)
        && let Some(uuid) = parse_uuid(&uuid_str)
    {
        return Some((uuid, name.to_owned()));
    }
    None
}

fn cmd_mcmmostats(plugin: &McMmoStats, ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let raw_args = inv.string("args").unwrap_or_default();
    let tokens: Vec<&str> = raw_args.split_whitespace().collect();

    if tokens.is_empty() {
        if let Sender::Player(uuid) = inv.sender() {
            let state = std::sync::Arc::clone(&plugin.state);
            let _ = soulshale_plugin::scheduler::run_on(
                soulshale_plugin::Owner::of_entity(uuid),
                0,
                move |pctx| {
                    let _ = open_main_gui(pctx, &state, uuid);
                    Ok(())
                },
            );
            return Ok(1);
        }
        reply(
            inv,
            "<yellow>Usage: /mcmmostats <add|reset|give|info|claim|reload|status|version>",
        );
        return Ok(1);
    }

    let sub = tokens[0].to_ascii_lowercase();
    match sub.as_str() {
        "add" => {
            let Sender::Player(uuid) = inv.sender() else {
                reply(inv, "<red>Only players can allocate stat points.");
                return Ok(0);
            };
            if tokens.len() < 3 {
                reply(inv, "<yellow>Usage: /mcmmostats add <stat> <amount>");
                return Ok(0);
            }
            let stat_name = tokens[1];
            let Ok(amount) = tokens[2].parse::<i32>() else {
                reply(inv, "<red>Invalid amount.");
                return Ok(0);
            };
            let player_name = Player::new(uuid).name().ok();
            match plugin
                .state
                .engine
                .allocate(uuid, player_name.as_deref(), stat_name, amount)
            {
                Ok(AllocateResult::Ok {
                    stat_id,
                    allocated,
                    new_stat_points,
                    available_remaining,
                }) => {
                    apply_player_attributes(ctx, &plugin.state.engine, uuid);
                    reply(
                        inv,
                        &format!(
                            "<green>+{allocated} <aqua>{stat_id}</aqua> <gray>(Tổng: <yellow>{new_stat_points}</yellow>, Còn lại: <gold>{available_remaining}</gold>)"
                        ),
                    );
                    Ok(1)
                }
                Ok(AllocateResult::NotEnoughPoints) => {
                    reply(inv, "<red>Bạn không còn điểm tiềm năng khả dụng!");
                    Ok(0)
                }
                Ok(AllocateResult::CapReached { stat_id, cap }) => {
                    reply(
                        inv,
                        &format!("<red>Chỉ số <yellow>{stat_id}</yellow> đã đạt giới hạn ({cap})!"),
                    );
                    Ok(0)
                }
                Ok(AllocateResult::UnknownStat) => {
                    reply(inv, &format!("<red>Không tìm thấy chỉ số '{stat_name}'."));
                    Ok(0)
                }
                Ok(AllocateResult::InvalidAmount) => {
                    reply(inv, "<red>Số điểm phải lớn hơn 0.");
                    Ok(0)
                }
                Err(e) => {
                    reply(inv, &format!("<red>Lỗi: {e}"));
                    Ok(0)
                }
            }
        }
        "reset" => {
            if tokens.len() >= 2 {
                if !has_admin(inv) {
                    reply(inv, "<red>Bạn không có quyền tẩy điểm của người chơi khác.");
                    return Ok(0);
                }
                let Some((target_uuid, target_name)) = resolve_target_player(plugin, tokens[1])
                else {
                    reply(inv, &format!("<red>Không tìm thấy người chơi '{}'.", tokens[1]));
                    return Ok(0);
                };
                match plugin
                    .state
                    .engine
                    .reset_stats(target_uuid, Some(&target_name))
                {
                    Ok(refunded) => {
                        apply_player_attributes(ctx, &plugin.state.engine, target_uuid);
                        reply(
                            inv,
                            &format!(
                                "<green>Đã tẩy điểm cho <yellow>{target_name}</yellow> (hoàn lại {refunded} điểm)."
                            ),
                        );
                        Ok(1)
                    }
                    Err(e) => {
                        reply(inv, &format!("<red>Lỗi: {e}"));
                        Ok(0)
                    }
                }
            } else {
                let Sender::Player(uuid) = inv.sender() else {
                    reply(inv, "<yellow>Usage: /mcmmostats reset <player>");
                    return Ok(0);
                };
                let player_name = Player::new(uuid).name().ok();
                match plugin
                    .state
                    .engine
                    .reset_stats(uuid, player_name.as_deref())
                {
                    Ok(refunded) => {
                        apply_player_attributes(ctx, &plugin.state.engine, uuid);
                        reply(
                            inv,
                            &format!(
                                "<green>Đã tẩy toàn bộ chỉ số và hoàn lại <yellow>{refunded}</yellow> điểm!"
                            ),
                        );
                        Ok(1)
                    }
                    Err(e) => {
                        reply(inv, &format!("<red>Lỗi: {e}"));
                        Ok(0)
                    }
                }
            }
        }
        "give" => {
            if !has_admin(inv) {
                reply(inv, "<red>Bạn không có quyền sử dụng lệnh này.");
                return Ok(0);
            }
            if tokens.len() < 3 {
                reply(inv, "<yellow>Usage: /mcmmostats give <player> <points>");
                return Ok(0);
            }
            let Ok(points) = tokens[2].parse::<i32>() else {
                reply(inv, "<red>Số điểm không hợp lệ.");
                return Ok(0);
            };
            let Some((target_uuid, target_name)) = resolve_target_player(plugin, tokens[1]) else {
                reply(inv, &format!("<red>Không tìm thấy người chơi '{}'.", tokens[1]));
                return Ok(0);
            };
            match plugin
                .state
                .engine
                .give_points(target_uuid, Some(&target_name), points)
            {
                Ok(rec) => {
                    reply(
                        inv,
                        &format!(
                            "<green>Đã cộng <yellow>+{points}</yellow> điểm cho <aqua>{target_name}</aqua> (Khả dụng: {}).",
                            rec.available_points
                        ),
                    );
                    Ok(1)
                }
                Err(e) => {
                    reply(inv, &format!("<red>Lỗi: {e}"));
                    Ok(0)
                }
            }
        }
        "info" => {
            let target = if tokens.len() >= 2 {
                if !has_admin(inv) {
                    reply(inv, "<red>Bạn không có quyền xem thông tin người chơi khác.");
                    return Ok(0);
                }
                resolve_target_player(plugin, tokens[1])
            } else if let Sender::Player(uuid) = inv.sender() {
                let name = Player::new(uuid).name().unwrap_or_else(|_| "Player".to_owned());
                Some((uuid, name))
            } else {
                reply(inv, "<yellow>Usage: /mcmmostats info <player>");
                return Ok(0);
            };
            let Some((uuid, name)) = target else {
                reply(inv, "<red>Không tìm thấy người chơi.");
                return Ok(0);
            };
            let rec = plugin.state.engine.get_or_create_player(uuid, Some(&name));
            let power = plugin.state.engine.power_level(uuid);
            reply(
                inv,
                &format!(
                    "<gold><bold>McMmoStats - {name}</bold></gold>\n<gray>▪ Khả dụng: <yellow>{}</yellow> | Đã dùng: <green>{}</green> | Tổng: <gold>{}</gold> | Power: <light_purple>{power}</light_purple>",
                    rec.available_points,
                    rec.used_points(),
                    rec.total_earned_points
                ),
            );
            for bd in plugin.state.engine.all_breakdowns(uuid) {
                reply(
                    inv,
                    &format!(
                        "<dark_gray>  - <aqua>{}</aqua>: <yellow>{}/{}</yellow> (bonus: {:.2}, auto: {:.2}, total: {:.2})",
                        bd.stat_id, bd.allocated_points, bd.max_cap, bd.allocated_bonus, bd.auto_bonus, bd.total_bonus
                    ),
                );
            }
            Ok(1)
        }
        "claim" => {
            let Sender::Player(uuid) = inv.sender() else {
                reply(inv, "<red>Only players can claim milestones.");
                return Ok(0);
            };
            let name = Player::new(uuid).name().ok();
            match plugin
                .state
                .engine
                .claim_milestones(uuid, name.as_deref())
            {
                Ok(claimed) if claimed.is_empty() => {
                    reply(inv, "<gray>Không có cột mốc kỹ năng mới nào để nhận.");
                    Ok(1)
                }
                Ok(claimed) => {
                    let total: i32 = claimed.iter().map(|c| c.points).sum();
                    reply(
                        inv,
                        &format!(
                            "<green>Đã nhận <yellow>{}</yellow> cột mốc (+<gold>{total}</gold> điểm tiềm năng)!",
                            claimed.len()
                        ),
                    );
                    Ok(1)
                }
                Err(e) => {
                    reply(inv, &format!("<red>Lỗi: {e}"));
                    Ok(0)
                }
            }
        }
        "reload" => {
            if !has_admin(inv) {
                reply(inv, "<red>Bạn không có quyền reload plugin.");
                return Ok(0);
            }
            let b = plugin.state.engine.reload();
            reply(
                inv,
                &format!(
                    "<green>Đã tải lại cấu hình McMmoStats ({} stats, {} skills, {} milestones, {} warnings).",
                    b.stats.len(),
                    b.hybrid.passive_scaling.len(),
                    b.hybrid.milestone_rewards.len(),
                    b.warnings.len(),
                ),
            );
            Ok(1)
        }
        "status" => {
            let b = plugin.state.engine.bundle();
            let store = plugin.state.engine.store();
            let players = store.count_players().unwrap_or(0);
            let stats_rows = store.count_stats().unwrap_or(0);
            let ms_rows = store.count_milestones().unwrap_or(0);
            let rpg_ok = plugin.state.engine.skills().is_available();
            reply(
                inv,
                &format!(
                    "<gold><bold>McMmoStats Status</bold></gold>\n<gray>▪ dir: <white>{}\n<gray>▪ db: <white>{} ({players} players, {stats_rows} stats, {ms_rows} milestones)\n<gray>▪ rpgskills.v1: <white>{rpg_ok}\n<gray>▪ open GUIs: <white>{}",
                    b.config_dir.display(),
                    b.db_path.display(),
                    plugin.state.menus.len(),
                ),
            );
            Ok(1)
        }
        "version" => {
            reply(
                inv,
                &format!(
                    "<gold>McMmoStats</gold> <gray>v{} (native Rust Soulshale plugin)",
                    env!("CARGO_PKG_VERSION")
                ),
            );
            Ok(1)
        }
        _ => {
            reply(
                inv,
                "<yellow>Usage: /mcmmostats [add|reset|give|info|claim|reload|status|version]",
            );
            Ok(0)
        }
    }
}
