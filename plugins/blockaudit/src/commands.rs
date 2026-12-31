//! CoreProtect-compatible `/co` (`/core`, `/coreprotect`) command suite and permissions.
//!
//! Supported subcommands:
//! - `inspect` (`i`)
//! - `lookup` (`l`) `<params>` (and `l <page>` shortcut)
//! - `page` (`p`) `<n>`
//! - `near` `[radius]`
//! - `rollback` (`rb`) `<params>`
//! - `restore` (`rs`) `<params>`
//! - `purge` `t:<time> [r:<world>]`
//! - `status`
//! - `reload`
//! - `version`
//! - `help` `[topic]`
//! - `undo`
//! - `apply`
//! - `cancel`
//! - `consumer` `pause|resume`
//! - `teleport` (`tp`) `<world> <x> <y> <z>`

use std::sync::Arc;
use std::time::Duration;

use abi_support::ffi::uuid_to_bytes;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Invocation, Sender};

use crate::BlockAudit;
use crate::query::{RadiusSpec, parse_params};
use crate::rollback::{
    PendingPreview, RollbackMode, SenderKey, build_mutation_plan, count_distinct_chunks,
    send_feedback,
};
use crate::schema::COREPROTECT_SCHEMA_VERSION;
use crate::storage::{
    AuditStorage, LookupQuery, SpatialFilter, format_audit_row_line, now_epoch_secs,
};

/// Default rows per page matching CoreProtect.
pub const PAGE_SIZE: usize = 7;

/// Base `/ba` command permission.
pub const PERM_CO: &str = "blockaudit.ba";
/// `/ba inspect` permission.
pub const PERM_INSPECT: &str = "blockaudit.inspect";
/// `/ba lookup` & `/ba near` & `/ba page` permission.
pub const PERM_LOOKUP: &str = "blockaudit.lookup";
/// `/ba rollback` permission.
pub const PERM_ROLLBACK: &str = "blockaudit.rollback";
/// `/ba restore` permission.
pub const PERM_RESTORE: &str = "blockaudit.restore";
/// `/ba purge` permission.
pub const PERM_PURGE: &str = "blockaudit.purge";
/// `/ba status` & `/ba version` permission.
pub const PERM_STATUS: &str = "blockaudit.status";
/// `/ba reload` permission.
pub const PERM_RELOAD: &str = "blockaudit.reload";
/// `/ba help` permission.
pub const PERM_HELP: &str = "blockaudit.help";
/// `/ba teleport` permission.
pub const PERM_TELEPORT: &str = "blockaudit.teleport";
/// `/ba consumer` permission.
pub const PERM_CONSUMER: &str = "blockaudit.consumer";

/// All permission nodes registered by `blockaudit`.
pub const ALL_PERMISSIONS: [(&str, PermissionDefault); 11] = [
    (PERM_CO, PermissionDefault::Op),
    (PERM_INSPECT, PermissionDefault::Op),
    (PERM_LOOKUP, PermissionDefault::Op),
    (PERM_ROLLBACK, PermissionDefault::Op),
    (PERM_RESTORE, PermissionDefault::Op),
    (PERM_PURGE, PermissionDefault::Op),
    (PERM_STATUS, PermissionDefault::Op),
    (PERM_RELOAD, PermissionDefault::Op),
    (PERM_HELP, PermissionDefault::Op),
    (PERM_TELEPORT, PermissionDefault::Op),
    (PERM_CONSUMER, PermissionDefault::Op),
];

/// Cached paginated output per sender for `/co page <n>`.
#[derive(Clone, Debug)]
pub struct PaginatedOutput {
    /// Header line shown above each page.
    pub header: String,
    /// Pre-formatted lines (legacy `&` color format).
    pub lines: Vec<String>,
}

/// Registers all CoreProtect permission nodes with Soulshale.
pub fn register_permissions(
    load: &mut Load<BlockAudit, soulshale_plugin::Concurrent>,
) -> Result<()> {
    for (node, default) in ALL_PERMISSIONS {
        load.permission(node, default)?;
    }
    Ok(())
}

/// Registers metadata for all `blockaudit.*` permission nodes with `permcore`.
pub fn register_perm_meta() {
    use abi_support::perms::register_perm_meta as reg;
    reg("blockaudit.ba", "Truy cập lệnh gốc BlockAudit", "Access base BlockAudit command", "/ba", 2);
    reg("blockaudit.inspect", "Bật/tắt chế độ kiểm tra khối", "Toggle block inspection mode", "/ba inspect", 2);
    reg("blockaudit.lookup", "Tra cứu lịch sử thay đổi khối", "Look up block change history", "/ba lookup", 2);
    reg("blockaudit.rollback", "Hoàn tác thay đổi khối", "Roll back block changes", "/ba rollback", 2);
    reg("blockaudit.restore", "Khôi phục lại thay đổi đã hoàn tác", "Restore rolled-back changes", "/ba restore", 2);
    reg("blockaudit.purge", "Xóa dữ liệu lịch sử cũ", "Purge old audit log data", "/ba purge", 2);
    reg("blockaudit.status", "Xem trạng thái BlockAudit", "View BlockAudit status", "/ba status", 2);
    reg("blockaudit.reload", "Tải lại cấu hình BlockAudit", "Reload BlockAudit config", "/ba reload", 2);
    reg("blockaudit.help", "Xem hướng dẫn lệnh BlockAudit", "View BlockAudit command help", "/ba help", 2);
    reg("blockaudit.teleport", "Dịch chuyển tới tọa độ audit", "Teleport to audit coordinates", "/ba tp", 2);
    reg("blockaudit.consumer", "Tạm dừng/tiếp tục hàng đợi consumer", "Pause/resume consumer queue", "/ba consumer", 2);
    reg("blockaudit.*", "Toàn quyền BlockAudit", "All BlockAudit permissions", "/ba", 2);
}

/// Registers `/ba` and `/blockaudit` command trees with tab completion.
pub fn register_commands(load: &mut Load<BlockAudit, soulshale_plugin::Concurrent>) -> Result<()> {
    type Cmd = Command<BlockAudit, soulshale_plugin::Concurrent>;

    for root in ["ba", "blockaudit"] {
        load.command(
            Cmd::literal(root)
                .requires(PERM_CO)
                .executes(|plugin, _ctx, inv| handle_help(plugin, inv, None))
                .then(
                    Cmd::argument("args", ArgType::GreedyString)
                        .suggests(|_plugin, _ctx, req| Ok(suggest_args(req.remaining())))
                        .executes(|plugin, _ctx, inv| {
                            let raw = inv.string("args").unwrap_or("");
                            dispatch_subcommand(plugin, inv, raw)
                        }),
                ),
        )?;
    }
    Ok(())
}

fn suggest_args(remaining: &str) -> Vec<String> {
    let parts: Vec<&str> = remaining.split_whitespace().collect();
    if parts.is_empty() || (parts.len() == 1 && !remaining.ends_with(' ')) {
        let prefix = parts.first().copied().unwrap_or("").to_ascii_lowercase();
        return [
            "inspect", "i", "lookup", "l", "page", "p", "near", "rollback", "rb", "restore", "rs",
            "purge", "status", "reload", "version", "help", "undo", "apply", "cancel", "consumer",
            "teleport", "tp",
        ]
        .iter()
        .filter(|s| s.starts_with(&prefix))
        .map(|s| (*s).to_owned())
        .collect();
    }
    let sub = parts[0].to_ascii_lowercase();
    let tail = if remaining.ends_with(' ') {
        ""
    } else {
        parts.last().copied().unwrap_or("")
    }
    .to_ascii_lowercase();
    match sub.as_str() {
        "consumer" => ["pause", "resume"]
            .iter()
            .filter(|s| s.starts_with(&tail))
            .map(|s| (*s).to_owned())
            .collect(),
        "help" => ["params"]
            .iter()
            .filter(|s| s.starts_with(&tail))
            .map(|s| (*s).to_owned())
            .collect(),
        "lookup" | "l" | "rollback" | "rb" | "restore" | "rs" => [
            "u:", "t:", "r:", "a:", "i:", "e:", "#preview", "#verbose", "#silent", "#count",
        ]
        .iter()
        .filter(|s| s.starts_with(&tail))
        .map(|s| (*s).to_owned())
        .collect(),
        _ => Vec::new(),
    }
}

fn sender_key(inv: &Invocation<'_>) -> (SenderKey, Option<Uuid>) {
    match inv.sender() {
        Sender::Player(raw) => (
            SenderKey::Player(uuid::Uuid::from_bytes(uuid_to_bytes(raw))),
            Some(raw),
        ),
        _ => (SenderKey::Console, None),
    }
}

fn has_perm(inv: &Invocation<'_>, node: &str) -> bool {
    match inv.sender() {
        Sender::Player(raw) => {
            let p = Player::new(raw);
            p.has_permission(node).unwrap_or(false)
                || p.has_permission("blockaudit.*").unwrap_or(false)
        }
        _ => true,
    }
}

fn sender_location(plugin: &BlockAudit, inv: &Invocation<'_>) -> (Option<String>, Option<(i32, i32, i32)>) {
    let world = inv.world().and_then(|wh| plugin.world_name(wh));
    let pos = match inv.sender() {
        Sender::Player(_) | Sender::CommandBlock(_, _) | Sender::Entity(_) => {
            let p = inv.position();
            #[allow(clippy::cast_possible_truncation, reason = "world block coordinates fit in i32")]
            Some((p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32))
        }
        Sender::Console | _ => None,
    };
    (world, pos)
}

fn reply_legacy(inv: &Invocation<'_>, msg: &str) -> Result<()> {
    inv.reply(&Text::legacy(msg))
}

fn dispatch_subcommand(plugin: &BlockAudit, inv: &Invocation<'_>, raw_args: &str) -> Result<i32> {
    let tokens: Vec<&str> = raw_args.split_whitespace().collect();
    let Some((first, rest)) = tokens.split_first() else {
        return handle_help(plugin, inv, None);
    };

    match first.to_ascii_lowercase().as_str() {
        "inspect" | "i" => handle_inspect(plugin, inv),
        "lookup" | "l" => {
            // CoreProtect shortcut: `/co l <page_num>` paginates existing results.
            if rest.len() == 1
                && let Ok(page_num) = rest[0].parse::<usize>()
            {
                return handle_page(plugin, inv, page_num);
            }
            handle_lookup(plugin, inv, rest)
        }
        "page" | "p" => {
            let page_num = rest.first().and_then(|s| s.parse::<usize>().ok()).unwrap_or(1);
            handle_page(plugin, inv, page_num)
        }
        "near" => handle_near(plugin, inv, rest),
        "rollback" | "rb" => handle_rollback_or_restore(plugin, inv, rest, RollbackMode::Rollback),
        "restore" | "rs" => handle_rollback_or_restore(plugin, inv, rest, RollbackMode::Restore),
        "purge" => handle_purge(plugin, inv, rest),
        "status" => handle_status(plugin, inv),
        "reload" => handle_reload(plugin, inv),
        "version" => handle_version(plugin, inv),
        "help" => handle_help(plugin, inv, rest.first().copied()),
        "undo" => handle_undo(plugin, inv),
        "apply" => handle_apply(plugin, inv),
        "cancel" => handle_cancel(plugin, inv),
        "consumer" => handle_consumer(plugin, inv, rest),
        "teleport" | "tp" => handle_teleport(plugin, inv, rest),
        other => {
            reply_legacy(inv, &plugin.i18n().get("errors.cmd_not_found", &[("cmd", other)]))?;
            Ok(0)
        }
    }
}

fn handle_inspect(plugin: &BlockAudit, inv: &Invocation<'_>) -> Result<i32> {
    if !has_perm(inv, PERM_INSPECT) {
        reply_legacy(inv, &plugin.i18n().raw("errors.no_perm"))?;
        return Ok(0);
    }
    let Sender::Player(raw) = inv.sender() else {
        reply_legacy(inv, &plugin.i18n().raw("errors.only_player_inspect"))?;
        return Ok(0);
    };
    let std_id = uuid::Uuid::from_bytes(uuid_to_bytes(raw));
    let enabled = plugin.toggle_inspector(std_id);
    let rt = plugin.runtime();
    let msg = rt.lang.format_variant(
        "INSPECTOR_TOGGLED",
        "Inspector now {enabled|disabled}.",
        usize::from(!enabled),
        &[],
    );
    reply_legacy(inv, &plugin.i18n().get("cmd.inspect_toggled", &[("msg", &msg)]))?;
    Ok(1)
}

fn handle_near(plugin: &BlockAudit, inv: &Invocation<'_>, args: &[&str]) -> Result<i32> {
    let radius = args
        .first()
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(5)
        .clamp(1, 50);
    let r_token = format!("r:{radius}");
    let params = [r_token.as_str(), "t:30d"];
    handle_lookup(plugin, inv, &params)
}

fn handle_lookup(plugin: &BlockAudit, inv: &Invocation<'_>, args: &[&str]) -> Result<i32> {
    if !has_perm(inv, PERM_LOOKUP) {
        reply_legacy(inv, &plugin.i18n().raw("errors.no_perm"))?;
        return Ok(0);
    }
    if args.is_empty() {
        reply_legacy(inv, &plugin.i18n().raw("cmd.lookup_usage"))?;
        return Ok(0);
    }

    let now_sec = now_epoch_secs();
    let parsed = match parse_params(args, now_sec) {
        Ok(p) => p,
        Err(e) => {
            let err_s = e.to_string();
            reply_legacy(inv, &plugin.i18n().get("errors.generic", &[("err", &err_s)]))?;
            return Ok(0);
        }
    };

    let rt = plugin.runtime();
    let (sender_world, sender_pos) = sender_location(plugin, inv);
    let spatial = match AuditStorage::resolve_spatial(
        parsed.radius.as_ref(),
        sender_world.as_deref(),
        sender_pos,
        0,
        rt.config.max_radius,
        false,
    ) {
        Ok(s) => s,
        Err(e) => {
            let err_s = e.to_string();
            reply_legacy(inv, &plugin.i18n().get("errors.generic", &[("err", &err_s)]))?;
            return Ok(0);
        }
    };

    let (excluded_users, excluded_materials) = plugin.storage().classify_excludes(&parsed.excludes);
    let query = LookupQuery {
        users: parsed.users,
        excluded_users,
        included_materials: parsed.includes,
        excluded_materials,
        time: parsed.time,
        spatial,
        action: parsed.action,
        limit: 500,
        count_only: parsed.count_only,
    };

    let (skey, reply_player) = sender_key(inv);
    let storage = Arc::clone(plugin.storage());
    let pagination = Arc::clone(plugin.pagination());
    let i18n = Arc::clone(plugin.i18n());

    reply_legacy(inv, &i18n.raw("cmd.lookup_searching"))?;

    let _ = scheduler::run_async(move || match storage.lookup(&query) {
        Ok(res) if query.count_only => {
            let noun = if res.total_count == 1 {
                i18n.raw("cmd.noun_row")
            } else {
                i18n.raw("cmd.noun_rows")
            };
            let count_s = res.total_count.to_string();
            send_feedback(
                reply_player,
                &i18n.get("cmd.lookup_count", &[("count", &count_s), ("noun", &noun)]),
            );
        }
        Ok(res) if res.rows.is_empty() => {
            send_feedback(reply_player, &i18n.raw("cmd.no_results"));
        }
        Ok(res) => {
            let count_s = res.total_count.to_string();
            let header = i18n.get("cmd.lookup_header", &[("count", &count_s)]);
            let lines: Vec<String> = res
                .rows
                .iter()
                .map(|r| format_audit_row_line(r, now_sec, true))
                .collect();
            let total_pages = lines.len().div_ceil(PAGE_SIZE).max(1);
            send_feedback(reply_player, &header);
            for line in lines.iter().take(PAGE_SIZE) {
                send_feedback(reply_player, line);
            }
            if total_pages > 1 {
                let total_s = total_pages.to_string();
                send_feedback(
                    reply_player,
                    &i18n.get("cmd.page_footer", &[("page", "1"), ("total", &total_s)]),
                );
            }
            pagination.insert(skey, PaginatedOutput { header, lines });
        }
        Err(err) => {
            let err_s = err.to_string();
            send_feedback(
                reply_player,
                &i18n.get("errors.lookup_failed", &[("err", &err_s)]),
            );
        }
    });

    Ok(1)
}

fn handle_page(plugin: &BlockAudit, inv: &Invocation<'_>, page: usize) -> Result<i32> {
    if !has_perm(inv, PERM_LOOKUP) && !has_perm(inv, PERM_INSPECT) {
        reply_legacy(inv, &plugin.i18n().raw("errors.no_perm"))?;
        return Ok(0);
    }
    let (skey, _) = sender_key(inv);
    let Some(cached) = plugin.pagination().get(&skey).map(|r| r.clone()) else {
        reply_legacy(inv, &plugin.i18n().raw("cmd.no_results_page"))?;
        return Ok(0);
    };

    let total_pages = cached.lines.len().div_ceil(PAGE_SIZE).max(1);
    if page == 0 || page > total_pages {
        let page_s = page.to_string();
        let total_s = total_pages.to_string();
        reply_legacy(
            inv,
            &plugin.i18n().get("errors.page_out_of_range", &[("page", &page_s), ("total", &total_s)]),
        )?;
        return Ok(0);
    }

    let start = (page - 1) * PAGE_SIZE;
    reply_legacy(inv, &cached.header)?;
    for line in cached.lines.iter().skip(start).take(PAGE_SIZE) {
        reply_legacy(inv, line)?;
    }
    let page_s = page.to_string();
    let total_s = total_pages.to_string();
    reply_legacy(
        inv,
        &plugin.i18n().get("cmd.page_footer", &[("page", &page_s), ("total", &total_s)]),
    )?;
    Ok(1)
}

fn handle_rollback_or_restore(
    plugin: &BlockAudit,
    inv: &Invocation<'_>,
    args: &[&str],
    mode: RollbackMode,
) -> Result<i32> {
    let required_perm = match mode {
        RollbackMode::Rollback => PERM_ROLLBACK,
        RollbackMode::Restore => PERM_RESTORE,
    };
    if !has_perm(inv, required_perm) {
        reply_legacy(inv, &plugin.i18n().raw("errors.no_perm"))?;
        return Ok(0);
    }
    if args.is_empty() {
        let mode_s = mode.label().to_ascii_lowercase();
        reply_legacy(inv, &plugin.i18n().get("cmd.rb_usage", &[("mode", &mode_s)]))?;
        return Ok(0);
    }

    let now_sec = now_epoch_secs();
    let parsed = match parse_params(args, now_sec) {
        Ok(p) => p,
        Err(e) => {
            let err_s = e.to_string();
            reply_legacy(inv, &plugin.i18n().get("errors.generic", &[("err", &err_s)]))?;
            return Ok(0);
        }
    };

    if parsed.time.is_none() {
        let mode_s = mode.label().to_ascii_lowercase();
        reply_legacy(inv, &plugin.i18n().get("errors.specify_time", &[("mode", &mode_s)]))?;
        return Ok(0);
    }

    let rt = plugin.runtime();
    let (sender_world, sender_pos) = sender_location(plugin, inv);
    let spatial = match AuditStorage::resolve_spatial(
        parsed.radius.as_ref(),
        sender_world.as_deref(),
        sender_pos,
        rt.config.default_radius,
        rt.config.max_radius,
        true,
    ) {
        Ok(s) => s,
        Err(e) => {
            let err_s = e.to_string();
            reply_legacy(inv, &plugin.i18n().get("errors.generic", &[("err", &err_s)]))?;
            return Ok(0);
        }
    };

    let (excluded_users, excluded_materials) = plugin.storage().classify_excludes(&parsed.excludes);
    let label = if !parsed.users.is_empty() {
        parsed.users.join(", ")
    } else if let Some(SpatialFilter {
        world: Some(ref w), ..
    }) = spatial
    {
        w.clone()
    } else {
        "#global".to_owned()
    };

    let query = LookupQuery {
        users: parsed.users,
        excluded_users,
        included_materials: parsed.includes,
        excluded_materials,
        time: parsed.time,
        spatial,
        action: parsed.action,
        limit: 250_000,
        count_only: false,
    };

    let verbose = parsed.verbose || rt.config.verbose;
    let silent = parsed.silent;
    let is_preview = parsed.preview;
    let blocks_per_tick = rt.plugin_cfg.blocks_per_tick;

    let (skey, reply_player) = sender_key(inv);
    let storage = Arc::clone(plugin.storage());
    let rollback_mgr = Arc::clone(plugin.rollback());
    let i18n = Arc::clone(plugin.i18n());

    if !is_preview && rollback_mgr.is_in_progress() {
        reply_legacy(inv, &i18n.raw("errors.rollback_in_progress"))?;
        return Ok(0);
    }

    let _ = scheduler::run_async(move || {
        let entries = match storage.query_rollback_blocks(&query, mode.is_restore()) {
            Ok(e) => e,
            Err(err) => {
                let err_s = err.to_string();
                send_feedback(
                    reply_player,
                    &i18n.get("errors.query_failed", &[("err", &err_s)]),
                );
                return;
            }
        };

        if entries.is_empty() {
            send_feedback(reply_player, &i18n.raw("cmd.no_matching_blocks"));
            return;
        }

        if is_preview {
            let plan = build_mutation_plan(&entries, mode);
            let chunks = count_distinct_chunks(&plan);
            let count = plan.len();
            rollback_mgr.set_preview(
                skey,
                PendingPreview {
                    mode,
                    label: label.clone(),
                    query,
                    plan,
                    verbose,
                    silent,
                },
            );
            let count_s = count.to_string();
            let chunks_s = chunks.to_string();
            send_feedback(
                reply_player,
                &i18n.get(
                    "cmd.preview_ready",
                    &[("label", &label), ("count", &count_s), ("chunks", &chunks_s)],
                ),
            );
            send_feedback(reply_player, &i18n.raw("cmd.preview_confirm"));
            return;
        }

        if let Err(err) = rollback_mgr.dispatch_plan(
            storage,
            skey,
            reply_player,
            mode,
            label,
            entries,
            blocks_per_tick,
            verbose,
            silent,
        ) {
            let err_s = err.to_string();
            send_feedback(reply_player, &i18n.get("errors.generic", &[("err", &err_s)]));
        }
    });

    Ok(1)
}

fn handle_apply(plugin: &BlockAudit, inv: &Invocation<'_>) -> Result<i32> {
    if !has_perm(inv, PERM_ROLLBACK) && !has_perm(inv, PERM_RESTORE) {
        reply_legacy(inv, &plugin.i18n().raw("errors.no_perm"))?;
        return Ok(0);
    }
    let (skey, reply_player) = sender_key(inv);
    let Some(preview) = plugin.rollback().take_preview(skey) else {
        reply_legacy(inv, &plugin.i18n().raw("errors.no_pending_preview"))?;
        return Ok(0);
    };

    let blocks_per_tick = plugin.runtime().plugin_cfg.blocks_per_tick;
    let storage = Arc::clone(plugin.storage());
    let rollback_mgr = Arc::clone(plugin.rollback());
    let i18n = Arc::clone(plugin.i18n());

    let _ = scheduler::run_async(move || {
        let entries = match storage.query_rollback_blocks(&preview.query, preview.mode.is_restore())
        {
            Ok(e) => e,
            Err(err) => {
                let err_s = err.to_string();
                send_feedback(
                    reply_player,
                    &i18n.get("errors.apply_query_failed", &[("err", &err_s)]),
                );
                return;
            }
        };
        if let Err(err) = rollback_mgr.dispatch_plan(
            storage,
            skey,
            reply_player,
            preview.mode,
            preview.label,
            entries,
            blocks_per_tick,
            preview.verbose,
            preview.silent,
        ) {
            let err_s = err.to_string();
            send_feedback(reply_player, &i18n.get("errors.generic", &[("err", &err_s)]));
        }
    });

    Ok(1)
}

fn handle_cancel(plugin: &BlockAudit, inv: &Invocation<'_>) -> Result<i32> {
    let (skey, _) = sender_key(inv);
    if plugin.rollback().take_preview(skey).is_some() {
        reply_legacy(inv, &plugin.i18n().raw("cmd.preview_cancelled"))?;
        Ok(1)
    } else {
        reply_legacy(inv, &plugin.i18n().raw("errors.no_pending_preview"))?;
        Ok(0)
    }
}

fn handle_undo(plugin: &BlockAudit, inv: &Invocation<'_>) -> Result<i32> {
    if !has_perm(inv, PERM_ROLLBACK) && !has_perm(inv, PERM_RESTORE) {
        reply_legacy(inv, &plugin.i18n().raw("errors.no_perm"))?;
        return Ok(0);
    }
    let (skey, reply_player) = sender_key(inv);
    let Some(prev) = plugin.rollback().take_last_completed(skey) else {
        reply_legacy(inv, &plugin.i18n().raw("errors.no_previous_rollback"))?;
        return Ok(0);
    };

    let inv_mode = prev.mode.inverse();
    let mut entries = std::sync::Arc::try_unwrap(prev.entries)
        .unwrap_or_else(|arc| (*arc).clone());
    // Reverse order when inverting rollback <-> restore.
    entries.reverse();
    let blocks_per_tick = plugin.runtime().plugin_cfg.blocks_per_tick;
    let storage = Arc::clone(plugin.storage());
    let rollback_mgr = Arc::clone(plugin.rollback());

    if let Err(err) = rollback_mgr.dispatch_plan(
        storage,
        skey,
        reply_player,
        inv_mode,
        prev.label,
        entries,
        blocks_per_tick,
        prev.verbose,
        prev.silent,
    ) {
        let err_s = err.to_string();
        reply_legacy(inv, &plugin.i18n().get("errors.generic", &[("err", &err_s)]))?;
        return Ok(0);
    }
    Ok(1)
}

fn handle_purge(plugin: &BlockAudit, inv: &Invocation<'_>, args: &[&str]) -> Result<i32> {
    if !has_perm(inv, PERM_PURGE) {
        reply_legacy(inv, &plugin.i18n().raw("errors.no_perm"))?;
        return Ok(0);
    }
    if args.is_empty() {
        reply_legacy(inv, &plugin.i18n().raw("cmd.purge_usage"))?;
        return Ok(0);
    }

    let now_sec = now_epoch_secs();
    let parsed = match parse_params(args, now_sec) {
        Ok(p) => p,
        Err(e) => {
            let err_s = e.to_string();
            reply_legacy(inv, &plugin.i18n().get("errors.generic", &[("err", &err_s)]))?;
            return Ok(0);
        }
    };

    let Some(tr) = parsed.time else {
        reply_legacy(inv, &plugin.i18n().raw("errors.specify_purge_time"))?;
        return Ok(0);
    };

    let world_filter = match parsed.radius {
        Some(RadiusSpec::World(w)) => Some(w),
        Some(RadiusSpec::CurrentWorld) => sender_location(plugin, inv).0,
        _ => None,
    };

    let cutoff = tr.min_time;
    let time_label = parsed.raw_time.unwrap_or_else(|| format!("{}s", tr.duration_secs));
    let (_, reply_player) = sender_key(inv);
    let storage = Arc::clone(plugin.storage());
    let i18n = Arc::clone(plugin.i18n());

    reply_legacy(inv, &i18n.get("cmd.purge_started", &[("time", &time_label)]))?;

    let _ = scheduler::run_async(move || match storage.purge_older_than(cutoff, world_filter.as_deref()) {
        Ok(stats) => {
            let noun = if stats.total_deleted == 1 {
                i18n.raw("cmd.noun_row")
            } else {
                i18n.raw("cmd.noun_rows")
            };
            let count_s = stats.total_deleted.to_string();
            send_feedback(
                reply_player,
                &i18n.get("cmd.purge_done", &[("count", &count_s), ("noun", &noun)]),
            );
        }
        Err(err) => {
            let err_s = err.to_string();
            send_feedback(
                reply_player,
                &i18n.get("errors.purge_failed", &[("err", &err_s)]),
            );
        }
    });

    Ok(1)
}

fn handle_status(plugin: &BlockAudit, inv: &Invocation<'_>) -> Result<i32> {
    if !has_perm(inv, PERM_STATUS) {
        reply_legacy(inv, &plugin.i18n().raw("errors.no_perm"))?;
        return Ok(0);
    }
    let i18n = plugin.i18n();
    let rt = plugin.runtime();
    let metrics = plugin.consumer().metrics();
    let stats = plugin.storage().stats().unwrap_or_default();
    let size_mb = format!("{:.2}", (stats.file_bytes as f64) / (1024.0 * 1024.0));
    let schema_s = stats.schema_version.to_string();
    let path_s = rt.db_path.display().to_string();
    let blocks_s = stats.block_rows.to_string();
    let containers_s = stats.container_rows.to_string();
    let sessions_s = stats.session_rows.to_string();
    let commands_s = stats.command_rows.to_string();
    let users_s = stats.user_rows.to_string();
    let queued_s = metrics.queued.to_string();
    let written_s = metrics.written.to_string();
    let dropped_s = metrics.dropped.to_string();
    let state_s = if metrics.paused {
        i18n.raw("cmd.state_paused")
    } else {
        i18n.raw("cmd.state_active")
    };

    reply_legacy(inv, &i18n.raw("cmd.status_header"))?;
    reply_legacy(
        inv,
        &i18n.get("cmd.status_version", &[("version", env!("CARGO_PKG_VERSION")), ("schema", &schema_s)]),
    )?;
    reply_legacy(
        inv,
        &i18n.get("cmd.status_db", &[("size_mb", &size_mb), ("path", &path_s)]),
    )?;
    reply_legacy(
        inv,
        &i18n.get(
            "cmd.status_records",
            &[
                ("blocks", &blocks_s),
                ("containers", &containers_s),
                ("sessions", &sessions_s),
                ("commands", &commands_s),
                ("users", &users_s),
            ],
        ),
    )?;
    reply_legacy(
        inv,
        &i18n.get(
            "cmd.status_consumer",
            &[
                ("queued", &queued_s),
                ("written", &written_s),
                ("dropped", &dropped_s),
                ("state", &state_s),
            ],
        ),
    )?;
    Ok(1)
}

fn handle_version(plugin: &BlockAudit, inv: &Invocation<'_>) -> Result<i32> {
    if !has_perm(inv, PERM_STATUS) {
        reply_legacy(inv, &plugin.i18n().raw("errors.no_perm"))?;
        return Ok(0);
    }
    let stats = plugin.storage().stats().unwrap_or_default();
    let db_ver = stats.schema_version.to_string();
    reply_legacy(
        inv,
        &plugin.i18n().get(
            "cmd.version",
            &[
                ("version", env!("CARGO_PKG_VERSION")),
                ("schema_ver", COREPROTECT_SCHEMA_VERSION),
                ("db_ver", &db_ver),
            ],
        ),
    )?;
    Ok(1)
}

fn handle_reload(plugin: &BlockAudit, inv: &Invocation<'_>) -> Result<i32> {
    if !has_perm(inv, PERM_RELOAD) {
        reply_legacy(inv, &plugin.i18n().raw("errors.no_perm"))?;
        return Ok(0);
    }
    let _ = plugin.consumer().flush_sync(Duration::from_secs(5));
    let _ = plugin.storage().reload_caches();
    let fresh = plugin.reload_runtime();
    if let Some(ref warn) = fresh.load_warning {
        reply_legacy(inv, &plugin.i18n().get("cmd.reload_warning", &[("warn", warn)]))?;
    }
    reply_legacy(inv, &plugin.i18n().raw("cmd.reload_ok"))?;
    Ok(1)
}

fn handle_consumer(plugin: &BlockAudit, inv: &Invocation<'_>, args: &[&str]) -> Result<i32> {
    if !has_perm(inv, PERM_CONSUMER) && !has_perm(inv, PERM_RELOAD) {
        reply_legacy(inv, &plugin.i18n().raw("errors.no_perm"))?;
        return Ok(0);
    }
    match args.first().map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("pause") => {
            let was = plugin.consumer().set_paused(true);
            if was {
                reply_legacy(inv, &plugin.i18n().raw("errors.consumer_already_paused"))?;
            } else {
                reply_legacy(inv, &plugin.i18n().raw("cmd.consumer_paused"))?;
            }
            Ok(1)
        }
        Some("resume") => {
            let was = plugin.consumer().set_paused(false);
            if !was {
                reply_legacy(inv, &plugin.i18n().raw("errors.consumer_already_resumed"))?;
            } else {
                reply_legacy(inv, &plugin.i18n().raw("cmd.consumer_resumed"))?;
            }
            Ok(1)
        }
        _ => {
            reply_legacy(inv, &plugin.i18n().raw("cmd.consumer_usage"))?;
            Ok(0)
        }
    }
}

fn handle_teleport(plugin: &BlockAudit, inv: &Invocation<'_>, args: &[&str]) -> Result<i32> {
    if !has_perm(inv, PERM_TELEPORT) && !has_perm(inv, PERM_LOOKUP) {
        reply_legacy(inv, &plugin.i18n().raw("errors.no_perm"))?;
        return Ok(0);
    }
    let Sender::Player(raw) = inv.sender() else {
        reply_legacy(inv, &plugin.i18n().raw("errors.only_player_tp"))?;
        return Ok(0);
    };
    if args.len() < 4 {
        reply_legacy(inv, &plugin.i18n().raw("cmd.tp_usage"))?;
        return Ok(0);
    }
    let world_name = args[0];
    let (Ok(x), Ok(y), Ok(z)) = (
        args[1].parse::<f64>(),
        args[2].parse::<f64>(),
        args[3].parse::<f64>(),
    ) else {
        reply_legacy(inv, &plugin.i18n().raw("errors.invalid_coords"))?;
        return Ok(0);
    };
    let Ok(world) = World::find(world_name) else {
        reply_legacy(inv, &plugin.i18n().get("errors.world_not_found", &[("world", world_name)]))?;
        return Ok(0);
    };
    let loc = Location {
        world: world.0,
        pos: Vec3 { x, y, z },
        yaw: 0.0,
        pitch: 0.0,
    };
    if let Err(e) = Player::new(raw).move_to(&loc) {
        let err_s = e.to_string();
        reply_legacy(inv, &plugin.i18n().get("errors.generic", &[("err", &err_s)]))?;
        return Ok(0);
    }
    let xs = format!("{x:.1}");
    let ys = format!("{y:.1}");
    let zs = format!("{z:.1}");
    reply_legacy(
        inv,
        &plugin.i18n().get("cmd.tp_ok", &[("world", world_name), ("x", &xs), ("y", &ys), ("z", &zs)]),
    )?;
    Ok(1)
}

fn handle_help(plugin: &BlockAudit, inv: &Invocation<'_>, topic: Option<&str>) -> Result<i32> {
    if !has_perm(inv, PERM_HELP) && !has_perm(inv, PERM_CO) {
        reply_legacy(inv, &plugin.i18n().raw("errors.no_perm"))?;
        return Ok(0);
    }
    let i18n = plugin.i18n();
    match topic.map(str::to_ascii_lowercase).as_deref() {
        Some("params" | "parameters") => {
            for k in [
                "help.params_header",
                "help.params_u",
                "help.params_t",
                "help.params_r",
                "help.params_a",
                "help.params_i",
                "help.params_e",
                "help.params_flags",
            ] {
                reply_legacy(inv, &i18n.raw(k))?;
            }
        }
        _ => {
            for k in [
                "help.header",
                "help.inspect",
                "help.lookup",
                "help.page",
                "help.near",
                "help.rollback",
                "help.restore",
                "help.manage",
                "help.purge",
                "help.status",
                "help.footer",
            ] {
                reply_legacy(inv, &i18n.raw(k))?;
            }
        }
    }
    Ok(1)
}
