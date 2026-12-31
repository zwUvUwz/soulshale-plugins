//! Command tree (`/playtime`, `/pt`, `/playertime`, `/onlinetime`, `/timeplayed`, `/ot`)
//! and permission registration for `playtime`.

use std::sync::Arc;

use abi_support::ffi::uuid_to_bytes;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, PermissionDefault, Player, Sender, Uuid};
use uuid::Uuid as StdUuid;

use crate::PlayTime;
use crate::config::RewardType;
use crate::gui::{RuntimeState, TopMode, open_rewards_main_gui, open_top_gui};
use crate::text::{format_duration, format_join_date, to_text, today_iso};

/// Core permissions registered by `playtime`.
pub const CORE_PERMISSIONS: &[(&str, PermissionDefault)] = &[
    ("playtime.use", PermissionDefault::True),
    ("playtime.viewother", PermissionDefault::Op),
    ("playtime.top", PermissionDefault::True),
    ("playtime.toprange", PermissionDefault::Op),
    ("playtime.rewards", PermissionDefault::True),
    ("playtime.streaks", PermissionDefault::True),
    ("playtime.resetplaytime", PermissionDefault::Op),
    ("playtime.clearrewards", PermissionDefault::Op),
    ("playtime.update", PermissionDefault::Op),
    ("playtime.top.exclude", PermissionDefault::False),
    ("playtime.admin", PermissionDefault::Op),
    ("playtime.reload", PermissionDefault::Op),
];

/// Command literals registered by `playtime`.
/// Note: `/playtime` may conflict with `adminsuite`'s `/playtime`; `load.command` handles that gracefully.
pub const ROOT_COMMANDS: &[&str] = &[
    "playtime",
    "pt",
    "playertime",
    "onlinetime",
    "timeplayed",
    "ot",
];

/// Registers all core and dynamic reward permissions.
pub fn register_permissions(
    load: &mut Load<PlayTime, Concurrent>,
    bundle: &crate::config::LoadedBundle,
) -> Result<()> {
    for &(node, default) in CORE_PERMISSIONS {
        load.permission(node, default)?;
    }
    for node in bundle.all_reward_permissions() {
        if CORE_PERMISSIONS
            .iter()
            .any(|(core, _)| core.eq_ignore_ascii_case(&node))
        {
            continue;
        }
        let _ = load.permission(&node, PermissionDefault::Op);
    }
    Ok(())
}

/// Registers `/pt`, `/playertime`, `/onlinetime`, `/timeplayed`, `/ot`, and `/playtime` (if free).
pub fn register_commands(load: &mut Load<PlayTime, Concurrent>) -> Result<()> {
    for &root in ROOT_COMMANDS {
        let cmd = Command::<PlayTime, Concurrent>::literal(root)
            .executes(|plugin, _ctx, inv| {
                handle_self(&plugin.state, inv);
                Ok(1)
            })
            .then(
                Command::<PlayTime, Concurrent>::argument("args", ArgType::GreedyString)
                    .suggests(|plugin, _ctx, req| {
                        Ok(suggest_args(&plugin.state, req.remaining()))
                    })
                    .executes(|plugin, _ctx, inv| {
                        let raw_args = inv.string("args").unwrap_or("");
                        dispatch_command(&plugin.state, inv, raw_args);
                        Ok(1)
                    }),
            );
        if let Err(e) = load.command(cmd) {
            soulshale_plugin::warn!("playtime skipped command '/{root}': {e}");
        }
    }
    Ok(())
}

fn has_perm(inv: &Invocation<'_>, node: &str) -> bool {
    match inv.sender() {
        Sender::Console | Sender::CommandBlock(_, _) => true,
        Sender::Player(u) => Player::new(u).has_permission(node).unwrap_or(false)
            || Player::new(u)
                .has_permission("playtime.admin")
                .unwrap_or(false),
        _ => false,
    }
}

fn handle_self(state: &Arc<RuntimeState>, inv: &Invocation<'_>) {
    let bundle = state.bundle();
    if !has_perm(inv, "playtime.use") {
        let _ = inv.reply(&to_text(&bundle.messages.render(&bundle.messages.no_permission, &[])));
        return;
    }
    let Sender::Player(abi_uuid) = inv.sender() else {
        let _ = inv.reply(&to_text(&bundle.messages.render(&bundle.messages.player_only, &[])));
        return;
    };
    let std_uuid = StdUuid::from_bytes(uuid_to_bytes(abi_uuid));
    let Some(snap) = state.storage.snapshot(std_uuid) else {
        let _ = inv.reply(&to_text(
            &bundle
                .messages
                .render(&bundle.messages.playtime_not_found.join("\n"), &[("%target%", "you")]),
        ));
        return;
    };
    let settings = &bundle.config.settings;
    let total_str = format_duration(snap.total_seconds, settings);
    let active_str = format_duration(snap.active_seconds(), settings);
    let afk_str = format_duration(snap.afk_seconds, settings);
    let joins_str = snap.joins.to_string();
    let date_str = format_join_date(snap.first_join_ms, &settings.join_date_format);

    for line in &bundle.messages.playtime_self {
        let rendered = bundle.messages.render(
            line,
            &[
                ("%playtime%", &total_str),
                ("%active-playtime%", &active_str),
                ("%afk-time%", &afk_str),
                ("%joins%", &joins_str),
                ("%date-joined%", &date_str),
            ],
        );
        let _ = inv.reply(&to_text(&rendered));
    }
}

fn dispatch_command(state: &Arc<RuntimeState>, inv: &Invocation<'_>, raw_args: &str) {
    let parts: Vec<&str> = raw_args.split_whitespace().collect();
    let Some(&sub) = parts.first() else {
        handle_self(state, inv);
        return;
    };

    match sub.to_ascii_lowercase().as_str() {
        "top" => handle_top(state, inv, TopMode::Overall, parts.get(1).copied()),
        "topday" => handle_topday(state, inv, &parts[1..]),
        "topmonth" => handle_topmonth(state, inv, &parts[1..]),
        "rewards" => handle_rewards(state, inv),
        "streaks" => handle_streaks(state, inv),
        "clearrewards" => handle_clear_rewards(state, inv, &parts[1..]),
        "resetplaytime" => handle_reset_playtime(state, inv, &parts[1..]),
        "reload" => handle_reload(state, inv),
        "status" => handle_status(state, inv),
        "help" => handle_help(state, inv),
        other => handle_other_player(state, inv, other),
    }
}

fn handle_other_player(state: &Arc<RuntimeState>, inv: &Invocation<'_>, target_name: &str) {
    let bundle = state.bundle();
    if !has_perm(inv, "playtime.viewother") {
        let _ = inv.reply(&to_text(&bundle.messages.render(&bundle.messages.no_permission, &[])));
        return;
    }
    let Some(target_uuid) = state.storage.find_uuid_by_name(target_name) else {
        for line in &bundle.messages.playtime_not_found {
            let rendered = bundle.messages.render(line, &[("%target%", target_name)]);
            let _ = inv.reply(&to_text(&rendered));
        }
        return;
    };
    let Some(snap) = state.storage.snapshot(target_uuid) else {
        for line in &bundle.messages.playtime_not_found {
            let rendered = bundle.messages.render(line, &[("%target%", target_name)]);
            let _ = inv.reply(&to_text(&rendered));
        }
        return;
    };
    let settings = &bundle.config.settings;
    let total_str = format_duration(snap.total_seconds, settings);
    let joins_str = snap.joins.to_string();
    let date_str = format_join_date(snap.first_join_ms, &settings.join_date_format);

    for line in &bundle.messages.playtime_other {
        let rendered = bundle.messages.render(
            line,
            &[
                ("%player%", &snap.name),
                ("%playtime%", &total_str),
                ("%joins%", &joins_str),
                ("%date-joined%", &date_str),
            ],
        );
        let _ = inv.reply(&to_text(&rendered));
    }
}

fn handle_top(
    state: &Arc<RuntimeState>,
    inv: &Invocation<'_>,
    mode: TopMode,
    amount_arg: Option<&str>,
) {
    let bundle = state.bundle();
    let required_perm = match mode {
        TopMode::Overall => "playtime.top",
        TopMode::Day(_) | TopMode::Month(_) => "playtime.toprange",
    };
    if !has_perm(inv, required_perm) {
        let _ = inv.reply(&to_text(&bundle.messages.render(&bundle.messages.no_permission, &[])));
        return;
    }
    let default_limit = bundle.config.guis.top.display_count;
    let limit = amount_arg
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(default_limit)
        .clamp(1, 45);

    if let Sender::Player(viewer) = inv.sender() {
        let _ = inv.reply(&to_text(&bundle.messages.render(&bundle.messages.top_header, &[])));
        let st = Arc::clone(state);
        if let Err(e) = scheduler::run_on(Owner::of_entity(viewer), 0, move |pctx| {
            if let Err(err) = open_top_gui(&st, pctx, viewer, mode, limit) {
                let _ = Player::new(viewer)
                    .send(to_text(&format!("&cFailed to open top menu: {err}")));
            }
            Ok(())
        }) {
            let _ = inv.reply(&to_text(&format!("&cFailed to open top menu: {e}")));
        }
        return;
    }

    // Console text output
    let entries = match &mode {
        TopMode::Overall => state.storage.top_overall(limit),
        TopMode::Day(d) => state.storage.top_day(d, limit),
        TopMode::Month(m) => state.storage.top_month(m, limit),
    };
    if entries.is_empty() {
        let _ = inv.reply(&to_text(&format!("{}No playtime data found.", bundle.messages.prefix)));
        return;
    }
    for (idx, e) in entries.iter().enumerate() {
        let line = format!(
            "{}&b#{} &f{} &7- &e{}",
            bundle.messages.prefix,
            idx + 1,
            e.name,
            format_duration(e.seconds, &bundle.config.settings)
        );
        let _ = inv.reply(&to_text(&line));
    }
}

fn handle_topday(state: &Arc<RuntimeState>, inv: &Invocation<'_>, args: &[&str]) {
    let date = args
        .first()
        .map_or_else(today_iso, |s| (*s).to_owned());
    handle_top(state, inv, TopMode::Day(date), args.get(1).copied());
}

fn handle_topmonth(state: &Arc<RuntimeState>, inv: &Invocation<'_>, args: &[&str]) {
    let month = args
        .first()
        .map_or_else(
            || today_iso().chars().take(7).collect(),
            |s| (*s).to_owned(),
        );
    handle_top(state, inv, TopMode::Month(month), args.get(1).copied());
}

fn handle_rewards(state: &Arc<RuntimeState>, inv: &Invocation<'_>) {
    let bundle = state.bundle();
    if !has_perm(inv, "playtime.rewards") {
        let _ = inv.reply(&to_text(&bundle.messages.render(&bundle.messages.no_permission, &[])));
        return;
    }
    if !bundle.config.settings.rewards.enabled {
        let _ = inv.reply(&to_text(
            &bundle.messages.render(&bundle.messages.rewards_disabled, &[]),
        ));
        return;
    }
    let Sender::Player(viewer) = inv.sender() else {
        let _ = inv.reply(&to_text(&bundle.messages.render(&bundle.messages.player_only, &[])));
        return;
    };
    let st = Arc::clone(state);
    if let Err(e) = scheduler::run_on(Owner::of_entity(viewer), 0, move |pctx| {
        if let Err(err) = open_rewards_main_gui(&st, pctx, viewer) {
            let _ = Player::new(viewer)
                .send(to_text(&format!("&cFailed to open rewards menu: {err}")));
        }
        Ok(())
    }) {
        let _ = inv.reply(&to_text(&format!("&cFailed to open rewards menu: {e}")));
    }
}

fn handle_streaks(state: &Arc<RuntimeState>, inv: &Invocation<'_>) {
    let bundle = state.bundle();
    if !has_perm(inv, "playtime.streaks") {
        let _ = inv.reply(&to_text(&bundle.messages.render(&bundle.messages.no_permission, &[])));
        return;
    }
    let Sender::Player(viewer) = inv.sender() else {
        let _ = inv.reply(&to_text(&bundle.messages.render(&bundle.messages.player_only, &[])));
        return;
    };
    let std_uuid = StdUuid::from_bytes(uuid_to_bytes(viewer));
    let Some(cat) = bundle.rewards.get(&RewardType::Streaks) else {
        return;
    };
    let _ = inv.reply(&to_text(&format!(
        "{}&fYour Streak Progress:",
        bundle.messages.prefix
    )));
    for r in &cat.rewards {
        let prog = state.storage.streak_progress(std_uuid, &r.id);
        let line = format!(
            "{}&b{}&7: &a{}/{} days &7({}m/day)",
            bundle.messages.prefix, r.id, prog.days_played, r.streak_days, r.streak_duration_minutes
        );
        let _ = inv.reply(&to_text(&line));
    }
}

fn handle_clear_rewards(state: &Arc<RuntimeState>, inv: &Invocation<'_>, args: &[&str]) {
    let bundle = state.bundle();
    if !has_perm(inv, "playtime.clearrewards") {
        let _ = inv.reply(&to_text(&bundle.messages.render(&bundle.messages.no_permission, &[])));
        return;
    }
    let Some(&target_name) = args.first() else {
        for line in &bundle.messages.clear_rewards_breakdown {
            let _ = inv.reply(&to_text(&bundle.messages.render(line, &[])));
        }
        return;
    };
    let Some(target_uuid) = state.storage.find_uuid_by_name(target_name) else {
        let _ = inv.reply(&to_text(
            &bundle.messages.render(&bundle.messages.invalid_player, &[]),
        ));
        return;
    };
    let admin_uuid = match inv.sender() {
        Sender::Player(u) => StdUuid::from_bytes(uuid_to_bytes(u)),
        _ => StdUuid::nil(),
    };

    let Some(&arg2) = args.get(1) else {
        if !state.storage.stage_clear_confirm(admin_uuid, target_uuid) {
            let msg = bundle.messages.render(
                &bundle.messages.player_already_in_confirm_list,
                &[("%player%", target_name)],
            );
            let _ = inv.reply(&to_text(&msg));
            return;
        }
        let msg = bundle
            .messages
            .render(&bundle.messages.confirm_chat_message, &[("%player%", target_name)]);
        let _ = inv.reply(&to_text(&msg));
        return;
    };

    if arg2.eq_ignore_ascii_case("confirm") {
        if !state.storage.consume_clear_confirm(admin_uuid, target_uuid) {
            let msg = bundle.messages.render(
                &bundle.messages.player_not_on_confirm_list,
                &[("%player%", target_name)],
            );
            let _ = inv.reply(&to_text(&msg));
            return;
        }
        state.storage.clear_rewards(target_uuid, None);
        let msg = bundle
            .messages
            .render(&bundle.messages.cleared_players_rewards, &[("%player%", target_name)]);
        let _ = inv.reply(&to_text(&msg));
        notify_target_cleared(&bundle, target_uuid);
        return;
    }

    let Some(rt) = RewardType::parse(arg2) else {
        let _ = inv.reply(&to_text(
            &bundle.messages.render(&bundle.messages.invalid_reward_type, &[]),
        ));
        return;
    };
    if rt == RewardType::Constant {
        let _ = inv.reply(&to_text(
            &bundle
                .messages
                .render(&bundle.messages.constant_rewards_cant_be_cleared, &[]),
        ));
        return;
    }
    state.storage.clear_rewards(target_uuid, Some(rt));
    let template = match rt {
        RewardType::Daily => &bundle.messages.daily_rewards_were_cleared,
        RewardType::Streaks => &bundle.messages.streaks_were_cleared,
        RewardType::Session => &bundle.messages.session_rewards_were_cleared,
        RewardType::Unique => &bundle.messages.unique_rewards_were_cleared,
        RewardType::Constant => &bundle.messages.constant_rewards_cant_be_cleared,
    };
    let msg = bundle.messages.render(template, &[("%player%", target_name)]);
    let _ = inv.reply(&to_text(&msg));
}

fn notify_target_cleared(bundle: &crate::config::LoadedBundle, target: StdUuid) {
    if !bundle.config.settings.tell_target_rewards_cleared {
        return;
    }
    let abi_uuid = Uuid::from_u128(target.as_u128());
    let msg = bundle
        .messages
        .render(&bundle.messages.rewards_were_cleared, &[]);
    let _ = Player::new(abi_uuid).send(to_text(&msg));
}

fn handle_reset_playtime(state: &Arc<RuntimeState>, inv: &Invocation<'_>, args: &[&str]) {
    let bundle = state.bundle();
    if !has_perm(inv, "playtime.resetplaytime") {
        let _ = inv.reply(&to_text(&bundle.messages.render(&bundle.messages.no_permission, &[])));
        return;
    }
    let Some(&target_name) = args.first() else {
        let _ = inv.reply(&to_text(
            &bundle.messages.render(&bundle.messages.resetplaytime_usage, &[]),
        ));
        return;
    };
    let Some(target_uuid) = state.storage.find_uuid_by_name(target_name) else {
        let _ = inv.reply(&to_text(
            &bundle.messages.render(&bundle.messages.invalid_player, &[]),
        ));
        return;
    };
    state.storage.reset_playtime(target_uuid);
    let _ = inv.reply(&to_text(
        &bundle
            .messages
            .render(&bundle.messages.resetplaytime_success, &[("%player%", target_name)]),
    ));
    let abi_uuid = Uuid::from_u128(target_uuid.as_u128());
    let _ = Player::new(abi_uuid).send(to_text(
        &bundle.messages.render(&bundle.messages.resetplaytime_target, &[]),
    ));
}

fn handle_reload(state: &Arc<RuntimeState>, inv: &Invocation<'_>) {
    let bundle = state.bundle();
    if !has_perm(inv, "playtime.reload") {
        let _ = inv.reply(&to_text(&bundle.messages.render(&bundle.messages.no_permission, &[])));
        return;
    }
    match state.reload() {
        Ok(()) => {
            let b = state.bundle();
            let _ = inv.reply(&to_text(&b.messages.render(&b.messages.reloaded, &[])));
        }
        Err(e) => {
            let _ = inv.reply(&to_text(&format!("&cFailed to reload PlayTime: {e}")));
        }
    }
}

fn handle_status(state: &Arc<RuntimeState>, inv: &Invocation<'_>) {
    let b = state.bundle();
    if !has_perm(inv, "playtime.admin") {
        let _ = inv.reply(&to_text(&b.messages.render(&b.messages.no_permission, &[])));
        return;
    }
    let total_rewards: usize = b.rewards.values().map(|c| c.rewards.len()).sum();
    let msg = format!(
        "{}&fPlayTime v{} &7| Players: &b{} &7| Daily Buckets: &b{} &7| Rewards: &a{} &7| Exclusions: &e{}",
        b.messages.prefix,
        env!("CARGO_PKG_VERSION"),
        state.storage.player_count(),
        state.storage.daily_date_count(),
        total_rewards,
        state.storage.exclusion_count(),
    );
    let _ = inv.reply(&to_text(&msg));
}

fn handle_help(state: &Arc<RuntimeState>, inv: &Invocation<'_>) {
    let b = state.bundle();
    for line in &b.messages.help {
        let _ = inv.reply(&to_text(&b.messages.render(line, &[])));
    }
}

fn suggest_args(state: &Arc<RuntimeState>, remaining: &str) -> Vec<String> {
    let parts: Vec<&str> = remaining.split_whitespace().collect();
    if parts.len() <= 1 {
        let prefix = parts.first().copied().unwrap_or("").to_ascii_lowercase();
        let subs = [
            "top",
            "topday",
            "topmonth",
            "rewards",
            "streaks",
            "clearrewards",
            "resetplaytime",
            "help",
            "reload",
            "status",
        ];
        return subs
            .iter()
            .filter(|s| s.starts_with(&prefix))
            .map(|s| (*s).to_owned())
            .collect();
    }
    if parts.len() == 3 && parts[0].eq_ignore_ascii_case("clearrewards") {
        let prefix = parts[2].to_ascii_lowercase();
        let opts = ["confirm", "unique", "daily", "session", "constant", "streaks"];
        return opts
            .iter()
            .filter(|s| s.starts_with(&prefix))
            .map(|s| (*s).to_owned())
            .collect();
    }
    let _ = state;
    Vec::new()
}
