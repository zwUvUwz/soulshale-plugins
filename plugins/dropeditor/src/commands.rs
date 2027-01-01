//! `/de` (`/dropeditor`, `/drops`) command tree and permission registration.

use std::sync::Arc;

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, Owner, PermissionDefault, Sender, scheduler};

use crate::DropEditor;
use crate::drops::{TargetKind, short_id};
use crate::runtime::{
    PERM_ADMIN, PERM_EDIT, PERM_RELOAD, RuntimeState, open_main_gui, open_target_options_gui,
};
use crate::text::to_text;

/// Static permissions registered by `dropeditor`.
pub const CORE_PERMISSIONS: &[(&str, PermissionDefault)] = &[
    (PERM_EDIT, PermissionDefault::Op),
    (PERM_ADMIN, PermissionDefault::Op),
    (PERM_RELOAD, PermissionDefault::Op),
];

/// Primary command label and aliases.
pub const ROOT_COMMANDS: &[&str] = &["de", "dropeditor", "drops", "dropedit"];

/// Registers all `dropeditor.*` permission nodes.
pub fn register_permissions(load: &mut Load<DropEditor, Concurrent>) -> Result<()> {
    for &(node, default) in CORE_PERMISSIONS {
        load.permission(node, default)?;
    }
    Ok(())
}

/// Registers metadata for all `dropeditor.*` permission nodes with `permcore`.
pub fn register_perm_meta() {
    use abi_support::perms::register_perm_meta as reg;
    reg(PERM_EDIT, "Chỉnh sửa bảng rơi đồ mob/khối", "Edit mob and block drop tables", "/de", 2);
    reg(PERM_ADMIN, "Toàn quyền quản trị DropEditor", "Full DropEditor administrator access", "/de", 2);
    reg(PERM_RELOAD, "Tải lại cấu hình DropEditor", "Reload DropEditor config", "/de", 2);
}

/// Registers `/de`, `/dropeditor`, and `/drops`.
pub fn register_commands(load: &mut Load<DropEditor, Concurrent>) -> Result<()> {
    for &root in ROOT_COMMANDS {
        let cmd = Command::<DropEditor, Concurrent>::literal(root)
            .executes(|plugin, _ctx, inv| {
                handle_bare(&plugin.state, inv);
                Ok(1)
            })
            .then(
                Command::<DropEditor, Concurrent>::argument("args", ArgType::GreedyString)
                    .suggests(|_plugin, _ctx, req| Ok(suggest_subcommands(req.remaining())))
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
            soulshale_plugin::warn!("dropeditor skipped command '/{root}': {e}");
        }
    }
    Ok(())
}

fn suggest_subcommands(remaining: &str) -> Vec<String> {
    let prefix = remaining.trim().to_ascii_lowercase();
    ["mob", "block", "list", "reload", "status", "version", "help"]
        .into_iter()
        .filter(|s| s.starts_with(&prefix))
        .map(str::to_owned)
        .collect()
}

fn handle_bare(state: &Arc<RuntimeState>, inv: &Invocation<'_>) {
    let bundle = state.bundle();
    match inv.sender() {
        Sender::Player(player) => {
            if !has_perm_or_console(inv, PERM_EDIT) && !has_perm_or_console(inv, PERM_ADMIN) {
                let _ = inv.reply(&to_text(&bundle.lang.messages.no_permission));
                return;
            }
            let st = Arc::clone(state);
            let _ = scheduler::run_on(Owner::of_entity(player), 0, move |pctx| {
                let _ = open_main_gui(&st, pctx, player);
                Ok(())
            });
        }
        _ => {
            let _ = inv.reply(&to_text(
                "&eDropEditor commands: &f/dropeditor [mob <entity>|block <material>|list|reload|status|version]",
            ));
        }
    }
}

fn dispatch_command(
    state: &Arc<RuntimeState>,
    inv: &Invocation<'_>,
    raw_args: &str,
) -> String {
    let bundle = state.bundle();
    let mut parts = raw_args.split_whitespace();
    let sub = parts.next().unwrap_or("").to_ascii_lowercase();

    match sub.as_str() {
        "" => {
            handle_bare(state, inv);
            String::new()
        }
        "mob" => {
            if !has_perm_or_console(inv, PERM_EDIT) && !has_perm_or_console(inv, PERM_ADMIN) {
                return bundle.lang.messages.no_permission.clone();
            }
            let Some(entity) = parts.next() else {
                return "&cUsage: /dropeditor mob <entity>".to_owned();
            };
            let Sender::Player(player) = inv.sender() else {
                return "&cOnly players can open the DropEditor GUI.".to_owned();
            };
            let st = Arc::clone(state);
            let entity_owned = entity.to_owned();
            let _ = scheduler::run_on(Owner::of_entity(player), 0, move |pctx| {
                let _ = open_target_options_gui(&st, pctx, player, &entity_owned, TargetKind::Mob);
                Ok(())
            });
            String::new()
        }
        "block" => {
            if !has_perm_or_console(inv, PERM_EDIT) && !has_perm_or_console(inv, PERM_ADMIN) {
                return bundle.lang.messages.no_permission.clone();
            }
            let Some(material) = parts.next() else {
                return "&cUsage: /dropeditor block <material>".to_owned();
            };
            let Sender::Player(player) = inv.sender() else {
                return "&cOnly players can open the DropEditor GUI.".to_owned();
            };
            let st = Arc::clone(state);
            let mat_owned = material.to_owned();
            let _ = scheduler::run_on(Owner::of_entity(player), 0, move |pctx| {
                let _ = open_target_options_gui(&st, pctx, player, &mat_owned, TargetKind::Block);
                Ok(())
            });
            String::new()
        }
        "list" => {
            if !has_perm_or_console(inv, PERM_EDIT) && !has_perm_or_console(inv, PERM_ADMIN) {
                return bundle.lang.messages.no_permission.clone();
            }
            let entries = state.registry.list();
            if entries.is_empty() {
                return "&eNo custom drop tables configured yet.".to_owned();
            }
            let mut lines = vec![format!("&aConfigured drop tables (&f{}&a):", entries.len())];
            for (id, table) in entries {
                let kind = match table.target_kind {
                    TargetKind::Mob => "mob",
                    TargetKind::Block => "block",
                };
                lines.push(format!(
                    "&7- &f{} &7({kind}, {} drops, vanilla={})",
                    short_id(&id),
                    table.drops.len(),
                    table.vanilla_drops
                ));
            }
            lines.join("\n")
        }
        "reload" => {
            if !has_perm_or_console(inv, PERM_RELOAD) && !has_perm_or_console(inv, PERM_ADMIN) {
                return bundle.lang.messages.no_permission.clone();
            }
            let fresh = state.reload();
            for w in &fresh.warnings {
                soulshale_plugin::warn!("dropeditor reload: {w}");
            }
            format!(
                "&aReloaded DropEditor (&f{} &atables, &f{} &atracked blocks, config: &f{}&a).",
                state.registry.len(),
                state.tracker.len(),
                fresh.config_dir.display()
            )
        }
        "status" => {
            if !has_perm_or_console(inv, PERM_ADMIN) {
                return bundle.lang.messages.no_permission.clone();
            }
            format!(
                "&7Tables: &f{} &7| Tracked blocks: &f{} &7| Spawner mobs: &f{} &7| Looting: &f{} &7| Fortune: &f{} &7| Config: &f{}",
                state.registry.len(),
                state.tracker.len(),
                state.spawner_mobs.read().len(),
                bundle.config.use_loot_enchantment,
                bundle.config.use_fortune_enchantment,
                bundle.config_dir.display()
            )
        }
        "version" => format!(
            "&fDropEditor &7v&d{} &7(native Rust Soulshale replacement for DropEdit2)",
            env!("CARGO_PKG_VERSION")
        ),
        _ => "&eDropEditor commands: &f/dropeditor [mob <entity>|block <material>|list|reload|status|version]".to_owned(),
    }
}

fn has_perm_or_console(inv: &Invocation<'_>, perm: &str) -> bool {
    match inv.sender() {
        Sender::Player(uuid) => soulshale_plugin::Player::new(uuid)
            .has_permission(perm)
            .unwrap_or(false),
        _ => true,
    }
}
