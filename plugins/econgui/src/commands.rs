//! `/econgui` (`/eg`, `/egui`, `/ecogui`) command tree, subcommands, tab completion, and permissions.

use std::sync::Arc;

use chrono::Utc;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, PermissionDefault, Player, Sender, raw};

use crate::EconGui;
use crate::economy::{
    BalanceAction, OpOutcome, apply_balance_action, collect_top_balances, resolve_target_player,
};
use crate::gui::{
    PERM_ADMIN, PERM_HISTORY, PERM_HISTORY_OTHERS, PERM_RELOAD, PERM_TOP, PERM_USE, RuntimeState,
    open_dashboard_gui, open_history_gui, open_manage_gui, open_top_gui, paginate_total,
};
use crate::text::{format_money, format_relative_time, format_signed_money, parse_amount, to_text};

/// Core permission nodes registered by `econgui`.
pub const CORE_PERMISSIONS: &[(&str, PermissionDefault)] = &[
    (PERM_USE, PermissionDefault::True),
    (PERM_TOP, PermissionDefault::True),
    (PERM_HISTORY, PermissionDefault::True),
    (PERM_HISTORY_OTHERS, PermissionDefault::Op),
    (PERM_ADMIN, PermissionDefault::Op),
    (PERM_RELOAD, PermissionDefault::Op),
];

/// Root command label and aliases.
pub const ROOT_COMMANDS: &[&str] = &["econgui", "eg", "egui", "ecogui"];

const HISTORY_TEXT_PAGE_SIZE: usize = 8;

/// Registers all `econgui` permission nodes.
pub fn register_permissions(load: &mut Load<EconGui, Concurrent>) -> Result<()> {
    for &(node, default) in CORE_PERMISSIONS {
        load.permission(node, default)?;
    }
    Ok(())
}

/// Registers metadata for all `economygui.*` permission nodes with `permcore`.
pub fn register_perm_meta() {
    use abi_support::perms::register_perm_meta as reg;
    reg(PERM_USE, "Mở giao diện quản lý tiền tệ", "Open the economy dashboard GUI", "/eg", 1);
    reg(PERM_TOP, "Xem bảng xếp hạng giàu có", "View balance leaderboard", "/eg", 1);
    reg(PERM_HISTORY, "Xem lịch sử giao dịch cá nhân", "View own transaction history", "/eg", 1);
    reg(PERM_HISTORY_OTHERS, "Xem lịch sử giao dịch người chơi khác", "View other players' transaction history", "/eg", 2);
    reg(PERM_ADMIN, "Quản trị số dư và cài đặt EconGUI", "Administer balances and EconGUI settings", "/eg", 2);
    reg(PERM_RELOAD, "Tải lại cấu hình EconGUI", "Reload EconGUI config", "/eg", 2);
}

/// Registers `/econgui`, `/eg`, `/egui`, and `/ecogui`.
pub fn register_commands(load: &mut Load<EconGui, Concurrent>) -> Result<()> {
    for &root in ROOT_COMMANDS {
        let cmd = Command::<EconGui, Concurrent>::literal(root)
            .executes(|plugin, _ctx, inv| {
                handle_bare(&plugin.state, inv);
                Ok(1)
            })
            .then(
                Command::<EconGui, Concurrent>::argument("args", ArgType::GreedyString)
                    .suggests(|plugin, _ctx, req| {
                        Ok(suggest_args(&plugin.state, req.remaining()))
                    })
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
            soulshale_plugin::warn!("econgui skipped command '/{root}': {e}");
        }
    }
    Ok(())
}

fn has_perm(inv: &Invocation<'_>, node: &str) -> bool {
    match inv.sender() {
        Sender::Player(uuid) => {
            raw::commands::has_permission(uuid, node).unwrap_or(false)
                || raw::commands::has_permission(uuid, PERM_ADMIN).unwrap_or(false)
        }
        _ => true,
    }
}

fn handle_bare(state: &Arc<RuntimeState>, inv: &Invocation<'_>) {
    match inv.sender() {
        Sender::Player(uuid) => {
            if !has_perm(inv, PERM_USE) {
                let b = state.bundle();
                let _ = inv.reply(&to_text(
                    b.messages.get("error.no-permission", "You don't have permission!"),
                ));
                return;
            }
            let st = Arc::clone(state);
            if let Err(e) = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                if let Err(err) = open_dashboard_gui(&st, pctx, uuid) {
                    let _ = Player::new(uuid)
                        .send(to_text(&format!("&cFailed to open EconomyGUI: {err}")));
                }
                Ok(())
            }) {
                let _ = inv.reply(&to_text(&format!("&cFailed to open EconomyGUI: {e}")));
            }
        }
        _ => {
            let _ = inv.reply(&to_text(&format_status(state)));
        }
    }
}

fn dispatch_command(state: &Arc<RuntimeState>, inv: &Invocation<'_>, raw_args: &str) -> String {
    let tokens: Vec<&str> = raw_args.split_whitespace().collect();
    if tokens.is_empty() {
        handle_bare(state, inv);
        return String::new();
    }

    let bundle = state.bundle();
    let sub = tokens[0].to_ascii_lowercase();
    let executor_name = match inv.sender() {
        Sender::Player(u) => Player::new(u).name().unwrap_or_else(|_| "PLAYER".to_owned()),
        _ => "CONSOLE".to_owned(),
    };

    match sub.as_str() {
        "gui" | "menu" | "open" => {
            handle_bare(state, inv);
            String::new()
        }
        "top" | "baltop" => {
            if !has_perm(inv, PERM_TOP) {
                return format!(
                    "&c{}",
                    bundle.messages.get("error.no-permission", "You don't have permission!")
                );
            }
            let page = tokens
                .get(1)
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(1)
                .saturating_sub(1);
            if let Sender::Player(uuid) = inv.sender() {
                let st = Arc::clone(state);
                if let Err(e) = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                    if let Err(err) = open_top_gui(&st, pctx, uuid, page) {
                        let _ = Player::new(uuid).send(to_text(&format!(
                            "&cFailed to open top balances GUI: {err}"
                        )));
                    }
                    Ok(())
                }) {
                    return format!("&cFailed to open top balances GUI: {e}");
                }
                return String::new();
            }
            let rows = collect_top_balances(&state.storage);
            if rows.is_empty() {
                return "&7No player balances recorded yet.".to_owned();
            }
            let mut out = String::from("&6=== Top Balances ===");
            for (i, (_, name, bal)) in rows.iter().take(10).enumerate() {
                out.push_str(&format!("\n&e#{:<2} &f{name}: &a${}", i + 1, format_money(*bal)));
            }
            out
        }
        "history" | "hist" | "log" => handle_history(state, inv, &bundle, &tokens[1..]),
        "manage" => {
            let Sender::Player(viewer) = inv.sender() else {
                return format!(
                    "&c{}",
                    bundle.messages.get("error.player-only", "This command is for players only!")
                );
            };
            if !has_perm(inv, PERM_ADMIN) {
                return format!(
                    "&c{}",
                    bundle.messages.get("error.no-permission", "You don't have permission!")
                );
            }
            let Some(target_arg) = tokens.get(1) else {
                return "&cUsage: /egui manage <player>".to_owned();
            };
            let Some((target_uuid, target_name)) = resolve_target_player(&state.storage, target_arg)
            else {
                return format!(
                    "&c{}",
                    bundle.messages.get("error.player-not-found", "Player not found.")
                );
            };
            let st = Arc::clone(state);
            if let Err(e) = scheduler::run_on(Owner::of_entity(viewer), 0, move |pctx| {
                if let Err(err) = open_manage_gui(&st, pctx, viewer, target_uuid, target_name) {
                    let _ = Player::new(viewer)
                        .send(to_text(&format!("&cFailed to open manage GUI: {err}")));
                }
                Ok(())
            }) {
                return format!("&cFailed to open manage GUI: {e}");
            }
            String::new()
        }
        "give" | "add" => {
            handle_balance_cmd(state, inv, &bundle, BalanceAction::Give, &executor_name, &tokens[1..])
        }
        "take" | "remove" => {
            handle_balance_cmd(state, inv, &bundle, BalanceAction::Take, &executor_name, &tokens[1..])
        }
        "set" => {
            handle_balance_cmd(state, inv, &bundle, BalanceAction::Set, &executor_name, &tokens[1..])
        }
        "massgive" | "giveall" => {
            handle_mass_cmd(state, inv, &bundle, BalanceAction::Give, &executor_name, &tokens[1..])
        }
        "masstake" | "takeall" => {
            handle_mass_cmd(state, inv, &bundle, BalanceAction::Take, &executor_name, &tokens[1..])
        }
        "reset" => {
            handle_balance_reset(state, inv, &bundle, &executor_name, &tokens[1..])
        }
        "reload" => {
            if !has_perm(inv, PERM_RELOAD) {
                return format!(
                    "&c{}",
                    bundle.messages.get("error.no-permission", "You don't have permission!")
                );
            }
            match state.reload() {
                Ok(fresh) => format!(
                    "&a{} &7(lang={}, dir={})",
                    fresh.messages.get("action.config-reloaded", "Configuration reloaded."),
                    fresh.config.language,
                    fresh.config_dir.display()
                ),
                Err(e) => format!("&cReload failed: {e}"),
            }
        }
        "status" => format_status(state),
        "version" | "ver" => format!(
            "&6EconomyGUI &7(native Rust) v&f{} &7| API &f1.3 &7| Service: &fecongui.v1",
            env!("CARGO_PKG_VERSION")
        ),
        _ => "&eUsage: /egui [top|history [player] [page]|manage <player>|give|take|set|reset|massgive|masstake|reload|status|version]".to_owned(),
    }
}

fn handle_history(
    state: &Arc<RuntimeState>,
    inv: &Invocation<'_>,
    bundle: &crate::config::LoadedBundle,
    args: &[&str],
) -> String {
    if !has_perm(inv, PERM_HISTORY) {
        return format!(
            "&c{}",
            bundle.messages.get("error.no-permission", "You don't have permission!")
        );
    }

    let (target_opt, page_1based) = match args {
        [] => (None, 1usize),
        [one] => {
            if let Ok(p) = one.parse::<usize>() {
                (None, p.max(1))
            } else {
                (Some(*one), 1usize)
            }
        }
        [target, page_str, ..] => (Some(*target), page_str.parse::<usize>().unwrap_or(1).max(1)),
    };

    let (target_uuid, target_name) = if let Some(target_arg) = target_opt {
        let is_self = match inv.sender() {
            Sender::Player(u) => Player::new(u)
                .name()
                .is_ok_and(|n| n.eq_ignore_ascii_case(target_arg)),
            _ => false,
        };
        if !is_self && !has_perm(inv, PERM_HISTORY_OTHERS) {
            return format!(
                "&c{}",
                bundle.messages.get("error.no-permission", "You don't have permission!")
            );
        }
        match resolve_target_player(&state.storage, target_arg) {
            Some(pair) => pair,
            None => {
                return format!(
                    "&c{}",
                    bundle.messages.get("error.player-not-found", "Player not found.")
                );
            }
        }
    } else if let Sender::Player(viewer) = inv.sender() {
        let name = Player::new(viewer).name().unwrap_or_else(|_| "Player".to_owned());
        (viewer, name)
    } else {
        return "&cUsage: /egui history <player> [page]".to_owned();
    };

    let page0 = page_1based.saturating_sub(1);
    if let Sender::Player(viewer) = inv.sender() {
        let st = Arc::clone(state);
        if let Err(e) = scheduler::run_on(Owner::of_entity(viewer), 0, move |pctx| {
            if let Err(err) =
                open_history_gui(&st, pctx, viewer, target_uuid, target_name, page0)
            {
                let _ = Player::new(viewer)
                    .send(to_text(&format!("&cFailed to open history GUI: {err}")));
            }
            Ok(())
        }) {
            return format!("&cFailed to open history GUI: {e}");
        }
        return String::new();
    }

    // Console text output
    let target_std = crate::economy::to_std_uuid(target_uuid);
    let total = state.storage.count_history_for(target_std).unwrap_or(0);
    if total == 0 {
        return bundle
            .messages
            .get("messages.history_empty", "&cThis player has no transaction history.")
            .to_owned();
    }
    let (clamped, total_pages, offset) = paginate_total(total, page0, HISTORY_TEXT_PAGE_SIZE);
    let records = state
        .storage
        .fetch_history_for(target_std, HISTORY_TEXT_PAGE_SIZE, offset)
        .unwrap_or_default();
    let now_ms = Utc::now().timestamp_millis();
    let mut out = format!(
        "&b=== History: {target_name} ({}/{}) ===",
        clamped + 1,
        total_pages
    );
    for rec in records {
        let color = if rec.amount >= 0.0 { "&a" } else { "&c" };
        let desc = rec.description.as_deref().unwrap_or("-");
        let exec = rec.executor.as_deref().unwrap_or("SYSTEM");
        out.push_str(&format!(
            "\n&7#{} {color}{} &7| &f{desc} &7by &e{exec} &8({})",
            rec.id,
            format_signed_money(rec.amount),
            format_relative_time(rec.timestamp, now_ms)
        ));
    }
    out
}

fn handle_balance_cmd(
    state: &Arc<RuntimeState>,
    inv: &Invocation<'_>,
    bundle: &crate::config::LoadedBundle,
    action: BalanceAction,
    executor: &str,
    args: &[&str],
) -> String {
    if !has_perm(inv, PERM_ADMIN) {
        return format!(
            "&c{}",
            bundle.messages.get("error.no-permission", "You don't have permission!")
        );
    }
    if args.len() < 2 {
        return format!(
            "&cUsage: /egui {} <player> <amount> [description]",
            action.label().to_ascii_lowercase()
        );
    }
    let Some((target_uuid, target_name)) = resolve_target_player(&state.storage, args[0]) else {
        return format!(
            "&c{}",
            bundle.messages.get("error.player-not-found", "Player not found.")
        );
    };
    let Some(amount) = parse_amount(args[1]) else {
        return format!(
            "&c{}",
            bundle
                .messages
                .get("error.invalid-amount-format", "Invalid amount format.")
        );
    };
    let desc = if args.len() > 2 {
        Some(args[2..].join(" "))
    } else {
        None
    };

    match apply_balance_action(
        bundle,
        &state.storage,
        target_uuid,
        action,
        amount,
        executor,
        desc.as_deref(),
    ) {
        OpOutcome::Ok { new_balance, .. } => format!(
            "&a{} &f${} &afor &e{target_name}&a. New balance: &f${}",
            action.label(),
            format_money(amount),
            format_money(new_balance)
        ),
        OpOutcome::InvalidAmount(msg) => format!("&c{msg}"),
        OpOutcome::ExceedsMax(max) => format!(
            "&c{}",
            bundle.messages.format(
                "error.exceeds-max-amount",
                "Amount exceeds the server limit of $%max_amount%.",
                &[("%max_amount%", &format_money(max))],
            )
        ),
        OpOutcome::InsufficientFunds => format!(
            "&c{}",
            bundle.messages.format(
                "error.insufficient-funds",
                "Insufficient funds for %player%.",
                &[("%player%", &target_name)],
            )
        ),
        OpOutcome::Failed(err) => format!("&cAction failed: {err}"),
    }
}

fn handle_mass_cmd(
    state: &Arc<RuntimeState>,
    inv: &Invocation<'_>,
    bundle: &crate::config::LoadedBundle,
    action: BalanceAction,
    executor: &str,
    args: &[&str],
) -> String {
    if !has_perm(inv, PERM_ADMIN) {
        return format!(
            "&c{}",
            bundle.messages.get("error.no-permission", "You don't have permission!")
        );
    }
    if !bundle.config.features.mass_operations {
        return "&cMass operations are disabled in config.yml.".to_owned();
    }
    let Some(raw_amt) = args.first() else {
        return format!(
            "&cUsage: /egui mass{} <amount> [description]",
            action.label().to_ascii_lowercase()
        );
    };
    let Some(amount) = parse_amount(raw_amt) else {
        return format!(
            "&c{}",
            bundle
                .messages
                .get("error.invalid-amount-format", "Invalid amount format.")
        );
    };
    let desc = if args.len() > 1 {
        Some(args[1..].join(" "))
    } else {
        None
    };
    let Ok(online) = Player::online() else {
        return "&cFailed to query online players.".to_owned();
    };
    if online.is_empty() {
        return "&7No online players to update.".to_owned();
    }
    let mut ok_count = 0usize;
    let mut fail_count = 0usize;
    for p in online {
        match apply_balance_action(
            bundle,
            &state.storage,
            p.uuid(),
            action,
            amount,
            executor,
            desc.as_deref(),
        ) {
            OpOutcome::Ok { .. } => ok_count += 1,
            _ => fail_count += 1,
        }
    }
    format!(
        "&aMass {} &f${} &aapplied to &e{ok_count}&a online player(s) (&c{fail_count}&a failed).",
        action.label(),
        format_money(amount)
    )
}

fn handle_balance_reset(
    state: &Arc<RuntimeState>,
    inv: &Invocation<'_>,
    bundle: &crate::config::LoadedBundle,
    executor: &str,
    args: &[&str],
) -> String {
    if !has_perm(inv, PERM_ADMIN) {
        return format!(
            "&c{}",
            bundle.messages.get("error.no-permission", "You don't have permission!")
        );
    }
    let Some(target_arg) = args.first() else {
        return "&cUsage: /egui reset <player>".to_owned();
    };
    let Some((target_uuid, target_name)) = resolve_target_player(&state.storage, target_arg) else {
        return format!(
            "&c{}",
            bundle.messages.get("error.player-not-found", "Player not found.")
        );
    };
    match apply_balance_action(
        bundle,
        &state.storage,
        target_uuid,
        BalanceAction::Set,
        0.0,
        executor,
        Some("balance reset"),
    ) {
        OpOutcome::Ok { .. } => format!("&aReset balance of &e{target_name}&a to &f$0.00&a."),
        OpOutcome::Failed(err) => format!("&cReset failed: {err}"),
        _ => "&cFailed to reset balance.".to_owned(),
    }
}

fn format_status(state: &Arc<RuntimeState>) -> String {
    let b = state.bundle();
    format!(
        "&6EconomyGUI Status &7| lang=&f{} &7| db=&f{} &7| tx=&f{} &7| open_guis=&f{} &7| max_amount=&f{}",
        b.config.language,
        b.db_path.display(),
        state.storage.transaction_count(),
        state.sessions.len(),
        if b.config.features.max_amount > 0.0 {
            format_money(b.config.features.max_amount)
        } else {
            "unlimited".to_owned()
        }
    )
}

fn suggest_args(state: &Arc<RuntimeState>, remaining: &str) -> Vec<String> {
    let subcommands = [
        "top", "history", "manage", "give", "take", "set", "reset", "massgive", "masstake",
        "reload", "status", "version",
    ];
    let parts: Vec<&str> = remaining.split_whitespace().collect();
    if parts.is_empty() || (parts.len() == 1 && !remaining.ends_with(' ')) {
        let prefix = parts.first().copied().unwrap_or("").to_ascii_lowercase();
        return subcommands
            .iter()
            .filter(|s| s.starts_with(&prefix))
            .map(|s| (*s).to_owned())
            .collect();
    }
    if parts.len() == 1 || (parts.len() == 2 && !remaining.ends_with(' ')) {
        let sub = parts[0].to_ascii_lowercase();
        if matches!(sub.as_str(), "history" | "manage" | "give" | "take" | "set") {
            let prefix = parts.get(1).copied().unwrap_or("").to_ascii_lowercase();
            let mut names = Vec::new();
            if let Ok(online) = Player::online() {
                for p in online {
                    if let Ok(name) = p.name()
                        && name.to_ascii_lowercase().starts_with(&prefix)
                    {
                        names.push(name);
                    }
                }
            }
            return names;
        }
    }
    let _ = state;
    Vec::new()
}
