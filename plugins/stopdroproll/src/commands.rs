//! Commands and `stopdroproll.*` permissions: `/sdr` (`/stopdroproll`: `reload`, `status`, `version`).

use soulshale_plugin::abi::Uuid;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Invocation, Sender};

use crate::StopDropRoll;

/// Permission allowing players to extinguish themselves by sneaking/rolling (`default: true`).
pub const PERM_USE: &str = "stopdroproll.use";
/// Permission allowing `/sdr reload` and admin actions (`default: op`).
pub const PERM_ADMIN: &str = "stopdroproll.admin";

/// Registers all `stopdroproll.*` permission nodes.
pub fn register_permissions(
    load: &mut Load<StopDropRoll, soulshale_plugin::Concurrent>,
) -> Result<()> {
    load.permission(PERM_USE, PermissionDefault::True)?;
    load.permission(PERM_ADMIN, PermissionDefault::Op)?;
    Ok(())
}

type Cmd = Command<StopDropRoll, soulshale_plugin::Concurrent>;

/// Registers `/sdr` and `/stopdroproll` commands with `reload`, `status`, and `version`.
pub fn register_commands(
    load: &mut Load<StopDropRoll, soulshale_plugin::Concurrent>,
) -> Result<()> {
    for root in ["sdr", "stopdroproll"] {
        load.command(
            Cmd::literal(root)
                .executes(|plugin, _ctx, inv| send_status(plugin, inv))
                .then(Cmd::literal("reload").executes(cmd_reload))
                .then(Cmd::literal("status").executes(|plugin, _ctx, inv| send_status(plugin, inv)))
                .then(Cmd::literal("version").executes(cmd_version)),
        )?;
    }
    Ok(())
}

/// Checks whether a player holds `stopdroproll.use` (or `stopdroproll.admin`).
#[must_use]
pub fn can_use(player: Uuid) -> bool {
    let p = Player::new(player);
    p.has_permission(PERM_ADMIN).unwrap_or(false) || p.has_permission(PERM_USE).unwrap_or(false)
}

fn has_admin(inv: &Invocation<'_>) -> bool {
    match inv.sender() {
        Sender::Player(u) => Player::new(u).has_permission(PERM_ADMIN).unwrap_or(false),
        _ => true,
    }
}

fn cmd_reload(plugin: &StopDropRoll, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    if !has_admin(inv) {
        reply_legacy(inv, &plugin.i18n.raw("errors.no_perm_reload"))?;
        return Ok(0);
    }
    let warnings = plugin.engine.reload();
    let locale = plugin.engine.config().locale.clone();
    plugin.i18n.set_locale(&locale);
    plugin.i18n.reload();
    for warn in &warnings {
        soulshale_plugin::warn!("stopdroproll: reload warning: {warn}");
    }
    if warnings.is_empty() {
        reply_legacy(inv, &plugin.i18n.raw("cmd.reload.ok"))?;
    } else {
        let count = warnings.len().to_string();
        reply_legacy(
            inv,
            &plugin
                .i18n
                .get("cmd.reload.warning", &[("warnings", &count)]),
        )?;
    }
    Ok(1)
}

fn send_status(plugin: &StopDropRoll, inv: &Invocation<'_>) -> Result<i32> {
    let cfg = plugin.engine.config();
    let stats = plugin.engine.stats();
    let chance = format!("{:.2}", cfg.chance);
    let decrease = format!("{:.2}", cfg.fire_tick_decrease_percentage);
    let crawl = cfg.crawl_mode.to_string();
    let active = stats.active_players.to_string();
    let rolls = stats.total_rolls.to_string();
    let ext = stats.extinguished_count.to_string();
    let msg = plugin.i18n.get(
        "cmd.status",
        &[
            ("chance", &chance),
            ("decrease", &decrease),
            ("crawl", &crawl),
            ("active", &active),
            ("rolls", &rolls),
            ("ext", &ext),
        ],
    );
    reply_legacy(inv, &msg)?;
    Ok(1)
}

fn cmd_version(plugin: &StopDropRoll, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let msg = plugin
        .i18n
        .get("cmd.version", &[("version", env!("CARGO_PKG_VERSION"))]);
    reply_legacy(inv, &msg)?;
    Ok(1)
}

fn reply_legacy(inv: &Invocation<'_>, text: &str) -> Result<()> {
    inv.reply(&Text::legacy(text))
}
