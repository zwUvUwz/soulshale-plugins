//! Commands and `creeperguard.*` permissions for `blastheal`.

use soulshale_plugin::abi::Uuid;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Invocation, Sender};

use crate::BlastHeal;

/// Admin permission (`default: op`).
pub const PERM_ADMIN: &str = "creeperguard.admin";
/// Reload permission (`default: op`).
pub const PERM_RELOAD: &str = "creeperguard.reload";

/// Registers all `creeperguard.*` permission nodes.
pub fn register_permissions(load: &mut Load<BlastHeal, soulshale_plugin::Concurrent>) -> Result<()> {
    load.permission(PERM_ADMIN, PermissionDefault::Op)?;
    load.permission(PERM_RELOAD, PermissionDefault::Op)?;
    Ok(())
}

/// Registers metadata for all `creeperguard.*` permission nodes with `permcore`.
pub fn register_perm_meta() {
    use abi_support::perms::register_perm_meta as reg;
    reg(PERM_ADMIN, "Toàn quyền quản trị BlastHeal", "Full BlastHeal administrator access", "/bh", 2);
    reg(PERM_RELOAD, "Tải lại cấu hình BlastHeal", "Reload BlastHeal config", "/bh", 2);
}

type Cmd = Command<BlastHeal, soulshale_plugin::Concurrent>;

/// Registers `/bh`, `/blastheal`, `/creeperguard`, and `/cg` with `on`, `off`, `toggle`, `reload`, `status`, and `version`.
pub fn register_commands(load: &mut Load<BlastHeal, soulshale_plugin::Concurrent>) -> Result<()> {
    for root in ["bh", "blastheal", "creeperguard", "cg"] {
        load.command(
            Cmd::literal(root)
                .executes(|plugin, _ctx, inv| send_status(plugin, inv))
                .then(Cmd::literal("on").executes(|plugin, _ctx, inv| cmd_set_enabled(plugin, inv, true)))
                .then(Cmd::literal("off").executes(|plugin, _ctx, inv| cmd_set_enabled(plugin, inv, false)))
                .then(Cmd::literal("toggle").executes(cmd_toggle))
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

fn cmd_set_enabled(plugin: &BlastHeal, inv: &Invocation<'_>, enabled: bool) -> Result<i32> {
    if !has_perm(inv.sender(), PERM_ADMIN) {
        let _ = inv.reply(&Text::legacy_section(&plugin.i18n.raw("errors.no_perm_status")));
        return Ok(0);
    }
    plugin.set_enabled(enabled);
    let key = if enabled { "cmd.toggle.on" } else { "cmd.toggle.off" };
    let _ = inv.reply(&Text::legacy_section(&plugin.i18n.raw(key)));
    Ok(1)
}

fn cmd_toggle(plugin: &BlastHeal, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    if !has_perm(inv.sender(), PERM_ADMIN) {
        let _ = inv.reply(&Text::legacy_section(&plugin.i18n.raw("errors.no_perm_status")));
        return Ok(0);
    }
    let enabled = plugin.toggle_enabled();
    let key = if enabled { "cmd.toggle.on" } else { "cmd.toggle.off" };
    let _ = inv.reply(&Text::legacy_section(&plugin.i18n.raw(key)));
    Ok(1)
}

fn cmd_reload(plugin: &BlastHeal, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    if !has_perm(inv.sender(), PERM_RELOAD) {
        let _ = inv.reply(&Text::legacy_section(&plugin.i18n.raw("errors.no_perm_reload")));
        return Ok(0);
    }
    let warning = plugin.reload_config();
    if let Some(w) = warning {
        let _ = inv.reply(&Text::legacy_section(
            &plugin.i18n.get("cmd.reload.warning", &[("warning", &w)]),
        ));
    } else {
        let cfg = plugin.config();
        let enabled = cfg.creeperguard_enabled.to_string();
        let creeper = cfg.creeper_enabled.to_string();
        let tnt = cfg.tnt_enabled.to_string();
        let wither = cfg.wither_enabled.to_string();
        let ghast = cfg.ghast_enabled.to_string();
        let _ = inv.reply(&Text::legacy_section(&plugin.i18n.get(
            "cmd.reload.ok",
            &[
                ("enabled", &enabled),
                ("creeper", &creeper),
                ("tnt", &tnt),
                ("wither", &wither),
                ("ghast", &ghast),
            ],
        )));
    }
    Ok(1)
}

fn send_status(plugin: &BlastHeal, inv: &Invocation<'_>) -> Result<i32> {
    if !has_perm(inv.sender(), PERM_ADMIN) {
        let _ = inv.reply(&Text::legacy_section(&plugin.i18n.raw("errors.no_perm_status")));
        return Ok(0);
    }
    let cfg = plugin.config();
    let enabled = cfg.creeperguard_enabled.to_string();
    let metrics = cfg.metrics.to_string();
    let creeper = cfg.creeper_enabled.to_string();
    let tnt = cfg.tnt_enabled.to_string();
    let wither = cfg.wither_enabled.to_string();
    let ghast = cfg.ghast_enabled.to_string();
    let queued = plugin.pending_count().to_string();
    let restored = plugin.restored_total().to_string();
    let explosions = plugin.explosions_healed().to_string();
    let _ = inv.reply(&Text::legacy_section(&plugin.i18n.get(
        "cmd.status",
        &[
            ("version", env!("CARGO_PKG_VERSION")),
            ("enabled", &enabled),
            ("metrics", &metrics),
            ("creeper", &creeper),
            ("tnt", &tnt),
            ("wither", &wither),
            ("ghast", &ghast),
            ("queued", &queued),
            ("explosions", &explosions),
            ("restored", &restored),
        ],
    )));
    Ok(1)
}

fn cmd_version(plugin: &BlastHeal, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let _ = inv.reply(&Text::legacy_section(&plugin.i18n.get(
        "cmd.version",
        &[("version", env!("CARGO_PKG_VERSION"))],
    )));
    Ok(1)
}
