//! Commands and permissions for InvRestore (`/ir`, `/invrestore`, `/restoreinv`).

use std::sync::Arc;

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Invocation, PermissionDefault, Player};

use crate::InvRestore;
use crate::config::BackupReason;
use crate::snapshot::{capture_and_store, format_abi_uuid, parse_abi_uuid, restore_to_player};
use crate::storage::now_epoch_secs;

type Cmd = Command<InvRestore, soulshale_plugin::Concurrent>;

/// Registers all `axinventoryrestore.*` permission nodes.
pub fn register_permissions(
    load: &mut Load<InvRestore, soulshale_plugin::Concurrent>,
) -> Result<()> {
    for node in [
        "axinventoryrestore.view",
        "axinventoryrestore.restore",
        "axinventoryrestore.save",
        "axinventoryrestore.admin",
        "axinventoryrestore.reload",
    ] {
        load.permission(node, PermissionDefault::Op)?;
    }
    Ok(())
}

/// Registers metadata for all `axinventoryrestore.*` permission nodes with `permcore`.
pub fn register_perm_meta() {
    use abi_support::perms::register_perm_meta as reg;
    reg("axinventoryrestore.view", "Xem bản sao lưu túi đồ", "View inventory backup snapshots", "/ir", 2);
    reg("axinventoryrestore.restore", "Khôi phục túi đồ cho người chơi", "Restore player inventory from backup", "/ir", 2);
    reg("axinventoryrestore.save", "Lưu bản sao lưu túi đồ thủ công", "Manually save inventory snapshots", "/ir", 2);
    reg("axinventoryrestore.admin", "Toàn quyền quản trị InvRestore", "Full InvRestore administrator access", "/ir", 2);
    reg("axinventoryrestore.reload", "Tải lại cấu hình InvRestore", "Reload InvRestore config", "/ir", 2);
}

/// Registers `/ir`, `/invrestore`, and `/restoreinv`.
pub fn register_commands(load: &mut Load<InvRestore, soulshale_plugin::Concurrent>) -> Result<()> {
    for alias in ["ir", "invrestore", "restoreinv"] {
        load.command(build_root_command(alias))?;
    }
    Ok(())
}

fn build_root_command(name: &str) -> Cmd {
    Cmd::literal(name)
        .executes(|plugin: &InvRestore, _ctx, inv| {
            let count = plugin.storage().total_count().unwrap_or(0);
            inv.reply(&Text::plain(format!(
                "InvRestore v{} | /ir <view|save|saveall|restore|cleanup|reload|status|version> | backups: {count}",
                env!("CARGO_PKG_VERSION")
            )))?;
            Ok(1)
        })
        .then(
            Cmd::literal("view")
                .requires("axinventoryrestore.view")
                .then(
                    Cmd::argument("player", ArgType::Word)
                        .executes(|plugin, _ctx, inv| handle_view(plugin, inv, None))
                        .then(Cmd::argument("reason", ArgType::Word).executes(
                            |plugin, _ctx, inv| {
                                let r = inv.string("reason").map(str::to_owned);
                                handle_view(plugin, inv, r.as_deref())
                            },
                        )),
                ),
        )
        .then(
            Cmd::literal("save")
                .requires("axinventoryrestore.save")
                .then(
                    Cmd::argument("player", ArgType::Word)
                        .executes(|plugin, ctx, inv| handle_save(plugin, ctx, inv, "MANUAL"))
                        .then(Cmd::argument("reason", ArgType::Word).executes(
                            |plugin, ctx, inv| {
                                let raw = inv.string("reason").unwrap_or("MANUAL");
                                let reason = BackupReason::parse(raw);
                                handle_save(plugin, ctx, inv, reason.as_str())
                            },
                        )),
                ),
        )
        .then(
            Cmd::literal("saveall")
                .requires("axinventoryrestore.save")
                .executes(handle_save_all),
        )
        .then(
            Cmd::literal("restore")
                .requires("axinventoryrestore.restore")
                .then(
                    Cmd::argument(
                        "id",
                        ArgType::Integer {
                            min: Some(1),
                            max: None,
                        },
                    )
                    .executes(handle_restore),
                ),
        )
        .then(
            Cmd::literal("cleanup")
                .requires("axinventoryrestore.admin")
                .executes(|plugin, _ctx, inv| handle_cleanup(plugin, inv)),
        )
        .then(
            Cmd::literal("reload")
                .requires("axinventoryrestore.reload")
                .executes(|plugin, _ctx, inv| handle_reload(plugin, inv)),
        )
        .then(
            Cmd::literal("status")
                .requires("axinventoryrestore.view")
                .executes(|plugin, _ctx, inv| handle_status(plugin, inv)),
        )
        .then(
            Cmd::literal("version")
                .requires("axinventoryrestore.view")
                .executes(|_plugin, _ctx, inv| {
                    inv.reply(&Text::plain(format!(
                        "InvRestore v{} (native Rust Soulshale plugin)",
                        env!("CARGO_PKG_VERSION")
                    )))?;
                    Ok(1)
                }),
        )
}

fn handle_view(
    plugin: &InvRestore,
    inv: &Invocation<'_>,
    reason_opt: Option<&str>,
) -> Result<i32> {
    let Ok(viewer_player) = inv.player() else {
        inv.reply(&Text::plain("You must be a player to open restore GUIs."))?;
        return Ok(0);
    };
    let viewer = viewer_player.uuid();
    let Some(target_arg) = inv.string("player") else {
        inv.reply(&Text::plain("Missing <player> argument."))?;
        return Ok(0);
    };

    let resolved = if let Ok(online) = Player::find(target_arg) {
        let name = online.name().unwrap_or_else(|_| target_arg.to_owned());
        Some((format_abi_uuid(online.uuid()), name))
    } else {
        plugin
            .storage()
            .find_player_by_name(target_arg)
            .ok()
            .flatten()
    };

    let Some((target_uuid, target_name)) = resolved else {
        inv.reply(&Text::plain(format!(
            "No backups found for player '{target_arg}'."
        )))?;
        return Ok(0);
    };

    let rt = plugin.runtime();
    let gui = Arc::clone(plugin.gui());
    let storage = Arc::clone(plugin.storage());
    let reason_owned = reason_opt.map(str::to_owned);
    scheduler::run_on(Owner::of_entity(viewer), 0, move |pctx| {
        let res = if let Some(raw_reason) = reason_owned.as_deref() {
            let parsed = BackupReason::parse(raw_reason);
            let filter = if matches!(parsed, BackupReason::All) {
                None
            } else {
                Some(parsed.as_str())
            };
            gui.open_list(
                pctx,
                viewer,
                &storage,
                &rt.config,
                &target_uuid,
                &target_name,
                filter,
                0,
            )
        } else {
            gui.open_categories(
                pctx,
                viewer,
                &storage,
                &rt.config,
                &target_uuid,
                &target_name,
            )
        };
        if let Err(e) = res {
            let _ = Player::new(viewer)
                .send(Text::plain(format!("Failed to open restore GUI: {e}")));
        }
        Ok(())
    })?;
    Ok(1)
}

fn handle_save(
    plugin: &InvRestore,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    reason: &str,
) -> Result<i32> {
    let Some(target_name) = inv.string("player") else {
        inv.reply(&Text::plain("Missing <player> argument."))?;
        return Ok(0);
    };
    let Ok(target) = Player::find(target_name) else {
        inv.reply(&Text::plain(format!(
            "Player '{target_name}' is not online."
        )))?;
        return Ok(0);
    };
    let rt = plugin.runtime();
    match capture_and_store(ctx, plugin.storage(), &rt.config, target.uuid(), reason) {
        Some(id) => {
            inv.reply(&Text::plain(format!(
                "Saved backup #{id} ({reason}) for {target_name}."
            )))?;
            Ok(1)
        }
        None => {
            inv.reply(&Text::plain(format!(
                "Failed to save backup for {target_name}."
            )))?;
            Ok(0)
        }
    }
}

fn handle_save_all(plugin: &InvRestore, ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let rt = plugin.runtime();
    let online = Player::online().unwrap_or_default();
    let mut saved = 0usize;
    for p in online {
        if capture_and_store(ctx, plugin.storage(), &rt.config, p.uuid(), "MANUAL").is_some() {
            saved += 1;
        }
    }
    inv.reply(&Text::plain(format!(
        "Created manual backups for {saved} online player(s)."
    )))?;
    Ok(saved as i32)
}

fn handle_restore(plugin: &InvRestore, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let Some(id) = inv.int("id") else {
        inv.reply(&Text::plain("Missing <id> argument."))?;
        return Ok(0);
    };
    let snap = match plugin.storage().get_backup(id) {
        Ok(Some(s)) => s,
        Ok(None) => {
            inv.reply(&Text::plain(format!("Backup #{id} not found.")))?;
            return Ok(0);
        }
        Err(e) => {
            inv.reply(&Text::plain(format!("Database error: {e}")))?;
            return Ok(0);
        }
    };

    let Some(target_id) = parse_abi_uuid(&snap.player_uuid) else {
        inv.reply(&Text::plain(format!(
            "Backup #{id} has an invalid player UUID."
        )))?;
        return Ok(0);
    };

    let reply_player = match inv.sender() {
        soulshale_plugin::Sender::Player(u) => Some(u),
        _ => None,
    };
    let storage = std::sync::Arc::clone(plugin.storage());
    let cfg = plugin.runtime().config.clone();
    let player_name_copy = snap.player_name.clone();
    if scheduler::run_on(Owner::of_entity(target_id), 0, move |tctx| {
        let _ = capture_and_store(tctx, &storage, &cfg, target_id, "MANUAL");
        let ok = restore_to_player(tctx, target_id, &snap, true);
        let msg = if ok {
            format!(
                "Restored backup #{id} for {} ({} items, level {}; safety snapshot saved).",
                snap.player_name,
                snap.item_count(),
                snap.level
            )
        } else {
            format!(
                "Could not restore backup #{id}: player '{}' must be online.",
                snap.player_name
            )
        };
        if let Some(rp) = reply_player {
            let _ = Player::new(rp).send(Text::plain(msg));
        } else {
            soulshale_plugin::info!("invrestore: {msg}");
        }
        Ok(())
    })
    .is_ok()
    {
        inv.reply(&Text::plain(format!(
            "Queued restore of backup #{id} for {player_name_copy}."
        )))?;
        Ok(1)
    } else {
        inv.reply(&Text::plain(format!(
            "Could not schedule restore for '{player_name_copy}'."
        )))?;
        Ok(0)
    }
}

fn handle_cleanup(plugin: &InvRestore, inv: &Invocation<'_>) -> Result<i32> {
    let rt = plugin.runtime();
    let days = rt.config.cleanup_after_days;
    let deleted = plugin
        .storage()
        .prune_older_than_days(days, now_epoch_secs())
        .unwrap_or(0);
    if rt.config.compact_database && deleted > 0 {
        let _ = plugin.storage().compact();
    }
    inv.reply(&Text::plain(format!(
        "Cleaned up {deleted} backup(s) older than {days} day(s)."
    )))?;
    Ok(1)
}

fn handle_reload(plugin: &InvRestore, inv: &Invocation<'_>) -> Result<i32> {
    let rt = plugin.reload_runtime();
    if rt.warnings.is_empty() {
        inv.reply(&Text::plain(format!(
            "Reloaded InvRestore config from {} (retention={}d).",
            rt.ax_dir.display(),
            rt.config.cleanup_after_days
        )))?;
    } else {
        inv.reply(&Text::plain(format!(
            "Reloaded with {} warning(s): {}",
            rt.warnings.len(),
            rt.warnings.join("; ")
        )))?;
    }
    Ok(1)
}

fn handle_status(plugin: &InvRestore, inv: &Invocation<'_>) -> Result<i32> {
    let rt = plugin.runtime();
    let total = plugin.storage().total_count().unwrap_or(0);
    inv.reply(&Text::plain(format!(
        "InvRestore v{} | db={} | backups={total} | retention={}d | open_guis={} | service={}",
        env!("CARGO_PKG_VERSION"),
        rt.db_path.display(),
        rt.config.cleanup_after_days,
        plugin.gui().sessions.len(),
        crate::service::SERVICE_INVRESTORE_V1,
    )))?;
    Ok(1)
}
