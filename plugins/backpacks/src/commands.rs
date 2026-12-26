//! `/bp` (`/backpack`, `/backpacks`) command tree, subcommands, and permissions.

use std::sync::Arc;

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, PermissionDefault, Player, Sender, raw};
use uuid::Uuid as StdUuid;

use crate::Backpacks;
use crate::config::LoadedBundle;
use crate::engine::{RuntimeState, open_backpack, to_std_uuid};
use crate::items::build_backpack_item;
use crate::storage::BackpackStorage;
use crate::text::to_text;

/// Static permissions registered by `backpacks`.
pub const CORE_PERMISSIONS: &[(&str, PermissionDefault)] = &[
    ("backpackplus.use", PermissionDefault::True),
    ("backpackplus.give", PermissionDefault::Op),
    ("backpackplus.open.others", PermissionDefault::Op),
    ("backpackplus.admin", PermissionDefault::Op),
    ("backpackplus.reload", PermissionDefault::Op),
    ("backpackplus.keep.backpacks", PermissionDefault::Op),
];

/// Primary and alias command labels registered by `backpacks`.
pub const ROOT_COMMANDS: &[&str] = &["bp", "backpack", "backpacks"];

/// Registers core and per-tier permission nodes.
pub fn register_permissions(
    load: &mut Load<Backpacks, Concurrent>,
    bundle: &LoadedBundle,
) -> Result<()> {
    for &(node, default) in CORE_PERMISSIONS {
        load.permission(node, default)?;
    }
    for tier in bundle.tiers.values() {
        let _ = load.permission(&tier.permission_use, PermissionDefault::True);
        let _ = load.permission(&tier.permission_craft, PermissionDefault::True);
    }
    Ok(())
}

/// Registers metadata for all `backpackplus.*` permission nodes with `permcore`.
pub fn register_perm_meta() {
    use abi_support::perms::register_perm_meta as reg;
    reg("backpackplus.use", "Sử dụng ba lô cá nhân", "Use personal backpacks", "/bp", 1);
    reg("backpackplus.give", "Cấp ba lô cho người chơi", "Give backpacks to players", "/bp", 2);
    reg("backpackplus.open.others", "Mở ba lô của người chơi khác", "Open another player's backpack", "/bp", 2);
    reg("backpackplus.admin", "Toàn quyền quản trị Backpacks", "Full Backpacks administrator access", "/bp", 2);
    reg("backpackplus.reload", "Tải lại cấu hình Backpacks", "Reload Backpacks config", "/bp", 2);
    reg("backpackplus.keep.backpacks", "Giữ lại ba lô khi chết", "Keep backpacks on death", "/bp", 2);
}

/// Registers `/bp`, `/backpack`, and `/backpacks`.
pub fn register_commands(load: &mut Load<Backpacks, Concurrent>) -> Result<()> {
    for &root in ROOT_COMMANDS {
        let cmd = Command::<Backpacks, Concurrent>::literal(root)
            .executes(|plugin, _ctx, inv| {
                let reply = format_status(&plugin.state);
                let _ = inv.reply(&to_text(&reply));
                Ok(1)
            })
            .then(
                Command::<Backpacks, Concurrent>::argument("args", ArgType::GreedyString)
                    .suggests(|plugin, _ctx, req| {
                        Ok(suggest_args(&plugin.state, req.remaining()))
                    })
                    .executes(|plugin, ctx, inv| {
                        let raw_args = inv.string("args").unwrap_or("");
                        let reply = dispatch_command(&plugin.state, ctx, inv, raw_args);
                        if !reply.is_empty() {
                            let _ = inv.reply(&to_text(&reply));
                        }
                        Ok(1)
                    }),
            );
        if let Err(e) = load.command(cmd) {
            soulshale_plugin::warn!("backpacks skipped command '/{root}': {e}");
        }
    }
    Ok(())
}

fn has_perm(inv: &Invocation<'_>, node: &str) -> bool {
    match inv.sender() {
        Sender::Player(uuid) => {
            raw::commands::has_permission(uuid, node).unwrap_or(false)
                || raw::commands::has_permission(uuid, "backpackplus.admin").unwrap_or(false)
        }
        _ => true,
    }
}

fn suggest_args(state: &Arc<RuntimeState>, remaining: &str) -> Vec<String> {
    let trimmed = remaining.trim_start();
    let subs = [
        "give", "open", "list", "tier", "info", "reload", "status", "version",
    ];
    if !trimmed.contains(' ') {
        return subs
            .iter()
            .filter(|s| s.starts_with(&trimmed.to_ascii_lowercase()))
            .map(|s| (*s).to_owned())
            .collect();
    }
    let parts: Vec<&str> = trimmed.split_whitespace().collect();
    if parts.first().is_some_and(|p| p.eq_ignore_ascii_case("tier")) {
        return state
            .bundle()
            .tiers
            .keys()
            .map(i32::to_string)
            .collect();
    }
    Vec::new()
}

fn dispatch_command(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    raw_args: &str,
) -> String {
    let parts: Vec<&str> = raw_args.split_whitespace().collect();
    let Some(sub) = parts.first().map(|s| s.to_ascii_lowercase()) else {
        return format_status(state);
    };

    match sub.as_str() {
        "give" => cmd_give(state, ctx, inv, &parts[1..]),
        "open" => cmd_open(state, inv, &parts[1..]),
        "list" => cmd_list(state, inv, &parts[1..]),
        "tier" => cmd_tier(state, &parts[1..]),
        "info" => cmd_info(state, &parts[1..]),
        "reload" => cmd_reload(state, inv),
        "status" => format_status(state),
        "version" => state
            .i18n
            .get("cmd.version", &[("version", env!("CARGO_PKG_VERSION"))]),
        _ => format_help(state),
    }
}

fn cmd_give(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &[&str],
) -> String {
    if !has_perm(inv, "backpackplus.give") {
        let fb = state.i18n.raw("errors.no_perm");
        return state.bundle().msg("command-no-permissions", &fb).to_owned();
    }
    let Some(target_name) = args.first() else {
        return state.i18n.raw("cmd.give.usage");
    };
    let bundle = state.bundle();
    let tier_id = args
        .get(1)
        .and_then(|s| s.parse::<i32>().ok())
        .or_else(|| bundle.tiers.keys().next().copied())
        .unwrap_or(1);
    let tier_str = tier_id.to_string();
    let Some(tier) = bundle.tier(tier_id) else {
        let fb = state
            .i18n
            .get("errors.invalid_tier", &[("tier", &tier_str)]);
        return bundle
            .messages
            .get("invalid-backpack-tier")
            .map_or(fb, |s| s.replace("%tier%", &tier_str));
    };

    let Some(target_player) = find_online_player(target_name) else {
        let fb = state
            .i18n
            .get("errors.player_offline", &[("player", target_name)]);
        return bundle
            .messages
            .get("player-is-offline")
            .map_or(fb, |s| s.replace("%player%", target_name));
    };
    let target_uuid = to_std_uuid(target_player.uuid());
    let target_uuid_str = target_uuid.hyphenated().to_string();
    let bp_uuid = StdUuid::new_v4().hyphenated().to_string();

    if let Err(e) = state.storage.upsert_player(target_uuid, target_name) {
        return state
            .i18n
            .get("errors.upsert_player_failed", &[("error", &e.to_string())]);
    }
    if let Err(e) = state.storage.create_backpack(&bp_uuid, tier.id, &target_uuid_str) {
        return state
            .i18n
            .get("errors.create_failed", &[("error", &e.to_string())]);
    }
    let Some(item) = build_backpack_item(
        &bundle,
        tier,
        &bp_uuid,
        &target_uuid_str,
        Some(target_name),
        &[],
    ) else {
        return state.i18n.raw("errors.construct_failed");
    };
    if let Err(e) = ctx.player(target_player.uuid()).give(&item) {
        return state
            .i18n
            .get("errors.give_failed", &[("error", &e.to_string())]);
    }
    let tid_s = tier.id.to_string();
    let fb = state
        .i18n
        .get("cmd.give.added", &[("tier", &tid_s), ("player", target_name)]);
    bundle
        .messages
        .get("backpack-added-player")
        .map_or(fb, |s| s.replace("%tier%", &tid_s).replace("%player%", target_name))
}

fn cmd_open(state: &Arc<RuntimeState>, inv: &Invocation<'_>, args: &[&str]) -> String {
    let Sender::Player(viewer) = inv.sender() else {
        return state.i18n.raw("errors.players_only");
    };
    if !has_perm(inv, "backpackplus.use") {
        let fb = state.i18n.raw("errors.no_perm");
        return state.bundle().msg("command-no-permissions", &fb).to_owned();
    }
    let bypass = has_perm(inv, "backpackplus.open.others");
    let viewer_std = to_std_uuid(viewer);
    let viewer_str = viewer_std.hyphenated().to_string();

    let target_bp_uuid = match args.first() {
        None => {
            let list = state.storage.list_by_owner(&viewer_str).unwrap_or_default();
            let Some(first) = list.first() else {
                return state.i18n.raw("cmd.open.none");
            };
            first.backpack_uuid.clone()
        }
        Some(arg) => {
            if let Ok(Some(rec)) = state.storage.get_backpack(arg) {
                if !bypass
                    && !rec.owner_uuid.is_empty()
                    && !rec.owner_uuid.eq_ignore_ascii_case(&viewer_str)
                {
                    return state.i18n.raw("errors.no_perm_open_others");
                }
                rec.backpack_uuid
            } else if bypass {
                let owner_uuid = resolve_player_uuid(state, arg);
                let Some(owner) = owner_uuid else {
                    return state
                        .i18n
                        .get("errors.unknown_id_or_player", &[("target", arg)]);
                };
                let list = state.storage.list_by_owner(&owner).unwrap_or_default();
                let Some(first) = list.first() else {
                    return state.i18n.get("cmd.open.player_none", &[("player", arg)]);
                };
                first.backpack_uuid.clone()
            } else {
                return state.i18n.get("errors.not_found", &[("id", arg)]);
            }
        }
    };

    let st = Arc::clone(state);
    if let Err(e) = scheduler::run_on(Owner::of_entity(viewer), 0, move |pctx| {
        if let Err(msg) = open_backpack(&st, pctx, viewer, &target_bp_uuid, bypass, 0) {
            let _ = Player::new(viewer).send(to_text(&msg));
        }
        Ok(())
    }) {
        return state
            .i18n
            .get("errors.open_menu_failed", &[("error", &e.to_string())]);
    }
    String::new()
}

fn cmd_list(state: &Arc<RuntimeState>, inv: &Invocation<'_>, args: &[&str]) -> String {
    let owner_filter = if let Some(name) = args.first() {
        if !has_perm(inv, "backpackplus.open.others") {
            return state.i18n.raw("errors.no_perm_list_others");
        }
        resolve_player_uuid(state, name)
    } else if let Sender::Player(uuid) = inv.sender() {
        Some(to_std_uuid(uuid).hyphenated().to_string())
    } else {
        None
    };

    let records = match owner_filter {
        Some(ref owner) => state.storage.list_by_owner(owner).unwrap_or_default(),
        None => state.storage.list_all(20).unwrap_or_default(),
    };
    if records.is_empty() {
        return state.i18n.raw("cmd.list.empty");
    }
    let count_s = records.len().to_string();
    let mut lines = vec![state.i18n.get("cmd.list.header", &[("count", &count_s)])];
    for rec in records.iter().take(15) {
        let state_tag = if rec.is_open {
            state.i18n.raw("cmd.list.state_open")
        } else {
            state.i18n.raw("cmd.list.state_closed")
        };
        let slot_count = BackpackStorage::parse_content(&rec.content_json).len().to_string();
        let tier_s = rec.tier.to_string();
        lines.push(state.i18n.get(
            "cmd.list.entry",
            &[
                ("id", &rec.backpack_uuid),
                ("tier", &tier_s),
                ("items", &slot_count),
                ("state", &state_tag),
            ],
        ));
    }
    lines.join("\n")
}

fn cmd_tier(state: &Arc<RuntimeState>, args: &[&str]) -> String {
    let bundle = state.bundle();
    let Some(id_str) = args.first() else {
        let ids: Vec<String> = bundle
            .tiers
            .values()
            .map(|t| {
                let id_s = t.id.to_string();
                let sz_s = t.size.to_string();
                state
                    .i18n
                    .get("cmd.tier.item", &[("id", &id_s), ("size", &sz_s)])
            })
            .collect();
        let joined = ids.join("<gray>, ");
        return state.i18n.get("cmd.tier.list", &[("tiers", &joined)]);
    };
    let Ok(id) = id_str.parse::<i32>() else {
        return state
            .i18n
            .get("errors.invalid_tier_number", &[("tier", id_str)]);
    };
    let id_s = id.to_string();
    let Some(tier) = bundle.tier(id) else {
        return state.i18n.get("errors.unknown_tier", &[("tier", &id_s)]);
    };
    let size_s = tier.size.to_string();
    let pages_s = tier.max_pages().to_string();
    let owner_only_s = tier.owner_only.to_string();
    state.i18n.get(
        "cmd.tier.detail",
        &[
            ("id", &id_s),
            ("name", &tier.display_name),
            ("size", &size_s),
            ("pages", &pages_s),
            ("kind", tier.kind.as_str()),
            ("owner_only", &owner_only_s),
        ],
    )
}

fn cmd_info(state: &Arc<RuntimeState>, args: &[&str]) -> String {
    if let Some(id) = args.first() {
        return match state.storage.get_backpack(id) {
            Ok(Some(rec)) => {
                let items = BackpackStorage::parse_content(&rec.content_json)
                    .len()
                    .to_string();
                let tier_s = rec.tier.to_string();
                let open_s = rec.is_open.to_string();
                state.i18n.get(
                    "cmd.info.detail",
                    &[
                        ("id", &rec.backpack_uuid),
                        ("tier", &tier_s),
                        ("owner", &rec.owner_uuid),
                        ("items", &items),
                        ("open", &open_s),
                    ],
                )
            }
            Ok(None) => state.i18n.get("errors.not_found", &[("id", id)]),
            Err(e) => state
                .i18n
                .get("errors.db_error", &[("error", &e.to_string())]),
        };
    }
    format_status(state)
}

fn cmd_reload(state: &Arc<RuntimeState>, inv: &Invocation<'_>) -> String {
    if !has_perm(inv, "backpackplus.reload") {
        return state.i18n.raw("errors.no_perm");
    }
    state.i18n.reload();
    let dir = state.bundle().config_dir.clone();
    match LoadedBundle::load_from_dir(&dir) {
        Ok(new_bundle) => {
            let tier_count = new_bundle.tiers.len().to_string();
            let fb = state.i18n.raw("cmd.reload.ok");
            let msg = new_bundle.msg("plugin-reloaded", &fb).to_owned();
            *state.bundle.write() = Arc::new(new_bundle);
            state
                .i18n
                .get("cmd.reload.suffix", &[("msg", &msg), ("tiers", &tier_count)])
        }
        Err(e) => state
            .i18n
            .get("errors.reload_failed", &[("error", &e.to_string())]),
    }
}

fn format_status(state: &Arc<RuntimeState>) -> String {
    let b = state.bundle();
    let pack = b.local_resource_pack_sha1.as_deref().unwrap_or("none");
    let tiers_s = b.tiers.len().to_string();
    let bp_s = state.storage.backpack_count().to_string();
    let pl_s = state.storage.player_count().to_string();
    state.i18n.get(
        "cmd.status",
        &[
            ("version", env!("CARGO_PKG_VERSION")),
            ("tiers", &tiers_s),
            ("backpacks", &bp_s),
            ("players", &pl_s),
            ("pack", pack),
        ],
    )
}

fn format_help(state: &Arc<RuntimeState>) -> String {
    [
        state.i18n.raw("help.header"),
        state.i18n.raw("help.give"),
        state.i18n.raw("help.open"),
        state.i18n.raw("help.list"),
        state.i18n.raw("help.tier"),
        state.i18n.raw("help.info"),
        state.i18n.raw("help.misc"),
    ]
    .join("\n")
}

fn find_online_player(name: &str) -> Option<Player> {
    Player::online().ok()?.into_iter().find(|p| {
        p.name()
            .ok()
            .is_some_and(|n| n.eq_ignore_ascii_case(name))
    })
}

fn resolve_player_uuid(state: &Arc<RuntimeState>, name_or_uuid: &str) -> Option<String> {
    if let Ok(parsed) = StdUuid::parse_str(name_or_uuid) {
        return Some(parsed.hyphenated().to_string());
    }
    if let Some(p) = find_online_player(name_or_uuid) {
        return Some(to_std_uuid(p.uuid()).hyphenated().to_string());
    }
    state
        .storage
        .find_player_by_name(name_or_uuid)
        .ok()
        .flatten()
        .map(|r| r.player_uuid)
}
