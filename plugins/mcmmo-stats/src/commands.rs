//! Command suite and permission matrix for `mcmmo-stats`:
//! `/mcmmostats` (`/mstats`, `/rpgstats`, `/tokatats`):
//! - (no args): open Stats Allocation GUI
//! - `add <stat> <amount>`
//! - `reset [player]`
//! - `give <player> <points>`
//! - `take <player> <points>`
//! - `set <player> <points>`
//! - `sync <player>`
//! - `syncall`
//! - `info [player]` / `view [player]`
//! - `claim`
//! - `reload`
//! - `status`
//! - `version`
//! - `help`
//!
//! (Note: `/stats` is owned by `statboard` in Soulshale to avoid root command collision.)

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, Player, Sender};

use crate::McMmoStats;
use crate::engine::AllocateResult;
use crate::gui::{open_main_gui, open_view_gui};
use crate::storage::parse_uuid;
use crate::text::{schedule_apply_player_attributes, to_text};

/// Permission: base user access (`/mcmmostats`, GUI, `add`, `claim`, `info`).
pub const PERM_USER: &str = "mcmmostats.user";
/// Permission: reset own stats.
pub const PERM_RESET: &str = "mcmmostats.reset";
/// Permission: bypass reset cost.
pub const PERM_BYPASS_RESETCOST: &str = "mcmmostats.bypass.resetcost";
/// Permission: free reset matching Java `tokastats.reset.free`.
pub const PERM_RESET_FREE: &str = "mcmmostats.reset.free";
/// Permission: admin commands (`give`, `take`, `set`, `reset <player>`, `info <player>`, `sync`, `syncall`, `reload`, `status`).
pub const PERM_ADMIN: &str = "mcmmostats.admin";
/// Fine-grained admin permissions matching Java `plugin.yml`.
pub const PERM_ADMIN_GIVE: &str = "mcmmostats.admin.give";
/// Fine-grained admin take permission.
pub const PERM_ADMIN_TAKE: &str = "mcmmostats.admin.take";
/// Fine-grained admin set permission.
pub const PERM_ADMIN_SET: &str = "mcmmostats.admin.set";
/// Fine-grained admin reset permission.
pub const PERM_ADMIN_RESET: &str = "mcmmostats.admin.reset";
/// Fine-grained admin reload permission.
pub const PERM_ADMIN_RELOAD: &str = "mcmmostats.admin.reload";
/// Fine-grained admin view/info stats permission.
pub const PERM_ADMIN_STATS: &str = "mcmmostats.admin.stats";
/// Fine-grained admin sync permission.
pub const PERM_ADMIN_SYNC: &str = "mcmmostats.admin.sync";
/// Fine-grained admin syncall permission.
pub const PERM_ADMIN_SYNCALL: &str = "mcmmostats.admin.syncall";

type Cmd = Command<McMmoStats, Concurrent>;

/// Registers all `mcmmostats.*` permissions.
pub fn register_permissions(load: &mut Load<McMmoStats, Concurrent>) -> Result<()> {
    load.permission(PERM_USER, PermissionDefault::True)?;
    load.permission(PERM_RESET, PermissionDefault::True)?;
    load.permission(PERM_BYPASS_RESETCOST, PermissionDefault::Op)?;
    load.permission(PERM_RESET_FREE, PermissionDefault::False)?;
    load.permission(PERM_ADMIN, PermissionDefault::Op)?;
    for p in [
        PERM_ADMIN_GIVE,
        PERM_ADMIN_TAKE,
        PERM_ADMIN_SET,
        PERM_ADMIN_RESET,
        PERM_ADMIN_RELOAD,
        PERM_ADMIN_STATS,
        PERM_ADMIN_SYNC,
        PERM_ADMIN_SYNCALL,
    ] {
        load.permission(p, PermissionDefault::Op)?;
    }
    Ok(())
}

/// Registers `/mcmmostats`, `/mstats`, `/rpgstats`, and `/tokatats`.
pub fn register_commands(load: &mut Load<McMmoStats, Concurrent>) -> Result<()> {
    for name in ["mcmmostats", "mstats", "rpgstats", "tokatats"] {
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
            "add", "reset", "give", "take", "set", "sync", "syncall", "info", "view", "claim",
            "reload", "status", "version", "help",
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

fn has_admin_node(inv: &Invocation<'_>, node: &str) -> bool {
    match inv.sender() {
        Sender::Player(uuid) => {
            let p = Player::new(uuid);
            p.has_permission(PERM_ADMIN).unwrap_or(false)
                || p.has_permission(node).unwrap_or(false)
        }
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

/// Charges configured reset cost fail-closed (returns `Ok(())` if free/bypassed/paid,
/// or `Err(user_message)` if permission missing, insufficient funds, or economy unavailable).
pub fn charge_reset_cost(engine: &crate::engine::StatsEngine, player_uuid: Uuid) -> std::result::Result<(), String> {
    let bundle = engine.bundle();
    let eco = &bundle.main.economy;
    if eco.reset_cost <= 0.0 || !eco.reset_cost.is_finite() || eco.provider == "FREE" {
        return Ok(());
    }
    let p = Player::new(player_uuid);
    if (!eco.bypass_permission.is_empty() && p.has_permission(&eco.bypass_permission).unwrap_or(false))
        || p.has_permission(PERM_BYPASS_RESETCOST).unwrap_or(false)
        || p.has_permission(PERM_RESET_FREE).unwrap_or(false)
        || p.has_permission(PERM_ADMIN).unwrap_or(false)
    {
        return Ok(());
    }
    match eco.provider.as_str() {
        "VAULT" => match soulshale_plugin::services::Economy::withdraw(player_uuid, "", eco.reset_cost) {
            Ok(out) if out.is_done() => Ok(()),
            Ok(_) => Err(format!(
                "<red>Bạn không đủ tiền để tẩy điểm (cần <yellow>{}</yellow>).",
                eco.reset_cost
            )),
            Err(_) => Err("<red>Dịch vụ kinh tế (VaultCore) hiện không khả dụng; không thể tẩy điểm.".to_owned()),
        },
        _ => Err("<red>Nhà cung cấp tiền tệ tẩy điểm hiện chưa được hỗ trợ; hãy liên hệ admin.".to_owned()),
    }
}

fn cmd_mcmmostats(plugin: &McMmoStats, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let raw_args = inv.string("args").unwrap_or_default();
    let tokens: Vec<&str> = raw_args.split_whitespace().collect();
    let bundle = plugin.state.engine.bundle();

    if tokens.is_empty() {
        if let Sender::Player(uuid) = inv.sender() {
            if !Player::new(uuid).has_permission(PERM_USER).unwrap_or(false)
                && !Player::new(uuid).has_permission(PERM_ADMIN).unwrap_or(false)
            {
                reply(inv, bundle.message("no-permission", "<red>Bạn không có quyền sử dụng lệnh này."));
                return Ok(0);
            }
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
        return send_admin_status(plugin, inv);
    }

    let sub = tokens[0].to_ascii_lowercase();
    match sub.as_str() {
        "help" => {
            reply(inv, bundle.message("admin.help-header", "<gold><bold>[ McMmoStats Admin ]</bold></gold>"));
            for (cmd, desc_key, fb) in [
                ("/mstats", "admin.help-desc.view", "Mở giao diện phân bổ điểm tiềm năng"),
                ("/mstats add <stat> <amount>", "admin.help-desc.add", "Cộng điểm tiềm năng"),
                ("/mstats claim", "admin.help-desc.claim", "Nhận điểm từ cột mốc kỹ năng"),
                ("/mstats give <player> <amount>", "admin.help-desc.give", "Cộng thêm điểm tiềm năng"),
                ("/mstats take <player> <amount>", "admin.help-desc.take", "Trừ bớt điểm tiềm năng"),
                ("/mstats set <player> <amount>", "admin.help-desc.set", "Đặt số điểm tiềm năng"),
                ("/mstats reset [player]", "admin.help-desc.reset", "Tẩy toàn bộ điểm thuộc tính"),
                ("/mstats sync <player>", "admin.help-desc.sync", "Đồng bộ điểm từ cấp độ mcMMO"),
                ("/mstats syncall", "admin.help-desc.syncall", "Đồng bộ mcMMO cho tất cả người chơi online"),
                ("/mstats view [player]", "admin.help-desc.view", "Xem thông tin chỉ số người chơi"),
                ("/mstats reload", "admin.help-desc.reload", "Tải lại các file cấu hình"),
            ] {
                let msg = bundle
                    .message("admin.help-format", "<dark_gray>▪ <#ff9f43>{command} <gray>- <white>{description}")
                    .replace("{command}", cmd)
                    .replace("{description}", bundle.message(desc_key, fb));
                reply(inv, &msg);
            }
            Ok(1)
        }
        "add" => {
            let Sender::Player(uuid) = inv.sender() else {
                reply(inv, bundle.message("only-players", "<red>Only players can allocate stat points."));
                return Ok(0);
            };
            if !Player::new(uuid).has_permission(PERM_USER).unwrap_or(false)
                && !Player::new(uuid).has_permission(PERM_ADMIN).unwrap_or(false)
            {
                reply(inv, bundle.message("no-permission", "<red>Bạn không có quyền sử dụng lệnh này."));
                return Ok(0);
            }
            if tokens.len() < 3 {
                reply(inv, "<yellow>Usage: /mcmmostats add <stat> <amount>");
                return Ok(0);
            }
            let stat_name = tokens[1];
            let Ok(amount) = tokens[2].parse::<i32>() else {
                reply(inv, bundle.message("admin.error-positive-number", "<red>Invalid amount."));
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
                    schedule_apply_player_attributes(
                        std::sync::Arc::clone(&plugin.state.engine),
                        uuid,
                    );
                    reply(
                        inv,
                        &format!(
                            "<green>+{allocated} <aqua>{stat_id}</aqua> <gray>(Tổng: <yellow>{new_stat_points}</yellow>, Còn lại: <gold>{available_remaining}</gold>)"
                        ),
                    );
                    Ok(1)
                }
                Ok(AllocateResult::NotEnoughPoints) => {
                    reply(inv, bundle.message("insufficient-points", "<red>Bạn không còn điểm tiềm năng khả dụng!"));
                    Ok(0)
                }
                Ok(AllocateResult::CapReached { stat_id, cap }) => {
                    let msg = bundle
                        .message("stat-cap-reached", "<red>Chỉ số <yellow>{stat_name}</yellow> đã đạt giới hạn ({max})!")
                        .replace("{stat_name}", &stat_id)
                        .replace("{max}", &cap.to_string());
                    reply(inv, &msg);
                    Ok(0)
                }
                Ok(AllocateResult::UnknownStat) => {
                    reply(inv, &format!("<red>Không tìm thấy chỉ số '{stat_name}'."));
                    Ok(0)
                }
                Ok(AllocateResult::InvalidAmount) => {
                    reply(inv, bundle.message("admin.error-positive-number", "<red>Số điểm phải lớn hơn 0."));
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
                if !has_admin_node(inv, PERM_ADMIN_RESET) {
                    reply(inv, bundle.message("no-permission", "<red>Bạn không có quyền tẩy điểm của người chơi khác."));
                    return Ok(0);
                }
                let Some((target_uuid, target_name)) = resolve_target_player(plugin, tokens[1])
                else {
                    let msg = bundle
                        .message("player-not-found", "<red>Không tìm thấy người chơi '{player}'.")
                        .replace("{player}", tokens[1]);
                    reply(inv, &msg);
                    return Ok(0);
                };
                match plugin
                    .state
                    .engine
                    .reset_stats(target_uuid, Some(&target_name))
                {
                    Ok(refunded) => {
                        schedule_apply_player_attributes(
                            std::sync::Arc::clone(&plugin.state.engine),
                            target_uuid,
                        );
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
                    reply(inv, bundle.message("admin.syntax-reset", "<yellow>Usage: /mcmmostats reset <player>"));
                    return Ok(0);
                };
                if !Player::new(uuid).has_permission(PERM_RESET).unwrap_or(false)
                    && !Player::new(uuid).has_permission(PERM_ADMIN).unwrap_or(false)
                {
                    reply(inv, bundle.message("no-permission", "<red>Bạn không có quyền tẩy điểm."));
                    return Ok(0);
                }
                if let Err(msg) = charge_reset_cost(&plugin.state.engine, uuid) {
                    reply(inv, &msg);
                    return Ok(0);
                }
                let player_name = Player::new(uuid).name().ok();
                match plugin
                    .state
                    .engine
                    .reset_stats(uuid, player_name.as_deref())
                {
                    Ok(refunded) => {
                        schedule_apply_player_attributes(
                            std::sync::Arc::clone(&plugin.state.engine),
                            uuid,
                        );
                        let msg = bundle
                            .message("reset-success", "<green>Đã tẩy toàn bộ chỉ số và hoàn lại <yellow>{points}</yellow> điểm!")
                            .replace("{points}", &refunded.to_string());
                        reply(inv, &msg);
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
            if !has_admin_node(inv, PERM_ADMIN_GIVE) {
                reply(inv, bundle.message("no-permission", "<red>Bạn không có quyền sử dụng lệnh này."));
                return Ok(0);
            }
            if tokens.len() < 3 {
                reply(inv, bundle.message("admin.syntax-give", "<yellow>Usage: /mcmmostats give <player> <points>"));
                return Ok(0);
            }
            let Ok(points) = tokens[2].parse::<i32>() else {
                reply(inv, bundle.message("admin.error-positive-number", "<red>Số điểm không hợp lệ."));
                return Ok(0);
            };
            let Some((target_uuid, target_name)) = resolve_target_player(plugin, tokens[1]) else {
                let msg = bundle
                    .message("player-not-found", "<red>Không tìm thấy người chơi '{player}'.")
                    .replace("{player}", tokens[1]);
                reply(inv, &msg);
                return Ok(0);
            };
            match plugin
                .state
                .engine
                .give_points(target_uuid, Some(&target_name), points)
            {
                Ok(rec) => {
                    let msg = bundle
                        .message(
                            "admin.give-success",
                            "<green>Đã cộng <yellow>+{amount}</yellow> điểm cho <aqua>{player}</aqua> (Hiện có: {total}).",
                        )
                        .replace("{amount}", &points.to_string())
                        .replace("{player}", &target_name)
                        .replace("{total}", &rec.available_points.to_string());
                    reply(inv, &msg);
                    Ok(1)
                }
                Err(e) => {
                    reply(inv, &format!("<red>Lỗi: {e}"));
                    Ok(0)
                }
            }
        }
        "take" => {
            if !has_admin_node(inv, PERM_ADMIN_TAKE) {
                reply(inv, bundle.message("no-permission", "<red>Bạn không có quyền sử dụng lệnh này."));
                return Ok(0);
            }
            if tokens.len() < 3 {
                reply(inv, bundle.message("admin.syntax-take", "<yellow>Usage: /mcmmostats take <player> <amount>"));
                return Ok(0);
            }
            let Ok(points) = tokens[2].parse::<i32>() else {
                reply(inv, bundle.message("admin.error-positive-number", "<red>Số điểm phải là số nguyên dương!"));
                return Ok(0);
            };
            let Some((target_uuid, target_name)) = resolve_target_player(plugin, tokens[1]) else {
                let msg = bundle
                    .message("player-not-found", "<red>Không tìm thấy người chơi '{player}'.")
                    .replace("{player}", tokens[1]);
                reply(inv, &msg);
                return Ok(0);
            };
            match plugin
                .state
                .engine
                .take_points(target_uuid, Some(&target_name), points)
            {
                Ok((rec, taken)) => {
                    let msg = bundle
                        .message(
                            "admin.take-success",
                            "<green>Đã trừ <yellow>-{amount}</yellow> điểm của <aqua>{player}</aqua> (Hiện có: {total}).",
                        )
                        .replace("{amount}", &taken.to_string())
                        .replace("{player}", &target_name)
                        .replace("{total}", &rec.available_points.to_string());
                    reply(inv, &msg);
                    Ok(1)
                }
                Err(e) => {
                    reply(inv, &format!("<red>Lỗi: {e}"));
                    Ok(0)
                }
            }
        }
        "set" => {
            if !has_admin_node(inv, PERM_ADMIN_SET) {
                reply(inv, bundle.message("no-permission", "<red>Bạn không có quyền sử dụng lệnh này."));
                return Ok(0);
            }
            if tokens.len() < 3 {
                reply(inv, bundle.message("admin.syntax-set", "<yellow>Usage: /mcmmostats set <player> <amount>"));
                return Ok(0);
            }
            let Ok(points) = tokens[2].parse::<i32>() else {
                reply(inv, bundle.message("admin.error-non-negative-number", "<red>Số điểm phải là số không âm!"));
                return Ok(0);
            };
            let Some((target_uuid, target_name)) = resolve_target_player(plugin, tokens[1]) else {
                let msg = bundle
                    .message("player-not-found", "<red>Không tìm thấy người chơi '{player}'.")
                    .replace("{player}", tokens[1]);
                reply(inv, &msg);
                return Ok(0);
            };
            match plugin
                .state
                .engine
                .set_points(target_uuid, Some(&target_name), points)
            {
                Ok(rec) => {
                    let msg = bundle
                        .message(
                            "admin.set-success",
                            "<green>Đã đặt điểm khả dụng của <yellow>{player}</yellow> thành <gold>{amount}</gold>.",
                        )
                        .replace("{player}", &target_name)
                        .replace("{amount}", &rec.available_points.to_string());
                    reply(inv, &msg);
                    Ok(1)
                }
                Err(e) => {
                    reply(inv, &format!("<red>Lỗi: {e}"));
                    Ok(0)
                }
            }
        }
        "sync" => {
            if !has_admin_node(inv, PERM_ADMIN_SYNC) {
                reply(inv, bundle.message("no-permission", "<red>Bạn không có quyền sử dụng lệnh này."));
                return Ok(0);
            }
            if tokens.len() < 2 {
                reply(inv, bundle.message("admin.syntax-sync", "<yellow>Usage: /mcmmostats sync <player>"));
                return Ok(0);
            }
            if !plugin.state.engine.skills().is_available() {
                reply(inv, bundle.message("admin.error-mcmmo-unavailable", "<red>Plugin mcMMO/rpgskills hiện không hoạt động!"));
                return Ok(0);
            }
            let Some((target_uuid, target_name)) = resolve_target_player(plugin, tokens[1]) else {
                let msg = bundle
                    .message("player-not-found", "<red>Không tìm thấy người chơi '{player}'.")
                    .replace("{player}", tokens[1]);
                reply(inv, &msg);
                return Ok(0);
            };
            match plugin
                .state
                .engine
                .sync_player(target_uuid, Some(&target_name))
            {
                Ok((0, _)) => {
                    let msg = bundle
                        .message("admin.sync-no-change", "<yellow>Dữ liệu mcMMO của {player} đã đồng bộ hoàn toàn.")
                        .replace("{player}", &target_name);
                    reply(inv, &msg);
                    Ok(1)
                }
                Ok((awarded, rec)) => {
                    let msg = bundle
                        .message(
                            "admin.sync-success",
                            "<green>Đã đồng bộ mcMMO cho <yellow>{player}</yellow>! (+{points} điểm, khả dụng: {available})",
                        )
                        .replace("{player}", &target_name)
                        .replace("{points}", &awarded.to_string())
                        .replace("{available}", &rec.available_points.to_string());
                    reply(inv, &msg);
                    Ok(1)
                }
                Err(e) => {
                    reply(inv, &format!("<red>Lỗi: {e}"));
                    Ok(0)
                }
            }
        }
        "syncall" => {
            if !has_admin_node(inv, PERM_ADMIN_SYNCALL) {
                reply(inv, bundle.message("no-permission", "<red>Bạn không có quyền sử dụng lệnh này."));
                return Ok(0);
            }
            if !plugin.state.engine.skills().is_available() {
                reply(inv, bundle.message("admin.error-mcmmo-unavailable", "<red>Plugin mcMMO/rpgskills hiện không hoạt động!"));
                return Ok(0);
            }
            let players = plugin.state.engine.cached_players();
            let count = players.len();
            let mut total_awarded = 0i32;
            for (uuid, name) in players {
                if let Ok((pts, _)) = plugin.state.engine.sync_player(uuid, Some(&name)) {
                    total_awarded = total_awarded.saturating_add(pts);
                }
            }
            let msg = bundle
                .message(
                    "admin.syncall-success",
                    "<green>Đã đồng bộ cho <yellow>{count}</yellow> người chơi! (+{points} điểm)",
                )
                .replace("{count}", &count.to_string())
                .replace("{points}", &total_awarded.to_string());
            reply(inv, &msg);
            Ok(1)
        }
        "info" | "view" => {
            let target = if tokens.len() >= 2 {
                if !has_admin_node(inv, PERM_ADMIN_STATS) {
                    reply(inv, bundle.message("no-permission", "<red>Bạn không có quyền xem thông tin người chơi khác."));
                    return Ok(0);
                }
                resolve_target_player(plugin, tokens[1])
            } else if let Sender::Player(uuid) = inv.sender() {
                let name = Player::new(uuid).name().unwrap_or_else(|_| "Player".to_owned());
                Some((uuid, name))
            } else {
                reply(inv, bundle.message("admin.syntax-view-console", "<yellow>Usage: /mcmmostats view <player>"));
                return Ok(0);
            };
            let Some((uuid, name)) = target else {
                reply(inv, bundle.message("player-not-found", "<red>Không tìm thấy người chơi."));
                return Ok(0);
            };
            // `/mcmmostats view <other>` opens a read-only GUI for players.
            if sub == "view"
                && let Sender::Player(viewer) = inv.sender()
            {
                let st = std::sync::Arc::clone(&plugin.state);
                let _ = soulshale_plugin::scheduler::run_on(
                    soulshale_plugin::Owner::of_entity(viewer),
                    0,
                    move |pctx| {
                        let _ = open_view_gui(pctx, &st, viewer, uuid);
                        Ok(())
                    },
                );
                return Ok(1);
            }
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
                reply(inv, bundle.message("only-players", "<red>Only players can claim milestones."));
                return Ok(0);
            };
            if !Player::new(uuid).has_permission(PERM_USER).unwrap_or(false)
                && !Player::new(uuid).has_permission(PERM_ADMIN).unwrap_or(false)
            {
                reply(inv, bundle.message("no-permission", "<red>Bạn không có quyền sử dụng lệnh này."));
                return Ok(0);
            }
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
            if !has_admin_node(inv, PERM_ADMIN_RELOAD) {
                reply(inv, bundle.message("no-permission", "<red>Bạn không có quyền reload plugin."));
                return Ok(0);
            }
            let start = std::time::Instant::now();
            let b = plugin.state.engine.reload();
            reply(
                inv,
                &format!(
                    "<green>Đã tải lại cấu hình McMmoStats ({} stats, {} skills, {} milestones, {} warnings) <gray>({}ms).",
                    b.stats.len(),
                    b.hybrid.passive_scaling.len(),
                    b.hybrid.milestone_rewards.len(),
                    b.warnings.len(),
                    start.elapsed().as_millis(),
                ),
            );
            Ok(1)
        }
        "status" => send_admin_status(plugin, inv),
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
                "<yellow>Usage: /mcmmostats [add|reset|give|take|set|sync|syncall|info|view|claim|reload|status|version|help]",
            );
            Ok(0)
        }
    }
}

fn send_admin_status(plugin: &McMmoStats, inv: &Invocation<'_>) -> Result<i32> {
    let bundle = plugin.state.engine.bundle();
    if !has_admin_node(inv, PERM_ADMIN) {
        reply(inv, bundle.message("no-permission", "<red>Bạn không có quyền xem trạng thái."));
        return Ok(0);
    }
    let store = plugin.state.engine.store();
    let players = store.count_players().unwrap_or(0);
    let stats_rows = store.count_stats().unwrap_or(0);
    let ms_rows = store.count_milestones().unwrap_or(0);
    let rpg_ok = plugin.state.engine.skills().is_available();
    reply(
        inv,
        &format!(
            "<gold><bold>McMmoStats Status</bold></gold>\n<gray>▪ dir: <white>{}\n<gray>▪ db: <white>{} ({players} players, {stats_rows} stats, {ms_rows} milestones)\n<gray>▪ rpgskills.v1: <white>{rpg_ok}\n<gray>▪ open GUIs: <white>{}",
            bundle.config_dir.display(),
            bundle.db_path.display(),
            plugin.state.menus.len(),
        ),
    );
    Ok(1)
}
