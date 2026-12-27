//! Commands and `gsit.*` permissions for `sitpose`:
//! `/sit` (`/gsit`), `/lay` (`/glay`), `/layback` (`/glayback`), `/bellyflop` (`/gbellyflop`),
//! `/spin` (`/gspin`), `/crawl` (`/gcrawl`), `/sittoggle`, `/crawltoggle`, `/psit`,
//! and `/sitpose` (`/sp`, `/gsitreload`, `/gsitrl`) `<reload|status|version>`.

use soulshale_plugin::abi::{BlockPos, Location, Uuid};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Invocation, Sender};

use crate::SitPose;
use crate::config::SeatOffset;
use crate::engine::{PoseKind, SessionKind, StartOutcome, player_world_name};
use crate::storage::ToggleKind;

/// Permission for `/sit` (`default: true`).
pub const PERM_SIT: &str = "sitpose.sit";
/// Permission for right-click sitting on blocks (`default: true`).
pub const PERM_SIT_CLICK: &str = "sitpose.sitclick";
/// Permission for toggling sit click-interactions (`default: true`).
pub const PERM_SIT_TOGGLE: &str = "sitpose.sittoggle";
/// Permission for `/lay` (`default: true`).
pub const PERM_LAY: &str = "sitpose.lay";
/// Permission for `/layback` (`default: true`).
pub const PERM_LAYBACK: &str = "sitpose.layback";
/// Permission for `/bellyflop` (`default: true`).
pub const PERM_BELLYFLOP: &str = "sitpose.bellyflop";
/// Permission for `/spin` (`default: true`).
pub const PERM_SPIN: &str = "sitpose.spin";
/// Permission for `/crawl` (`default: true`).
pub const PERM_CRAWL: &str = "sitpose.crawl";
/// Permission for toggling crawl double-sneak (`default: true`).
pub const PERM_CRAWL_TOGGLE: &str = "sitpose.crawltoggle";
/// Permission for `/psit` and clicking players (`default: true`).
pub const PERM_PLAYER_SIT: &str = "sitpose.playersit";
/// Permission for toggling player-sit click-interactions (`default: true`).
pub const PERM_PLAYER_SIT_TOGGLE: &str = "sitpose.playersittoggle";
/// Admin wildcard permission (`default: op`).
pub const PERM_ADMIN: &str = "sitpose.admin";
/// Permission for `/sitpose reload` / `/gsitreload` (`default: op`).
pub const PERM_RELOAD: &str = "sitpose.reload";

/// Registers all `sitpose.*` (and legacy `gsit.*` compat) permission nodes.
pub fn register_permissions(load: &mut Load<SitPose, soulshale_plugin::Concurrent>) -> Result<()> {
    for node in [
        PERM_SIT,
        PERM_SIT_CLICK,
        PERM_SIT_TOGGLE,
        PERM_LAY,
        PERM_LAYBACK,
        PERM_BELLYFLOP,
        PERM_SPIN,
        PERM_CRAWL,
        PERM_CRAWL_TOGGLE,
        PERM_PLAYER_SIT,
        PERM_PLAYER_SIT_TOGGLE,
        "gsit.sit",
        "gsit.sitclick",
        "gsit.sittoggle",
        "gsit.lay",
        "gsit.layback",
        "gsit.bellyflop",
        "gsit.spin",
        "gsit.crawl",
        "gsit.crawltoggle",
        "gsit.playersit",
        "gsit.playersittoggle",
    ] {
        load.permission(node, PermissionDefault::True)?;
    }
    for node in [PERM_ADMIN, PERM_RELOAD, "gsit.admin", "gsit.reload"] {
        load.permission(node, PermissionDefault::Op)?;
    }
    Ok(())
}

type Cmd = Command<SitPose, soulshale_plugin::Concurrent>;

/// Registers all SitPose commands matching GSit 3.5.1 `plugin.yml`.
pub fn register_commands(load: &mut Load<SitPose, soulshale_plugin::Concurrent>) -> Result<()> {
    for alias in ["sit", "gsit"] {
        load.command(
            Cmd::literal(alias)
                .executes(cmd_sit)
                .then(Cmd::literal("toggle").executes(cmd_sittoggle))
                .then(Cmd::literal("playertoggle").executes(cmd_psit_toggle)),
        )?;
    }
    for alias in ["lay", "glay"] {
        load.command(Cmd::literal(alias).executes(cmd_lay))?;
    }
    for alias in ["layback", "glayback"] {
        load.command(Cmd::literal(alias).executes(cmd_layback))?;
    }
    for alias in ["bellyflop", "gbellyflop"] {
        load.command(Cmd::literal(alias).executes(cmd_bellyflop))?;
    }
    for alias in ["spin", "gspin"] {
        load.command(Cmd::literal(alias).executes(cmd_spin))?;
    }
    for alias in ["crawl", "gcrawl"] {
        load.command(
            Cmd::literal(alias)
                .executes(cmd_crawl)
                .then(Cmd::literal("toggle").executes(cmd_crawltoggle)),
        )?;
    }
    load.command(Cmd::literal("sittoggle").executes(cmd_sittoggle))?;
    load.command(Cmd::literal("crawltoggle").executes(cmd_crawltoggle))?;
    load.command(
        Cmd::literal("psit")
            .executes(cmd_psit_toggle)
            .then(
                Cmd::argument("target", ArgType::Word).executes(|plugin, ctx, inv| {
                    let target_name = inv.string("target").unwrap_or_default();
                    cmd_psit_target(plugin, ctx, inv, target_name)
                }),
            ),
    )?;
    for reload_alias in ["gsitreload", "gsitrl"] {
        load.command(Cmd::literal(reload_alias).executes(cmd_reload))?;
    }
    for root in ["sp", "sitpose"] {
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

fn require_player(plugin: &SitPose, inv: &Invocation<'_>) -> Result<Option<Uuid>> {
    match inv.sender() {
        Sender::Player(p) => Ok(Some(p)),
        _ => {
            reply_legacy(inv, &plugin.engine.msg("command-sender-error"))?;
            Ok(None)
        }
    }
}

pub(crate) fn has_perm(player: Uuid, node: &str) -> bool {
    let p = Player::new(player);
    let legacy = node
        .strip_prefix("sitpose.")
        .map(|rest| format!("gsit.{rest}"));
    p.has_permission(PERM_ADMIN).unwrap_or(false)
        || p.has_permission("sitpose.*").unwrap_or(false)
        || p.has_permission("gsit.admin").unwrap_or(false)
        || p.has_permission("gsit.*").unwrap_or(false)
        || p.has_permission(node).unwrap_or(false)
        || legacy
            .as_deref()
            .is_some_and(|l| p.has_permission(l).unwrap_or(false))
}

fn cmd_sit(plugin: &SitPose, ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let Some(player) = require_player(plugin, inv)? else {
        return Ok(0);
    };
    if !has_perm(player, PERM_SIT) {
        reply_legacy(inv, &plugin.engine.msg("command-permission-error"))?;
        return Ok(0);
    }
    if plugin.engine.is_sitting(player) {
        let _ = plugin.engine.end_session_live(ctx, player);
        return Ok(1);
    }

    let world_name = player_world_name(player);
    let cfg = plugin.engine.config();
    if !cfg.is_world_allowed(&world_name) {
        reply_legacy(inv, &plugin.engine.msg("action-sit-world-error"))?;
        return Ok(0);
    }

    let origin = ctx.entity(player).location().ok();
    let (block, seat_entity) = if let Some(loc) = &origin {
        let bp = BlockPos {
            x: loc.pos.x.floor() as i32,
            y: loc.pos.y.floor() as i32,
            z: loc.pos.z.floor() as i32,
        };
        let seat_pos = SeatOffset {
            x: if cfg.center_block {
                f64::from(bp.x) + 0.5
            } else {
                loc.pos.x
            },
            y: loc.pos.y,
            z: if cfg.center_block {
                f64::from(bp.z) + 0.5
            } else {
                loc.pos.z
            },
        };
        let seat = plugin
            .engine
            .try_spawn_and_mount_seat(ctx, loc.world, player, seat_pos, loc.yaw);
        (Some(bp), seat)
    } else {
        (None, None)
    };

    match plugin.engine.start_session(
        player,
        &world_name,
        SessionKind::Sit { block, seat_entity },
        origin,
    ) {
        StartOutcome::Started | StartOutcome::EndedPrevious => {
            if cfg.custom_message {
                let _ = Player::new(player)
                    .action_bar(Text::legacy(&plugin.engine.msg("action-sit-info")));
            }
            Ok(1)
        }
        StartOutcome::WorldBlocked => {
            if let Some(seat) = seat_entity {
                let _ = ctx.entity(seat).remove();
            }
            reply_legacy(inv, &plugin.engine.msg("action-sit-world-error"))?;
            Ok(0)
        }
        StartOutcome::BlockOccupied => {
            if let Some(seat) = seat_entity {
                let _ = ctx.entity(seat).remove();
            }
            reply_legacy(inv, &plugin.engine.msg("action-sit-kick-error"))?;
            Ok(0)
        }
        StartOutcome::StackLimitReached => Ok(0),
    }
}

fn cmd_lay(plugin: &SitPose, ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    start_pose_command(plugin, ctx, inv, PoseKind::Lay, PERM_LAY)
}

fn cmd_layback(plugin: &SitPose, ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    start_pose_command(plugin, ctx, inv, PoseKind::LayBack, PERM_LAYBACK)
}

fn cmd_bellyflop(plugin: &SitPose, ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    start_pose_command(plugin, ctx, inv, PoseKind::Bellyflop, PERM_BELLYFLOP)
}

fn cmd_spin(plugin: &SitPose, ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    start_pose_command(plugin, ctx, inv, PoseKind::Spin, PERM_SPIN)
}

fn start_pose_command(
    plugin: &SitPose,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    pose: PoseKind,
    perm: &str,
) -> Result<i32> {
    let Some(player) = require_player(plugin, inv)? else {
        return Ok(0);
    };
    if !has_perm(player, perm) {
        reply_legacy(inv, &plugin.engine.msg("command-permission-error"))?;
        return Ok(0);
    }
    if let Some(existing) = plugin.engine.get_session(player)
        && matches!(existing.kind, SessionKind::Pose { pose: p, .. } if p == pose)
    {
        let _ = plugin.engine.end_session_live(ctx, player);
        return Ok(1);
    }

    let world_name = player_world_name(player);
    let cfg = plugin.engine.config();
    if !cfg.is_world_allowed(&world_name) {
        reply_legacy(inv, &plugin.engine.msg("action-pose-world-error"))?;
        return Ok(0);
    }
    let origin = ctx.entity(player).location().ok();
    let (block, seat_entity) = if let Some(loc) = &origin {
        let bp = BlockPos {
            x: loc.pos.x.floor() as i32,
            y: loc.pos.y.floor() as i32,
            z: loc.pos.z.floor() as i32,
        };
        let seat_pos = SeatOffset {
            x: if cfg.center_block {
                f64::from(bp.x) + 0.5
            } else {
                loc.pos.x
            },
            y: loc.pos.y,
            z: if cfg.center_block {
                f64::from(bp.z) + 0.5
            } else {
                loc.pos.z
            },
        };
        let seat = plugin
            .engine
            .try_spawn_and_mount_seat(ctx, loc.world, player, seat_pos, loc.yaw);
        (Some(bp), seat)
    } else {
        (None, None)
    };

    match plugin.engine.start_session(
        player,
        &world_name,
        SessionKind::Pose {
            pose,
            block,
            seat_entity,
        },
        origin,
    ) {
        StartOutcome::Started | StartOutcome::EndedPrevious => {
            plugin
                .engine
                .apply_player_pose(ctx, player, pose.protocol_pose_id());
            if cfg.custom_message {
                let _ = Player::new(player)
                    .action_bar(Text::legacy(&plugin.engine.msg("action-pose-info")));
            }
            Ok(1)
        }
        StartOutcome::WorldBlocked => {
            if let Some(seat) = seat_entity {
                let _ = ctx.entity(seat).remove();
            }
            reply_legacy(inv, &plugin.engine.msg("action-pose-world-error"))?;
            Ok(0)
        }
        StartOutcome::BlockOccupied => {
            if let Some(seat) = seat_entity {
                let _ = ctx.entity(seat).remove();
            }
            reply_legacy(inv, &plugin.engine.msg("action-pose-kick-error"))?;
            Ok(0)
        }
        StartOutcome::StackLimitReached => Ok(0),
    }
}

fn cmd_crawl(plugin: &SitPose, ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let Some(player) = require_player(plugin, inv)? else {
        return Ok(0);
    };
    if !has_perm(player, PERM_CRAWL) {
        reply_legacy(inv, &plugin.engine.msg("command-permission-error"))?;
        return Ok(0);
    }
    if plugin.engine.is_crawling(player) {
        let _ = plugin.engine.end_session_live(ctx, player);
        return Ok(1);
    }
    let world_name = player_world_name(player);
    let cfg = plugin.engine.config();
    if !cfg.is_world_allowed(&world_name) {
        reply_legacy(inv, &plugin.engine.msg("action-crawl-world-error"))?;
        return Ok(0);
    }
    let origin: Option<Location> = ctx.entity(player).location().ok();
    match plugin.engine.start_session(
        player,
        &world_name,
        SessionKind::Crawl { marker_block: None },
        origin,
    ) {
        StartOutcome::Started | StartOutcome::EndedPrevious => {
            plugin.engine.apply_player_pose(ctx, player, 3);
            if cfg.custom_message {
                let _ = Player::new(player)
                    .action_bar(Text::legacy(&plugin.engine.msg("action-crawl-info")));
            }
            Ok(1)
        }
        _ => {
            reply_legacy(inv, &plugin.engine.msg("action-crawl-world-error"))?;
            Ok(0)
        }
    }
}

fn cmd_sittoggle(plugin: &SitPose, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let Some(player) = require_player(plugin, inv)? else {
        return Ok(0);
    };
    if !has_perm(player, PERM_SIT_CLICK) {
        reply_legacy(inv, &plugin.engine.msg("command-permission-error"))?;
        return Ok(0);
    }
    let enabled = plugin.engine.flip_toggle(ToggleKind::Sit, player);
    let key = if enabled {
        "command-gsit-toggle-on"
    } else {
        "command-gsit-toggle-off"
    };
    reply_legacy(inv, &plugin.engine.msg(key))?;
    Ok(1)
}

fn cmd_crawltoggle(plugin: &SitPose, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let Some(player) = require_player(plugin, inv)? else {
        return Ok(0);
    };
    if !has_perm(player, PERM_CRAWL) {
        reply_legacy(inv, &plugin.engine.msg("command-permission-error"))?;
        return Ok(0);
    }
    let enabled = plugin.engine.flip_toggle(ToggleKind::Crawl, player);
    let key = if enabled {
        "command-gcrawl-toggle-on"
    } else {
        "command-gcrawl-toggle-off"
    };
    reply_legacy(inv, &plugin.engine.msg(key))?;
    Ok(1)
}

fn cmd_psit_toggle(plugin: &SitPose, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let Some(player) = require_player(plugin, inv)? else {
        return Ok(0);
    };
    if !has_perm(player, PERM_PLAYER_SIT) {
        reply_legacy(inv, &plugin.engine.msg("command-permission-error"))?;
        return Ok(0);
    }
    let enabled = plugin.engine.flip_toggle(ToggleKind::PlayerSit, player);
    let key = if enabled {
        "command-gsit-playertoggle-on"
    } else {
        "command-gsit-playertoggle-off"
    };
    reply_legacy(inv, &plugin.engine.msg(key))?;
    Ok(1)
}

fn cmd_psit_target(
    plugin: &SitPose,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    target_name: &str,
) -> Result<i32> {
    let Some(player) = require_player(plugin, inv)? else {
        return Ok(0);
    };
    if !has_perm(player, PERM_PLAYER_SIT) {
        reply_legacy(inv, &plugin.engine.msg("command-permission-error"))?;
        return Ok(0);
    }
    let target = Player::find(target_name)
        .ok()
        .map(|p| p.uuid())
        .filter(|u| u.to_u128() != player.to_u128());
    let Some(host) = target else {
        reply_legacy(inv, &plugin.engine.msg("action-sit-location-error"))?;
        return Ok(0);
    };
    let world_name = player_world_name(player);
    let cfg = plugin.engine.config();
    let origin = ctx.entity(player).location().ok();
    match plugin
        .engine
        .start_session(player, &world_name, SessionKind::PlayerSit { host }, origin)
    {
        StartOutcome::Started | StartOutcome::EndedPrevious => {
            let _ = ctx.entity(player).mount(host);
            if cfg.custom_message {
                let _ = Player::new(player)
                    .action_bar(Text::legacy(&plugin.engine.msg("action-playersit-info")));
            }
            Ok(1)
        }
        StartOutcome::WorldBlocked => {
            reply_legacy(inv, &plugin.engine.msg("action-sit-world-error"))?;
            Ok(0)
        }
        _ => Ok(0),
    }
}

fn cmd_reload(plugin: &SitPose, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    if let Sender::Player(p) = inv.sender()
        && !has_perm(p, PERM_RELOAD)
    {
        reply_legacy(inv, &plugin.engine.msg("command-permission-error"))?;
        return Ok(0);
    }
    let warns = plugin.engine.reload();
    for w in warns {
        soulshale_plugin::warn!("sitpose: reload warning: {w}");
    }
    reply_legacy(inv, &plugin.engine.msg("plugin-reload"))?;
    Ok(1)
}

fn send_status(plugin: &SitPose, inv: &Invocation<'_>) -> Result<i32> {
    let stats = plugin.engine.stats();
    let msg = format!(
        "&7[&6SitPose&7]&a Active: &f{} &7(sit: &b{}&7, pose: &b{}&7, crawl: &b{}&7)",
        stats.total, stats.sitting, stats.posing, stats.crawling
    );
    reply_legacy(inv, &msg)?;
    Ok(1)
}

fn cmd_version(plugin: &SitPose, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let msg = format!(
        "&7[&6SitPose&7]&a SitPose &f{} &7(GSit 3.5.1 parity, service: &b{}&7)",
        env!("CARGO_PKG_VERSION"),
        crate::service::SERVICE_SITPOSE_V1
    );
    let _ = plugin;
    reply_legacy(inv, &msg)?;
    Ok(1)
}

fn reply_legacy(inv: &Invocation<'_>, text: &str) -> Result<()> {
    inv.reply(&Text::legacy(text))
}
