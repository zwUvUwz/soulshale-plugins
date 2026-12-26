//! `/sv` (`/shulkerview`, `/shulker`, `/shulkers`) command tree and permission registration.

use std::sync::Arc;

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, PermissionDefault, Sender};

use crate::ShulkerView;
use crate::runtime::{
    PERM_ADMIN, PERM_BYPASS_WORLDS, PERM_MODIFY, PERM_RELOAD, PERM_USE, RuntimeState,
    clear_held_shulker, open_held_shulker,
};
use crate::text::to_text;

/// Static permissions registered by `shulkerview`.
pub const CORE_PERMISSIONS: &[(&str, PermissionDefault)] = &[
    (PERM_USE, PermissionDefault::True),
    (PERM_MODIFY, PermissionDefault::True),
    (PERM_BYPASS_WORLDS, PermissionDefault::Op),
    (PERM_ADMIN, PermissionDefault::Op),
    (PERM_RELOAD, PermissionDefault::Op),
];

/// Primary command label and aliases.
pub const ROOT_COMMANDS: &[&str] = &["sv", "shulkerview", "shulker", "shulkers"];

/// Registers all `axshulkers.*` permission nodes.
pub fn register_permissions(load: &mut Load<ShulkerView, Concurrent>) -> Result<()> {
    for &(node, default) in CORE_PERMISSIONS {
        load.permission(node, default)?;
    }
    Ok(())
}

/// Registers `/sv`, `/shulkerview`, `/shulker`, and `/shulkers`.
pub fn register_commands(load: &mut Load<ShulkerView, Concurrent>) -> Result<()> {
    for &root in ROOT_COMMANDS {
        let cmd = Command::<ShulkerView, Concurrent>::literal(root)
            .executes(|plugin, _ctx, inv| {
                handle_bare(&plugin.state, inv);
                Ok(1)
            })
            .then(
                Command::<ShulkerView, Concurrent>::argument("args", ArgType::GreedyString)
                    .suggests(|_plugin, _ctx, req| Ok(suggest_subcommands(req.remaining())))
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
            soulshale_plugin::warn!("shulkerview skipped command '/{root}': {e}");
        }
    }
    Ok(())
}

fn suggest_subcommands(remaining: &str) -> Vec<String> {
    let prefix = remaining.trim().to_ascii_lowercase();
    ["reload", "clear", "status", "version", "clearcache", "help"]
        .into_iter()
        .filter(|s| s.starts_with(&prefix))
        .map(str::to_owned)
        .collect()
}

fn handle_bare(state: &Arc<RuntimeState>, inv: &Invocation<'_>) {
    match inv.sender() {
        Sender::Player(player) => {
            let st = Arc::clone(state);
            let _ = scheduler::run_on(Owner::of_entity(player), 0, move |pctx| {
                open_held_shulker(&st, pctx, player);
                Ok(())
            });
        }
        _ => {
            let bundle = state.bundle();
            for line in &bundle.messages.help {
                let _ = inv.reply(&to_text(line));
            }
        }
    }
}

fn dispatch_command(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    raw_args: &str,
) -> String {
    let bundle = state.bundle();
    let sub = raw_args
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();

    match sub.as_str() {
        "" => {
            handle_bare(state, inv);
            String::new()
        }
        "reload" => {
            if !has_perm_or_console(inv, PERM_RELOAD) && !has_perm_or_console(inv, PERM_ADMIN) {
                return bundle.prefixed(&bundle.messages.errors.no_permission);
            }
            let fresh = state.reload();
            if !fresh.warnings.is_empty() {
                for w in &fresh.warnings {
                    soulshale_plugin::warn!("shulkerview reload: {w}");
                }
            }
            fresh.prefixed(&fresh.messages.reloaded)
        }
        "clear" => {
            let Sender::Player(player) = inv.sender() else {
                return bundle.prefixed("&#FF3333This command can only be run by a player.");
            };
            if !has_perm_or_console(inv, PERM_ADMIN) {
                return bundle.prefixed(&bundle.messages.errors.no_permission);
            }
            if clear_held_shulker(state, ctx, player) {
                bundle.prefixed(&bundle.messages.cleared)
            } else {
                bundle.prefixed(&bundle.messages.errors.no_shulker)
            }
        }
        "status" => {
            if !has_perm_or_console(inv, PERM_ADMIN) {
                return bundle.prefixed(&bundle.messages.errors.no_permission);
            }
            let active = state.guard.active_count();
            let (cache_n, audit_n) = state
                .db
                .as_ref()
                .and_then(|d| d.stats().ok())
                .unwrap_or((0, 0));
            bundle.prefixed(&format!(
                "&7Active locks: &f{active} &7| Cache: &f{cache_n} &7| Audit rows: &f{audit_n} &7| Obfuscation: &f{} &7| Config: &f{}",
                bundle.config.enable_obfuscation,
                bundle.config_dir.display()
            ))
        }
        "version" => bundle.prefixed(&format!(
            "&fShulkerView &7v&d{} &7(native Rust Soulshale replacement for AxShulkers)",
            env!("CARGO_PKG_VERSION")
        )),
        "clearcache" => {
            if !has_perm_or_console(inv, PERM_ADMIN) {
                return bundle.prefixed(&bundle.messages.errors.no_permission);
            }
            let deleted = state
                .db
                .as_ref()
                .and_then(|d| d.clear_cache().ok())
                .unwrap_or(0);
            bundle.prefixed(&format!(
                "&#33FF33Cleared &f{deleted} &#33FF33cached shulker entries."
            ))
        }
        _ => bundle.messages.help.join("\n"),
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
