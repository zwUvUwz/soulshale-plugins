//! `/instantrestock` (`/ir`) command tree and permission registration.

use std::sync::Arc;

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, PermissionDefault, Sender, Text};

use crate::VillagerRestock;
use crate::runtime::{PERM_ADMIN, PERM_RELOAD, RuntimeState};

/// Static permissions registered by `villagerrestock`.
pub const CORE_PERMISSIONS: &[(&str, PermissionDefault)] = &[
    (PERM_ADMIN, PermissionDefault::Op),
    (PERM_RELOAD, PermissionDefault::Op),
];

/// Primary command label and alias.
pub const ROOT_COMMANDS: &[&str] = &["vr", "villagerrestock", "instantrestock", "infinitetrading"];

/// Registers `instantrestock.admin` and `instantrestock.reload`.
pub fn register_permissions(load: &mut Load<VillagerRestock, Concurrent>) -> Result<()> {
    for &(node, default) in CORE_PERMISSIONS {
        load.permission(node, default)?;
    }
    Ok(())
}

/// Registers `/vr` and `/villagerrestock`.
pub fn register_commands(load: &mut Load<VillagerRestock, Concurrent>) -> Result<()> {
    for &root in ROOT_COMMANDS {
        let cmd = Command::<VillagerRestock, Concurrent>::literal(root)
            .executes(|plugin, _ctx, inv| {
                let reply = dispatch_command(&plugin.state, inv, "status");
                let _ = inv.reply(&to_text(&reply));
                Ok(1)
            })
            .then(
                Command::<VillagerRestock, Concurrent>::argument("args", ArgType::GreedyString)
                    .suggests(|_plugin, _ctx, req| Ok(suggest_subcommands(req.remaining())))
                    .executes(|plugin, _ctx, inv| {
                        let raw_args = inv.string("args").unwrap_or("");
                        let reply = dispatch_command(&plugin.state, inv, raw_args);
                        let _ = inv.reply(&to_text(&reply));
                        Ok(1)
                    }),
            );
        if let Err(err) = load.command(cmd) {
            soulshale_plugin::warn!("villagerrestock skipped command '/{root}': {err}");
        }
    }
    Ok(())
}

fn suggest_subcommands(remaining: &str) -> Vec<String> {
    let prefix = remaining.trim().to_ascii_lowercase();
    ["reload", "status", "version"]
        .into_iter()
        .filter(|s| s.starts_with(&prefix))
        .map(str::to_owned)
        .collect()
}

fn has_perm_or_console(inv: &Invocation<'_>, perm: &str) -> bool {
    match inv.sender() {
        Sender::Player(uuid) => {
            let player = soulshale_plugin::Player::new(uuid);
            player.has_permission(perm).unwrap_or(false)
                || player.has_permission(PERM_ADMIN).unwrap_or(false)
        }
        _ => true,
    }
}

fn dispatch_command(state: &Arc<RuntimeState>, inv: &Invocation<'_>, raw_args: &str) -> String {
    let cfg = state.config();
    let prefix = &cfg.messages.prefix;
    let sub = raw_args
        .split_whitespace()
        .next()
        .unwrap_or("status")
        .to_ascii_lowercase();

    match sub.as_str() {
        "reload" => {
            if !has_perm_or_console(inv, PERM_RELOAD) {
                return format!("{prefix}{}", cfg.messages.no_permission);
            }
            match state.reload() {
                Ok(next) => format!(
                    "{prefix}{} (maxTrades={}, disablePricePenalty={}, allowTravellingMerchants={}, blacklist={})",
                    next.messages.reloaded,
                    next.max_trades,
                    next.disable_price_penalty,
                    next.allow_travelling_merchants,
                    next.villager_blacklist.len(),
                ),
                Err(err) => format!(
                    "{prefix}{}",
                    cfg.messages.reload_failed.replace("{error}", &err)
                ),
            }
        }
        "status" => {
            if !has_perm_or_console(inv, PERM_ADMIN) {
                return format!("{prefix}{}", cfg.messages.no_permission);
            }
            format!(
                "{prefix}&7Status: &amaxTrades&7={}, &adisablePricePenalty&7={}, &auninstallMode&7={}, &aallowTravellingMerchants&7={}, &ablacklist&7={}, &aworldBlacklist&7={}, &acooldownMs&7={}, &arestocks&7={}, &atrades&7={}",
                cfg.max_trades,
                cfg.disable_price_penalty,
                cfg.uninstall_mode,
                cfg.allow_travelling_merchants,
                cfg.villager_blacklist.len(),
                cfg.world_blacklist.len(),
                cfg.cooldown_ms,
                state.restock_count(),
                state.trades_handled(),
            )
        }
        "version" | "ver" => {
            format!(
                "{prefix}&aVillagerRestock &fv{} &7(native Rust, replacing InstantRestock 2.6)",
                env!("CARGO_PKG_VERSION")
            )
        }
        _ => format!("{prefix}{}", cfg.messages.unknown_command),
    }
}

fn to_text(input: &str) -> Text {
    Text::legacy(&input.replace('§', "&"))
}
