//! Commands and permissions for `wildrtp-addons`:
//! - `/rtpa` (`/betterrtpaddons`, `/rtpaddons`):
//!   - `list`
//!   - `info`
//!   - `reload`
//!   - `portals <list|create|remove|loc1|loc2>`
//!   - `logger [player] [limit]`
//!   - `flashback`
//!   - `magicstick [player]` (and `magicstick give [player]`)
//!   - `version`

use std::sync::Arc;

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Invocation, Sender};

use crate::WildRtp;
use crate::addons::error::AddonsError;
use crate::addons::locale::render_text;
use crate::addons::storage::StoredLocation;
use crate::addons::{
    PERM_ADMIN, PERM_MAGICSTICK, PERM_WILDCARD, build_magic_stick_item, now_epoch_ms,
    spawn_portal_preview, std_uuid, teleport_player_to_stored, world_name_from_handle,
};

/// Permission node for portal management commands.
pub const PERM_PORTALS: &str = "wildrtp.addons.portals";
/// Legacy BetterRTPAddons 1.8.10 singular permission alias for portals.
pub const PERM_PORTALS_LEGACY: &str = "wildrtp.addon.portals";
/// Permission node for `/rtpa flashback`.
pub const PERM_FLASHBACK: &str = "wildrtp.addons.flashback";

/// All permission nodes registered by `wildrtp-addons`.
pub const ALL_PERMISSIONS: [(&str, PermissionDefault); 6] = [
    (PERM_WILDCARD, PermissionDefault::Op),
    (PERM_ADMIN, PermissionDefault::Op),
    (PERM_PORTALS, PermissionDefault::Op),
    (PERM_PORTALS_LEGACY, PermissionDefault::Op),
    (PERM_FLASHBACK, PermissionDefault::True),
    (PERM_MAGICSTICK, PermissionDefault::True),
];

/// Registers all permission nodes with the Soulshale host.
pub fn register_permissions(
    load: &mut Load<WildRtp, soulshale_plugin::Concurrent>,
) -> Result<()> {
    for (node, default) in ALL_PERMISSIONS {
        load.permission(node, default)?;
    }
    Ok(())
}

/// Registers `/wrtpa`, `/wildrtpaddons`, `/rtpa`, and `/rtpaddons` command trees.
pub fn register_commands(
    load: &mut Load<WildRtp, soulshale_plugin::Concurrent>,
) -> Result<()> {
    type Cmd = Command<WildRtp, soulshale_plugin::Concurrent>;

    for alias in ["wrtpa", "wildrtpaddons", "rtpa", "rtpaddons"] {
        load.command(
            Cmd::literal(alias)
                .executes(|plugin, _ctx, inv| handle_help(plugin, inv))
                .then(Cmd::literal("help").executes(|plugin, _ctx, inv| handle_help(plugin, inv)))
                .then(Cmd::literal("list").executes(|plugin, _ctx, inv| handle_list(plugin, inv)))
                .then(Cmd::literal("info").executes(|plugin, _ctx, inv| handle_info(plugin, inv)))
                .then(
                    Cmd::literal("reload")
                        .executes(|plugin, _ctx, inv| handle_reload(plugin, inv)),
                )
                .then(
                    Cmd::literal("version")
                        .executes(|plugin, _ctx, inv| handle_version(plugin, inv)),
                )
                .then(
                    Cmd::literal("flashback")
                        .executes(|plugin, _ctx, inv| handle_flashback(plugin, inv)),
                )
                .then(
                    Cmd::literal("logger")
                        .executes(|plugin, _ctx, inv| handle_logger(plugin, inv, None, 10))
                        .then(
                            Cmd::argument("args", ArgType::GreedyString).executes(
                                |plugin, _ctx, inv| {
                                    let raw = inv.string("args").unwrap_or("");
                                    let (player, limit) = parse_logger_args(raw);
                                    handle_logger(plugin, inv, player.as_deref(), limit)
                                },
                            ),
                        ),
                )
                .then(
                    Cmd::literal("magicstick")
                        .executes(|plugin, ctx, inv| handle_magicstick(plugin, ctx, inv, None))
                        .then(
                            Cmd::argument("args", ArgType::GreedyString).executes(
                                |plugin, ctx, inv| {
                                    let raw = inv.string("args").unwrap_or("");
                                    let target = parse_magicstick_target(raw);
                                    handle_magicstick(plugin, ctx, inv, target.as_deref())
                                },
                            ),
                        ),
                )
                .then(
                    Cmd::literal("portals")
                        .executes(|plugin, _ctx, inv| handle_portals_usage(plugin, inv))
                        .then(
                            Cmd::literal("list")
                                .executes(|plugin, _ctx, inv| handle_portals_list(plugin, inv)),
                        )
                        .then(
                            Cmd::literal("loc1")
                                .executes(|plugin, _ctx, inv| handle_portals_loc(plugin, inv, 1)),
                        )
                        .then(
                            Cmd::literal("loc2")
                                .executes(|plugin, _ctx, inv| handle_portals_loc(plugin, inv, 2)),
                        )
                        .then(
                            Cmd::literal("create")
                                .executes(|plugin, _ctx, inv| {
                                    let rt = plugin.addons().runtime();
                                    inv.reply(&rt.locale.text("Portals.Created.Name", &[]))?;
                                    Ok(0)
                                })
                                .then(
                                    Cmd::argument("args", ArgType::GreedyString).executes(
                                        |plugin, _ctx, inv| handle_portals_create(plugin, inv),
                                    ),
                                ),
                        )
                        .then(
                            Cmd::literal("remove")
                                .executes(|plugin, _ctx, inv| {
                                    let rt = plugin.addons().runtime();
                                    inv.reply(
                                        &rt.locale
                                            .text("Portals.Usage.Remove", &[("command", "rtpa")]),
                                    )?;
                                    Ok(0)
                                })
                                .then(
                                    Cmd::argument("name", ArgType::Word).executes(
                                        |plugin, _ctx, inv| handle_portals_remove(plugin, inv),
                                    ),
                                ),
                        ),
                ),
        )?;
    }

    Ok(())
}

/// Parses optional `[player] [limit]` arguments for `/rtpa logger`.
pub fn parse_logger_args(raw: &str) -> (Option<String>, usize) {
    let parts: Vec<&str> = raw.split_whitespace().collect();
    match parts.as_slice() {
        [] => (None, 10),
        [one] => {
            if let Ok(limit) = one.parse::<usize>() {
                (None, limit.clamp(1, 50))
            } else {
                (Some((*one).to_owned()), 10)
            }
        }
        [first, second, ..] => {
            let limit = second.parse::<usize>().unwrap_or(10).clamp(1, 50);
            (Some((*first).to_owned()), limit)
        }
    }
}

/// Parses optional `[give] [player]` arguments for `/rtpa magicstick`.
pub fn parse_magicstick_target(raw: &str) -> Option<String> {
    let parts: Vec<&str> = raw.split_whitespace().collect();
    match parts.as_slice() {
        [] => None,
        [first] if first.eq_ignore_ascii_case("give") => None,
        [first] => Some((*first).to_owned()),
        [first, second, ..] if first.eq_ignore_ascii_case("give") => Some((*second).to_owned()),
        [first, ..] => Some((*first).to_owned()),
    }
}

fn sender_has_any(inv: &Invocation<'_>, perms: &[&str]) -> bool {
    match inv.sender() {
        Sender::Player(raw_uuid) => {
            let player = Player::new(raw_uuid);
            perms
                .iter()
                .any(|node| player.has_permission(node).unwrap_or(false))
        }
        Sender::Console => true,
        _ => false,
    }
}

fn require_perm(inv: &Invocation<'_>, perms: &[&str]) -> Result<bool> {
    if sender_has_any(inv, perms) {
        return Ok(true);
    }
    inv.reply(&render_text(
        "&cYou do not have permission to execute this command.",
    ))?;
    Ok(false)
}

fn handle_help(plugin: &WildRtp, inv: &Invocation<'_>) -> Result<i32> {
    let rt = plugin.addons().runtime();
    inv.reply(&rt.locale.text("Addons.List.Prefix", &[]))?;
    inv.reply(&rt.locale.text("Help.Addons", &[("command", "rtpa")]))?;
    inv.reply(&rt.locale.text("Help.Portals", &[("command", "rtpa")]))?;
    inv.reply(&rt.locale.text("Help.MagicStick", &[("command", "rtpa")]))?;
    inv.reply(&render_text(
        " &7- &e/rtpa logger [player] [limit] &7- View recent RTP log records",
    ))?;
    inv.reply(&render_text(
        " &7- &e/rtpa flashback &7- Return to your pre-RTP flashback location (/rtp back)",
    ))?;
    Ok(1)
}

fn handle_list(plugin: &WildRtp, inv: &Invocation<'_>) -> Result<i32> {
    let rt = plugin.addons().runtime();
    inv.reply(&rt.locale.text("Addons.List.Prefix", &[]))?;
    for (name, enabled) in rt.config.addon_statuses() {
        let key = if enabled {
            "Addons.List.Enabled"
        } else {
            "Addons.List.Disabled"
        };
        inv.reply(&rt.locale.text(key, &[("addon", name)]))?;
    }
    Ok(1)
}

fn handle_info(plugin: &WildRtp, inv: &Invocation<'_>) -> Result<i32> {
    let rt = plugin.addons().runtime();
    let portals_count = plugin.addons().portals().len();
    let logs_count = plugin.addons().logger_db().count().unwrap_or(0);
    let flashbacks_count = plugin.addons().flashback().active_count();
    let enabled_names: Vec<&str> = rt
        .config
        .addon_statuses()
        .into_iter()
        .filter_map(|(n, on)| on.then_some(n))
        .collect();

    let msg = format!(
        "&6&lWildRtp Addons &7v{} &8(Integrated In-Process)\n\
         &7Enabled Addons ({}): &f{}\n\
         &7Portals: &b{portals_count} &8| &7Logged RTPs: &b{logs_count} &8| &7Active Flashbacks: &b{flashbacks_count}\n\
         &7Config Dir: &e{}",
        env!("CARGO_PKG_VERSION"),
        enabled_names.len(),
        if enabled_names.is_empty() {
            "none".to_owned()
        } else {
            enabled_names.join(", ")
        },
        rt.addons_dir.display(),
    );
    inv.reply(&render_text(&msg))?;
    Ok(1)
}

fn handle_reload(plugin: &WildRtp, inv: &Invocation<'_>) -> Result<i32> {
    if !require_perm(inv, &[PERM_WILDCARD, PERM_ADMIN])? {
        return Ok(0);
    }
    let fresh = plugin.reload_addons();
    let portals_loaded = plugin.addons().portals().len();
    if let Some(ref warn) = fresh.load_warning {
        inv.reply(&render_text(&format!("&eWarning: {warn}")))?;
    }
    inv.reply(&render_text(&format!(
        "&aWildRtp Addons reloaded! &7(lang={}, portals={})",
        fresh.locale.language_file(),
        portals_loaded,
    )))?;
    Ok(1)
}

fn handle_version(_plugin: &WildRtp, inv: &Invocation<'_>) -> Result<i32> {
    inv.reply(&render_text(&format!(
        "&6WildRtp &fv{} &7(Integrated Addons, Soulshale API 1.3, zero ProtocolLib)",
        env!("CARGO_PKG_VERSION"),
    )))?;
    Ok(1)
}

/// Immediately returns a player to their active Flashback origin (shared by `/rtp back`, `/rtpa flashback`, and `/rtp gui`).
pub fn execute_flashback_return(plugin: &WildRtp, raw_uuid: Uuid) -> bool {
    let rt = plugin.addons().runtime();
    let player = Player::new(raw_uuid);
    if !rt.config.flashback.enabled {
        let _ = player.send(render_text("&cThe Flashback addon is currently disabled."));
        return false;
    }
    let uuid = std_uuid(raw_uuid);
    let Some(entry) = plugin.addons().flashback().take(uuid) else {
        let _ = player.send(render_text(
            "&7You do not have an active flashback location to return to.",
        ));
        return false;
    };
    let rem = entry
        .expires_at_ms
        .saturating_sub(now_epoch_ms())
        .max(0)
        / 1_000;
    match teleport_player_to_stored(uuid, &entry.origin) {
        Ok(()) => {
            let _ = player.send(rt.locale.text("Flashback.Warning", &[]));
            if rem > 0 {
                let _ = player.send(render_text(&format!(
                    "&7Returned early ({rem}s remained) to &e{}&7.",
                    entry.origin.display_short()
                )));
            }
            true
        }
        Err(e) => {
            let _ = player.send(render_text(&format!(
                "&cFailed to return to {}: {e}",
                entry.origin.display_short()
            )));
            false
        }
    }
}

fn handle_flashback(plugin: &WildRtp, inv: &Invocation<'_>) -> Result<i32> {
    if !require_perm(inv, &[PERM_WILDCARD, PERM_ADMIN, PERM_FLASHBACK])? {
        return Ok(0);
    }
    let Sender::Player(raw_uuid) = inv.sender() else {
        inv.reply(&render_text("&cOnly online players can use flashback."))?;
        return Ok(0);
    };
    Ok(i32::from(execute_flashback_return(plugin, raw_uuid)))
}

fn handle_logger(
    plugin: &WildRtp,
    inv: &Invocation<'_>,
    player_filter: Option<&str>,
    limit: usize,
) -> Result<i32> {
    if !require_perm(inv, &[PERM_WILDCARD, PERM_ADMIN])? {
        return Ok(0);
    }
    match plugin.addons().logger_db().recent_logs(player_filter, limit) {
        Ok(rows) if rows.is_empty() => {
            inv.reply(&render_text("&7No RTP log entries found."))?;
            Ok(1)
        }
        Ok(rows) => {
            let header = match player_filter {
                Some(p) => format!(
                    "&e&m-----&6&l WildRtpAddons &8| Logger ({p}, latest {}) &e&m-----",
                    rows.len()
                ),
                None => format!(
                    "&e&m-----&6&l WildRtpAddons &8| Logger (latest {}) &e&m-----",
                    rows.len()
                ),
            };
            inv.reply(&render_text(&header))?;
            for row in rows {
                let line = format!(
                    " &7#{} &e{} &8| &7{} &f-> &a{}",
                    row.log_id, row.name, row.location_from, row.location_to
                );
                inv.reply(&render_text(&line))?;
            }
            Ok(1)
        }
        Err(e) => {
            inv.reply(&render_text(&format!("&cFailed to read logger DB: {e}")))?;
            Ok(0)
        }
    }
}

fn handle_magicstick(
    plugin: &WildRtp,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    target_name: Option<&str>,
) -> Result<i32> {
    let rt = plugin.addons().runtime();
    let is_admin = sender_has_any(inv, &[PERM_WILDCARD, PERM_ADMIN]);
    let is_self_allowed = sender_has_any(inv, &[PERM_WILDCARD, PERM_ADMIN, PERM_MAGICSTICK]);

    let (target_uuid, display_name) = match (inv.sender(), target_name) {
        (Sender::Player(raw_uuid), None) => {
            if !is_self_allowed {
                inv.reply(&render_text(
                    "&cYou do not have permission to receive a Magic Stick.",
                ))?;
                return Ok(0);
            }
            let name = Player::new(raw_uuid)
                .name()
                .unwrap_or_else(|_| std_uuid(raw_uuid).hyphenated().to_string());
            (raw_uuid, name)
        }
        (_, Some(name)) => {
            if !is_admin {
                inv.reply(&render_text(
                    "&cOnly administrators can give Magic Sticks to other players.",
                ))?;
                return Ok(0);
            }
            match Player::find(name) {
                Ok(p) => {
                    let resolved = p.name().unwrap_or_else(|_| name.to_owned());
                    (p.uuid(), resolved)
                }
                Err(_) => {
                    inv.reply(&rt.locale.text("MagicStick.Player", &[("player", name)]))?;
                    return Ok(0);
                }
            }
        }
        (_, None) => {
            inv.reply(&render_text("&cUsage: &7/rtpa magicstick <player>"))?;
            return Ok(0);
        }
    };

    let ms_cfg = rt.config.magic_stick.clone();
    let locale = Arc::clone(&rt.locale);
    let same_sender = matches!(inv.sender(), Sender::Player(u) if u.to_u128() == target_uuid.to_u128());

    // Try direct give if on owner, else schedule safely on the player's owner.
    if let Ok(stack) = build_magic_stick_item(&ms_cfg, 1)
        && ctx.player(target_uuid).give(&stack).is_ok()
    {
        if same_sender {
            inv.reply(&locale.text("MagicStick.Given", &[]))?;
        } else {
            let _ = Player::new(target_uuid).send(locale.text("MagicStick.Given", &[]));
            inv.reply(&locale.text("MagicStick.Give", &[("player", &display_name)]))?;
        }
        return Ok(1);
    }

    let _ = scheduler::run_on(Owner::of_entity(target_uuid), 0, move |task_ctx| {
        if let Ok(stack) = build_magic_stick_item(&ms_cfg, 1)
            && task_ctx.player(target_uuid).give(&stack).is_ok()
        {
            let _ = Player::new(target_uuid).send(locale.text("MagicStick.Given", &[]));
        }
        Ok(())
    });
    if !same_sender {
        inv.reply(&rt.locale.text("MagicStick.Give", &[("player", &display_name)]))?;
    }
    Ok(1)
}

fn handle_portals_usage(plugin: &WildRtp, inv: &Invocation<'_>) -> Result<i32> {
    let rt = plugin.addons().runtime();
    inv.reply(&rt.locale.text("Portals.Usage.Base", &[("command", "rtpa")]))?;
    Ok(0)
}

fn handle_portals_list(plugin: &WildRtp, inv: &Invocation<'_>) -> Result<i32> {
    if !require_perm(inv, &[PERM_WILDCARD, PERM_ADMIN, PERM_PORTALS, PERM_PORTALS_LEGACY])? {
        return Ok(0);
    }
    let rt = plugin.addons().runtime();
    let portals = plugin.addons().portals().list();
    if portals.is_empty() {
        inv.reply(&rt.locale.text("Portals.List.None", &[("command", "rtpa")]))?;
        return Ok(1);
    }
    inv.reply(&rt.locale.text("Portals.List.Prefix", &[]))?;
    for portal in portals {
        let loc = portal.summary_location();
        inv.reply(
            &rt.locale
                .text("Portals.List.Portal", &[("name", &portal.name), ("location", &loc)]),
        )?;
    }
    Ok(1)
}

fn handle_portals_loc(plugin: &WildRtp, inv: &Invocation<'_>, corner: u8) -> Result<i32> {
    if !require_perm(inv, &[PERM_WILDCARD, PERM_ADMIN, PERM_PORTALS, PERM_PORTALS_LEGACY])? {
        return Ok(0);
    }
    let Sender::Player(raw_uuid) = inv.sender() else {
        inv.reply(&render_text("&cOnly online players can set portal corners."))?;
        return Ok(0);
    };
    let rt = plugin.addons().runtime();
    let player = Player::new(raw_uuid);
    let Ok(pos) = player.position() else {
        inv.reply(&rt.locale.text("Portals.Location.Look", &[]))?;
        return Ok(0);
    };
    let Some(world_name) = world_name_from_handle(pos.world) else {
        inv.reply(&rt.locale.text("Portals.Location.Look", &[]))?;
        return Ok(0);
    };
    let stored = StoredLocation::new(
        world_name,
        pos.pos.x.floor(),
        pos.pos.y.floor(),
        pos.pos.z.floor(),
        0.0,
        0.0,
    );
    let loc_label = stored.display_short();
    let uuid = std_uuid(raw_uuid);
    let ready = if corner == 1 {
        plugin.addons().portals().set_loc1(uuid, stored)
    } else {
        plugin.addons().portals().set_loc2(uuid, stored)
    };
    let msg_key = if corner == 1 {
        "Portals.Location.1"
    } else {
        "Portals.Location.2"
    };
    inv.reply(&rt.locale.text(msg_key, &[("location", &loc_label)]))?;
    if ready {
        inv.reply(&rt.locale.text("Portals.Location.Ready", &[("command", "rtpa")]))?;
        if let Some(sel) = plugin.addons().portals().selection(uuid)
            && let (Some(a), Some(b)) = (sel.loc1, sel.loc2)
            && let Ok(preview) = crate::addons::portals::PortalRegion::from_corners("_preview", &a, &b, None)
        {
            spawn_portal_preview(raw_uuid, &preview);
        }
    }
    Ok(1)
}

fn handle_portals_create(plugin: &WildRtp, inv: &Invocation<'_>) -> Result<i32> {
    if !require_perm(inv, &[PERM_WILDCARD, PERM_ADMIN, PERM_PORTALS, PERM_PORTALS_LEGACY])? {
        return Ok(0);
    }
    let Sender::Player(raw_uuid) = inv.sender() else {
        inv.reply(&render_text("&cOnly online players can create portals from selections."))?;
        return Ok(0);
    };
    let rt = plugin.addons().runtime();
    let raw_args = inv.string("args").unwrap_or("");
    let mut parts = raw_args.split_whitespace();
    let Some(name) = parts.next() else {
        inv.reply(&rt.locale.text("Portals.Created.Name", &[]))?;
        return Ok(0);
    };
    let target_world = parts.next();

    match plugin
        .addons()
        .portals()
        .create_from_selection(std_uuid(raw_uuid), name, target_world)
    {
        Ok(region) => {
            spawn_portal_preview(raw_uuid, &region);
            if region.target_world.is_empty() {
                inv.reply(&rt.locale.text(
                    "Portals.Created.Confirmation.Default",
                    &[("name", &region.name)],
                ))?;
            } else {
                inv.reply(&rt.locale.text(
                    "Portals.Created.Confirmation.Destination",
                    &[("name", &region.name), ("world", &region.target_world)],
                ))?;
            }
            Ok(1)
        }
        Err(AddonsError::PortalAlreadyExists(_)) => {
            inv.reply(&rt.locale.text("Portals.Created.Duplicate", &[]))?;
            Ok(0)
        }
        Err(AddonsError::InvalidPortalSelection(_)) => {
            inv.reply(&rt.locale.text("Portals.Created.Invalid", &[]))?;
            Ok(0)
        }
        Err(e) => {
            inv.reply(&render_text(&format!("&cFailed to create portal: {e}")))?;
            Ok(0)
        }
    }
}

fn handle_portals_remove(plugin: &WildRtp, inv: &Invocation<'_>) -> Result<i32> {
    if !require_perm(inv, &[PERM_WILDCARD, PERM_ADMIN, PERM_PORTALS, PERM_PORTALS_LEGACY])? {
        return Ok(0);
    }
    let rt = plugin.addons().runtime();
    let name = inv.string("name").unwrap_or("").trim();
    if name.is_empty() {
        inv.reply(&rt.locale.text("Portals.Usage.Remove", &[("command", "rtpa")]))?;
        return Ok(0);
    }
    match plugin.addons().portals().remove_portal(name) {
        Ok(region) => {
            inv.reply(&rt.locale.text("Portals.Remove.Confirm", &[("name", &region.name)]))?;
            Ok(1)
        }
        Err(AddonsError::PortalNotFound(_)) => {
            inv.reply(&rt.locale.text("Portals.Remove.None", &[("name", name)]))?;
            Ok(0)
        }
        Err(e) => {
            inv.reply(&render_text(&format!("&cFailed to remove portal: {e}")))?;
            Ok(0)
        }
    }
}
