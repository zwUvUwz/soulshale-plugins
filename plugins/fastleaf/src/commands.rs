//! Commands and `rhleafdecay.*` permissions for `fastleaf`.

use soulshale_plugin::abi::Uuid;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Invocation, Sender};

use crate::FastLeaf;

/// Admin permission (`default: op`).
pub const PERM_ADMIN: &str = "rhleafdecay.admin";
/// Reload permission (`default: op`).
pub const PERM_RELOAD: &str = "rhleafdecay.reload";

/// Registers all `rhleafdecay.*` permission nodes.
pub fn register_permissions(load: &mut Load<FastLeaf, soulshale_plugin::Concurrent>) -> Result<()> {
    load.permission(PERM_ADMIN, PermissionDefault::Op)?;
    load.permission(PERM_RELOAD, PermissionDefault::Op)?;
    Ok(())
}

/// Registers metadata for all `rhleafdecay.*` permission nodes with `permcore`.
pub fn register_perm_meta() {
    use abi_support::perms::register_perm_meta as reg;
    reg(PERM_ADMIN, "Toàn quyền quản trị FastLeaf", "Full FastLeaf administrator access", "/fl", 2);
    reg(PERM_RELOAD, "Tải lại cấu hình FastLeaf", "Reload FastLeaf config", "/fl", 2);
}

type Cmd = Command<FastLeaf, soulshale_plugin::Concurrent>;

/// Registers `/fl` and `/fastleaf` with `reload`, `status`, and `version` subcommands.
pub fn register_commands(load: &mut Load<FastLeaf, soulshale_plugin::Concurrent>) -> Result<()> {
    for root in ["fl", "fastleaf"] {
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

fn has_perm(sender: Sender, node: &str) -> bool {
    match sender {
        Sender::Player(uuid) => has_player_perm(uuid, node),
        Sender::Console | Sender::Entity(_) | Sender::CommandBlock(_, _) | _ => true,
    }
}

fn has_player_perm(player: Uuid, node: &str) -> bool {
    let p = Player::new(player);
    p.has_permission(PERM_ADMIN).unwrap_or(false) || p.has_permission(node).unwrap_or(false)
}

fn cmd_reload(plugin: &FastLeaf, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    if !has_perm(inv.sender(), PERM_RELOAD) {
        let _ = inv.reply(&Text::legacy_section(&plugin.i18n.raw("errors.no_perm_reload")));
        return Ok(0);
    }

    let warning = plugin.reload_config();
    let cfg = plugin.config();
    if let Some(w) = warning {
        let _ = inv.reply(&Text::legacy_section(
            &plugin.i18n.get("cmd.reload.warning", &[("warning", &w)]),
        ));
    } else {
        let mode = cfg.mode.as_raw().to_string();
        let break_ticks = cfg.ticks.break_ticks.to_string();
        let check_ticks = cfg.ticks.check_ticks.to_string();
        let drops = cfg.features.drops.to_string();
        let particles = cfg.features.particles.to_string();
        let sounds = cfg.features.sounds.to_string();
        let _ = inv.reply(&Text::legacy_section(&plugin.i18n.get(
            "cmd.reload.ok",
            &[
                ("mode", &mode),
                ("mode_name", cfg.mode.as_str()),
                ("break_ticks", &break_ticks),
                ("check_ticks", &check_ticks),
                ("drops", &drops),
                ("particles", &particles),
                ("sounds", &sounds),
            ],
        )));
    }
    Ok(1)
}

fn send_status(plugin: &FastLeaf, inv: &Invocation<'_>) -> Result<i32> {
    if !has_perm(inv.sender(), PERM_ADMIN) {
        let _ = inv.reply(&Text::legacy_section(&plugin.i18n.raw("errors.no_perm_status")));
        return Ok(0);
    }

    let cfg = plugin.config();
    let (pending_checks, pending_breaks) = plugin.queue_lengths();
    let decayed = plugin.decayed_total().to_string();
    let mode = cfg.mode.as_raw().to_string();
    let break_ticks = cfg.ticks.break_ticks.to_string();
    let check_ticks = cfg.ticks.check_ticks.to_string();
    let drops = cfg.features.drops.to_string();
    let particles = cfg.features.particles.to_string();
    let sounds = cfg.features.sounds.to_string();
    let whitelist = cfg.filters.whitelist.len().to_string();
    let blacklist = cfg.filters.blacklist.len().to_string();
    let checks = pending_checks.to_string();
    let breaks = pending_breaks.to_string();
    let _ = inv.reply(&Text::legacy_section(&plugin.i18n.get(
        "cmd.status",
        &[
            ("version", env!("CARGO_PKG_VERSION")),
            ("mode", &mode),
            ("mode_name", cfg.mode.as_str()),
            ("break_ticks", &break_ticks),
            ("check_ticks", &check_ticks),
            ("drops", &drops),
            ("particles", &particles),
            ("sounds", &sounds),
            ("whitelist", &whitelist),
            ("blacklist", &blacklist),
            ("checks", &checks),
            ("breaks", &breaks),
            ("decayed", &decayed),
        ],
    )));
    Ok(1)
}

fn cmd_version(plugin: &FastLeaf, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let _ = inv.reply(&Text::legacy_section(&plugin.i18n.get(
        "cmd.version",
        &[("version", env!("CARGO_PKG_VERSION"))],
    )));
    Ok(1)
}
