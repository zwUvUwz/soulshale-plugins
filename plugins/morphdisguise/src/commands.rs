//! MorphDisguise command suite and permissions.
//!
//! Commands & aliases:
//! - `/disguise` (`/d`, `/dis`)
//! - `/undisguise` (`/u`, `/und`, `/undis`)
//! - `/disguiseplayer` (`/dplayer`)
//! - `/disguiseentity` (`/dentity`)
//! - `/undisguiseentity` (`/undentity`)
//! - `/disguiseviewself` (`/dvs`)
//! - `/disguiselist` (`/dlist`)
//! - `/disguisehelp` (`/dhelp`)
//! - `/morphdisguise` (`/md`: `reload`, `status`, `version`, `list`, `prefs`)

use std::sync::Arc;
use std::time::{Duration, Instant};

use dashmap::DashMap;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Invocation, Sender};

use crate::MorphDisguise;
use crate::disguise::{
    DisguiseSpec, MISC_TYPES, MOB_TYPES, ParseBounds, UuidKey, parse_disguise_spec,
};

/// Base wildcard disguise permission (`default: op`).
pub const PERM_DISGUISE_ALL: &str = "morphdisguise.disguise.*";
/// Undisguise permission (`default: op`).
pub const PERM_UNDISGUISE: &str = "morphdisguise.undisguise";
/// See-through disguised entities permission (`default: op`).
pub const PERM_SEETHROUGH: &str = "morphdisguise.seethrough";
/// Self-disguise toggle permission (`default: true`).
pub const PERM_VIEWSELF: &str = "morphdisguise.viewself";
/// Admin permission (`default: op`).
pub const PERM_ADMIN: &str = "morphdisguise.admin";
/// Reload permission (`default: op`).
pub const PERM_RELOAD: &str = "morphdisguise.reload";

/// Pending click action queued by `/disguiseentity` or `/undisguiseentity`.
#[derive(Clone, Debug)]
pub enum PendingEntityAction {
    /// Apply a parsed disguise spec to the next interacted entity.
    Disguise(Box<DisguiseSpec>),
    /// Remove any active disguise from the next interacted entity.
    Undisguise,
}

/// Thread-safe pending right-click action queue with expiry.
#[derive(Debug, Default)]
pub struct PendingEntityQueue {
    entries: DashMap<UuidKey, (PendingEntityAction, Instant)>,
}

impl PendingEntityQueue {
    /// Creates an empty pending queue.
    pub fn new() -> Self {
        Self {
            entries: DashMap::new(),
        }
    }

    /// Stores a pending entity action expiring after `ttl`.
    pub fn set(&self, player: Uuid, action: PendingEntityAction, ttl: Duration) {
        self.entries
            .insert(UuidKey::from(player), (action, Instant::now() + ttl));
    }

    /// Consumes and returns the player's pending action if present and not expired.
    pub fn take_valid(&self, player: Uuid, now: Instant) -> Option<PendingEntityAction> {
        let (_, (action, expires)) = self.entries.remove(&UuidKey::from(player))?;
        if now <= expires {
            Some(action)
        } else {
            None
        }
    }

    /// Removes any pending action for a disconnecting player.
    pub fn remove(&self, player: Uuid) {
        self.entries.remove(&UuidKey::from(player));
    }
}

/// Pure permission check for a disguise node (honoring wildcard, custom sources, and admin permissions).
pub fn can_use_disguise_perm(
    has_perm: impl Fn(&str) -> bool,
    short_name: &str,
    category_str: &str,
) -> bool {
    if has_perm(PERM_ADMIN)
        || has_perm("morphdisguise.*")
        || has_perm("morphdisguise.*.*.*")
        || has_perm(PERM_DISGUISE_ALL)
    {
        return true;
    }
    let specific = format!("morphdisguise.disguise.{short_name}");
    if has_perm(&specific) {
        return true;
    }
    let cat_wild = format!("morphdisguise.disguise.{category_str}.*");
    has_perm(&cat_wild)
}

/// Checks permission for a parsed [`DisguiseSpec`] including `model.*` / `mythic.*` nodes.
pub fn can_use_spec_perm(has_perm: impl Fn(&str) -> bool, spec: &DisguiseSpec) -> bool {
    if has_perm(PERM_ADMIN)
        || has_perm("morphdisguise.*")
        || has_perm("morphdisguise.*.*.*")
        || has_perm(PERM_DISGUISE_ALL)
    {
        return true;
    }
    if has_perm(&spec.permission_node()) {
        return true;
    }
    if let Some(src) = &spec.custom_source
        && has_perm(&format!("morphdisguise.disguise.{src}.*"))
    {
        return true;
    }
    has_perm(&format!("morphdisguise.disguise.{}.*", spec.category.as_str()))
}

type Cmd = Command<MorphDisguise, soulshale_plugin::Concurrent>;

/// Registers all MorphDisguise permission nodes.
pub fn register_permissions(
    load: &mut Load<MorphDisguise, soulshale_plugin::Concurrent>,
) -> Result<()> {
    load.permission(PERM_DISGUISE_ALL, PermissionDefault::Op)?;
    load.permission(PERM_UNDISGUISE, PermissionDefault::Op)?;
    load.permission(PERM_SEETHROUGH, PermissionDefault::Op)?;
    load.permission(PERM_VIEWSELF, PermissionDefault::True)?;
    load.permission(PERM_ADMIN, PermissionDefault::Op)?;
    load.permission(PERM_RELOAD, PermissionDefault::Op)?;
    load.permission("morphdisguise.disguise.player", PermissionDefault::Op)?;
    load.permission("morphdisguise.disguise.model.*", PermissionDefault::Op)?;
    load.permission("morphdisguise.disguise.mythic.*", PermissionDefault::Op)?;
    Ok(())
}

/// Registers every command and alias for `morphdisguise`.
pub fn register_commands(
    load: &mut Load<MorphDisguise, soulshale_plugin::Concurrent>,
) -> Result<()> {
    for alias in ["disguise", "d", "dis", "disg"] {
        load.command(build_disguise_tree(alias))?;
    }
    for alias in ["undisguise", "u", "und", "undis", "undisg"] {
        load.command(build_undisguise_tree(alias))?;
    }
    for alias in ["disguiseplayer", "dplayer", "displayer", "disgplayer"] {
        load.command(build_disguiseplayer_tree(alias))?;
    }
    for alias in ["disguiseentity", "dentity", "disentity", "disgentity"] {
        load.command(build_disguiseentity_tree(alias))?;
    }
    for alias in ["undisguiseentity", "undentity", "undisentity", "undisgentity"] {
        load.command(build_undisguiseentity_tree(alias))?;
    }
    for alias in ["undisguiseplayer", "undplayer", "undisplayer", "undisgplayer"] {
        load.command(build_undisguiseplayer_tree(alias))?;
    }
    for alias in ["disguiseviewself", "dvs", "viewselfdisguise", "selfdisguise"] {
        load.command(build_viewself_tree(alias))?;
    }
    for alias in ["disguiselist", "dlist"] {
        load.command(build_list_tree(alias))?;
    }
    for alias in ["disguisehelp", "dhelp", "dishelp", "disghelp"] {
        load.command(build_help_tree(alias))?;
    }
    for alias in ["md", "morphdisguise"] {
        load.command(build_admin_tree(alias))?;
    }
    Ok(())
}

fn sender_has_perm(inv: &Invocation<'_>, perm: &str) -> bool {
    match inv.sender() {
        Sender::Console | Sender::CommandBlock(_, _) => true,
        Sender::Player(uuid) => {
            let p = Player::new(uuid);
            p.has_permission(PERM_ADMIN).unwrap_or(false) || p.has_permission(perm).unwrap_or(false)
        }
        _ => false,
    }
}

fn sender_can_disguise_spec(inv: &Invocation<'_>, spec: &DisguiseSpec) -> bool {
    match inv.sender() {
        Sender::Console | Sender::CommandBlock(_, _) => true,
        Sender::Player(uuid) => {
            let p = Player::new(uuid);
            can_use_spec_perm(|node| p.has_permission(node).unwrap_or(false), spec)
        }
        _ => false,
    }
}

fn parse_any_disguise_spec(
    plugin: &MorphDisguise,
    inv: &Invocation<'_>,
    raw: &str,
    fallback_uuid: Uuid,
) -> std::result::Result<DisguiseSpec, crate::disguise::ParseError> {
    let cfg = plugin.config();
    let presets = plugin.registry.presets();
    let bounds = parse_bounds(plugin, inv);
    if let Some(res) = crate::custom::try_parse_custom_disguise(
        raw,
        &cfg.runtime.custom_models,
        bounds,
        cfg.main.random_uuids,
        fallback_uuid,
    ) {
        return res;
    }
    parse_disguise_spec(raw, &presets, bounds, cfg.main.random_uuids, fallback_uuid)
}

fn parse_bounds(plugin: &MorphDisguise, inv: &Invocation<'_>) -> ParseBounds {
    let cfg = plugin.config();
    let is_console_or_admin = sender_has_perm(inv, PERM_ADMIN);
    ParseBounds {
        disable_invisibility: cfg.commands.disable_invisibility && !is_console_or_admin,
        min_scale: cfg.commands.min_scale,
        max_scale: cfg.commands.max_scale,
    }
}

fn build_disguise_tree(alias: &str) -> Cmd {
    Cmd::literal(alias)
        .executes(|_plugin, _ctx, inv| {
            inv.reply(&Text::mini(
                "<yellow>Usage: </yellow><white>/disguise <type|preset> [options...]</white>",
            ))?;
            Ok(0)
        })
        .then(
            Cmd::argument("args", ArgType::GreedyString)
                .suggests(|plugin, _ctx, _req| {
                    let mut list: Vec<String> =
                        MOB_TYPES.iter().take(40).map(|s| (*s).to_owned()).collect();
                    list.extend(MISC_TYPES.iter().take(15).map(|s| (*s).to_owned()));
                    list.push("player".to_owned());
                    list.extend(plugin.registry.preset_names());
                    let cfg = plugin.config();
                    if cfg.runtime.custom_models.enabled {
                        if cfg.runtime.custom_models.allow_mythic_mobs {
                            for id in crate::custom::list_mythic_mob_ids(false)
                                .into_iter()
                                .take(40)
                            {
                                list.push(format!("mythic:{id}"));
                            }
                        }
                        if cfg.runtime.custom_models.allow_model_engine {
                            for bp in crate::custom::list_blueprint_ids(
                                plugin.data_dir(),
                                &cfg.runtime.custom_models,
                            )
                            .into_iter()
                            .take(40)
                            {
                                list.push(format!("meg:{bp}"));
                            }
                        }
                    }
                    Ok(list)
                })
                .executes(|plugin, ctx, inv| {
                    let Sender::Player(player_uuid) = inv.sender() else {
                        inv.reply(&Text::mini(
                            "<red>Only players can disguise themselves. Use /disguiseplayer.</red>",
                        ))?;
                        return Ok(0);
                    };
                    let raw = inv.string("args").unwrap_or_default();
                    let spec = match parse_any_disguise_spec(plugin, inv, raw, player_uuid) {
                        Ok(s) => s,
                        Err(err) => {
                            inv.reply(&Text::mini(&format!("<red>{err}</red>")))?;
                            return Ok(0);
                        }
                    };
                    if !sender_can_disguise_spec(inv, &spec) {
                        inv.reply(&Text::mini(&format!(
                            "<red>You lack permission: <white>{}</white></red>",
                            spec.permission_node()
                        )))?;
                        return Ok(0);
                    }
                    let label = spec.display_label();
                    let eid = MorphDisguise::resolve_network_id(ctx, player_uuid);
                    plugin.apply_disguise_live(player_uuid, eid, spec);
                    inv.reply(&Text::mini(&format!(
                        "<green>You are now disguised as <gold>{label}</gold>.</green>"
                    )))?;
                    Ok(1)
                }),
        )
}

fn build_undisguise_tree(alias: &str) -> Cmd {
    Cmd::literal(alias)
        .executes(|plugin, _ctx, inv| {
            let Sender::Player(player_uuid) = inv.sender() else {
                inv.reply(&Text::mini("<red>Specify a player from console.</red>"))?;
                return Ok(0);
            };
            if !sender_has_perm(inv, PERM_UNDISGUISE)
                && !sender_has_perm(inv, PERM_DISGUISE_ALL)
            {
                inv.reply(&Text::mini("<red>You lack permission to undisguise.</red>"))?;
                return Ok(0);
            }
            if plugin.remove_disguise_live(player_uuid).is_some() {
                inv.reply(&Text::mini("<green>You are no longer disguised.</green>"))?;
            } else {
                inv.reply(&Text::mini("<yellow>You are not disguised.</yellow>"))?;
            }
            Ok(1)
        })
        .then(
            Cmd::argument("target", ArgType::Word)
                .requires(PERM_ADMIN)
                .suggests(|plugin, _ctx, _req| {
                    Ok(plugin
                        .registry
                        .online_players()
                        .into_iter()
                        .map(|(_, n)| n)
                        .collect())
                })
                .executes(|plugin, _ctx, inv| {
                    let target_name = inv.string("target").unwrap_or_default();
                    let Some(target_uuid) = plugin.registry.uuid_for_name(target_name) else {
                        inv.reply(&Text::mini(&format!(
                            "<red>Player not found: <white>{target_name}</white></red>"
                        )))?;
                        return Ok(0);
                    };
                    if plugin.remove_disguise_live(target_uuid).is_some() {
                        inv.reply(&Text::mini(&format!(
                            "<green>Undisguised <white>{target_name}</white>.</green>"
                        )))?;
                    } else {
                        inv.reply(&Text::mini(&format!(
                            "<yellow><white>{target_name}</white> is not disguised.</yellow>"
                        )))?;
                    }
                    Ok(1)
                }),
        )
}

fn build_disguiseplayer_tree(alias: &str) -> Cmd {
    Cmd::literal(alias)
        .requires(PERM_ADMIN)
        .executes(|_plugin, _ctx, inv| {
            inv.reply(&Text::mini(
                "<yellow>Usage: </yellow><white>/disguiseplayer <player> <type|preset> [options...]</white>",
            ))?;
            Ok(0)
        })
        .then(
            Cmd::argument("player", ArgType::Word)
                .suggests(|plugin, _ctx, _req| {
                    Ok(plugin
                        .registry
                        .online_players()
                        .into_iter()
                        .map(|(_, n)| n)
                        .collect())
                })
                .then(
                    Cmd::argument("args", ArgType::GreedyString).executes(|plugin, ctx, inv| {
                        let target_name = inv.string("player").unwrap_or_default();
                        let raw = inv.string("args").unwrap_or_default();
                        let Some(target_uuid) = plugin.registry.uuid_for_name(target_name) else {
                            inv.reply(&Text::mini(&format!(
                                "<red>Player not found: <white>{target_name}</white></red>"
                            )))?;
                            return Ok(0);
                        };
                        let spec = match parse_any_disguise_spec(plugin, inv, raw, target_uuid) {
                            Ok(s) => s,
                            Err(err) => {
                                inv.reply(&Text::mini(&format!("<red>{err}</red>")))?;
                                return Ok(0);
                            }
                        };
                        let label = spec.display_label();
                        let eid = MorphDisguise::resolve_network_id(ctx, target_uuid);
                        plugin.apply_disguise_live(target_uuid, eid, spec);
                        inv.reply(&Text::mini(&format!(
                            "<green>Disguised <white>{target_name}</white> as <gold>{label}</gold>.</green>"
                        )))?;
                        Ok(1)
                    }),
                ),
        )
}

fn build_undisguiseplayer_tree(alias: &str) -> Cmd {
    Cmd::literal(alias)
        .requires(PERM_ADMIN)
        .executes(|_plugin, _ctx, inv| {
            inv.reply(&Text::mini(
                "<yellow>Usage: </yellow><white>/undisguiseplayer <player></white>",
            ))?;
            Ok(0)
        })
        .then(
            Cmd::argument("target", ArgType::Word)
                .suggests(|plugin, _ctx, _req| {
                    Ok(plugin
                        .registry
                        .online_players()
                        .into_iter()
                        .map(|(_, n)| n)
                        .collect())
                })
                .executes(|plugin, _ctx, inv| {
                    let target_name = inv.string("target").unwrap_or_default();
                    let Some(target_uuid) = plugin.registry.uuid_for_name(target_name) else {
                        inv.reply(&Text::mini(&format!(
                            "<red>Player not found: <white>{target_name}</white></red>"
                        )))?;
                        return Ok(0);
                    };
                    if plugin.remove_disguise_live(target_uuid).is_some() {
                        inv.reply(&Text::mini(&format!(
                            "<green>Undisguised <white>{target_name}</white>.</green>"
                        )))?;
                    } else {
                        inv.reply(&Text::mini(&format!(
                            "<yellow><white>{target_name}</white> is not disguised.</yellow>"
                        )))?;
                    }
                    Ok(1)
                }),
        )
}

fn build_disguiseentity_tree(alias: &str) -> Cmd {
    let usage_alias = alias.to_owned();
    Cmd::literal(alias)
        .requires(PERM_ADMIN)
        .executes(move |_plugin, _ctx, inv| {
            inv.reply(&Text::mini(&format!(
                "<yellow>Usage: </yellow><white>/{usage_alias} <type|preset> [flags]</white>"
            )))?;
            Ok(0)
        })
        .then(
            Cmd::argument("args", ArgType::GreedyString).executes(|plugin, _ctx, inv| {
                let Sender::Player(player_uuid) = inv.sender() else {
                    inv.reply(&Text::mini("<red>Only players can use /disguiseentity.</red>"))?;
                    return Ok(0);
                };
                let raw = inv.string("args").unwrap_or_default();
                let spec = match parse_any_disguise_spec(plugin, inv, raw, player_uuid) {
                    Ok(s) => s,
                    Err(err) => {
                        inv.reply(&Text::mini(&format!("<red>{err}</red>")))?;
                        return Ok(0);
                    }
                };
                let secs = u64::from(plugin.config().commands.disguise_entity_expire.max(1));
                let label = spec.display_label();
                plugin.pending_entities.set(
                    player_uuid,
                    PendingEntityAction::Disguise(Box::new(spec)),
                    Duration::from_secs(secs),
                );
                inv.reply(&Text::mini(&format!(
                    "<green>Right-click an entity within <white>{secs}s</white> to disguise it as <gold>{label}</gold>.</green>"
                )))?;
                Ok(1)
            }),
        )
}

fn build_undisguiseentity_tree(alias: &str) -> Cmd {
    Cmd::literal(alias)
        .requires(PERM_ADMIN)
        .executes(|plugin, _ctx, inv| {
            let Sender::Player(player_uuid) = inv.sender() else {
                inv.reply(&Text::mini("<red>Only players can use /undisguiseentity.</red>"))?;
                return Ok(0);
            };
            let secs = u64::from(plugin.config().commands.disguise_entity_expire.max(1));
            plugin.pending_entities.set(
                player_uuid,
                PendingEntityAction::Undisguise,
                Duration::from_secs(secs),
            );
            inv.reply(&Text::mini(&format!(
                "<green>Right-click an entity within <white>{secs}s</white> to undisguise it.</green>"
            )))?;
            Ok(1)
        })
}

fn build_viewself_tree(alias: &str) -> Cmd {
    Cmd::literal(alias)
        .requires(PERM_VIEWSELF)
        .executes(|plugin, _ctx, inv| {
            let Sender::Player(player_uuid) = inv.sender() else {
                inv.reply(&Text::mini("<red>Only players can toggle self-disguise view.</red>"))?;
                return Ok(0);
            };
            let enabled = plugin.registry.toggle_view_self(player_uuid);
            if plugin.config().commands.save_user_preferences {
                plugin.persist_preferences();
            }
            if enabled {
                inv.reply(&Text::mini(
                    "<green>Self-disguise viewing is now <bold>ON</bold>.</green>",
                ))?;
            } else {
                inv.reply(&Text::mini(
                    "<yellow>Self-disguise viewing is now <bold>OFF</bold>.</yellow>",
                ))?;
            }
            Ok(1)
        })
}

fn build_list_tree(alias: &str) -> Cmd {
    Cmd::literal(alias).executes(|plugin, _ctx, inv| {
        let active = plugin.registry.list_active();
        let presets = plugin.registry.preset_names();
        let mut msg = format!(
            "<gold><bold>MorphDisguise</bold></gold> <gray>| Mobs:</gray> <white>{}</white> <gray>| Misc:</gray> <white>{}</white> <gray>| Active:</gray> <green>{}</green>",
            MOB_TYPES.len(),
            MISC_TYPES.len(),
            active.len(),
        );
        if !presets.is_empty() {
            msg.push_str(&format!("\n<gray>Presets:</gray> <yellow>{}</yellow>", presets.join(", ")));
        }
        if !active.is_empty() {
            let summary: Vec<String> = active
                .iter()
                .take(15)
                .map(|(uuid, name, spec)| {
                    let who = name
                        .clone()
                        .unwrap_or_else(|| crate::disguise::format_uuid_hyphenated(*uuid));
                    format!("<white>{who}</white>=<aqua>{}</aqua>", spec.display_label())
                })
                .collect();
            msg.push_str(&format!("\n<gray>Disguised:</gray> {}", summary.join(", ")));
        }
        inv.reply(&Text::mini(&msg))?;
        Ok(1)
    })
}

fn build_help_tree(alias: &str) -> Cmd {
    Cmd::literal(alias).executes(|_plugin, _ctx, inv| {
        inv.reply(&Text::mini(
            "<gold><bold>MorphDisguise</bold></gold> <gray>(Native Rust disguise engine, zero packetevents)</gray>\n\
             <yellow>/disguise <type|preset> [flags]</yellow> <gray>(/d, /dis, /disg)</gray>\n\
             <yellow>/undisguise [player]</yellow> <gray>(/u, /und, /undis, /undisg)</gray>\n\
             <yellow>/disguiseplayer <player> <type> [flags]</yellow> <gray>(/dplayer, /displayer)</gray>\n\
             <yellow>/undisguiseplayer <player></yellow> <gray>(/undplayer, /undisplayer)</gray>\n\
             <yellow>/disguiseentity <type> [flags]</yellow> <gray>(/dentity, /disentity)</gray>\n\
             <yellow>/undisguiseentity</yellow> <gray>(/undentity, /undisentity)</gray>\n\
             <yellow>/disguiseviewself</yellow> <gray>(/dvs)</gray>\n\
             <yellow>/disguiselist</yellow> <gray>(/dlist)</gray>\n\
             <yellow>/morphdisguise <reload|status|version|list|prefs></yellow> <gray>(/md)</gray>",
        ))?;
        Ok(1)
    })
}

fn build_admin_tree(alias: &str) -> Cmd {
    Cmd::literal(alias)
        .executes(|plugin, _ctx, inv| reply_status(plugin, inv))
        .then(
            Cmd::literal("reload")
                .requires(PERM_RELOAD)
                .executes(|plugin, _ctx, inv| {
                    let warnings = plugin.reload_from_disk();
                    let cfg = plugin.config();
                    let msg = format!(
                        "<green>Reloaded MorphDisguise configs (presets={}, translations={}, warnings={}).</green>",
                        cfg.presets.len(),
                        cfg.translations.len(),
                        warnings.len()
                    );
                    inv.reply(&Text::mini(&msg))?;
                    Ok(1)
                }),
        )
        .then(
            Cmd::literal("status")
                .requires(PERM_ADMIN)
                .executes(|plugin, _ctx, inv| reply_status(plugin, inv)),
        )
        .then(Cmd::literal("version").executes(|_plugin, _ctx, inv| {
            inv.reply(&Text::mini(&format!(
                "<gold>MorphDisguise</gold> <white>v{}</white> <gray>(Native Rust disguise engine, zero packetevents)</gray>",
                env!("CARGO_PKG_VERSION")
            )))?;
            Ok(1)
        }))
        .then(
            Cmd::literal("list")
                .requires(PERM_ADMIN)
                .executes(|plugin, _ctx, inv| {
                    let active = plugin.registry.list_active();
                    if active.is_empty() {
                        inv.reply(&Text::mini("<gray>No entities are currently disguised.</gray>"))?;
                        return Ok(1);
                    }
                    let lines: Vec<String> = active
                        .iter()
                        .take(30)
                        .map(|(uuid, name, spec)| {
                            let who = name
                                .clone()
                                .unwrap_or_else(|| crate::disguise::format_uuid_hyphenated(*uuid));
                            format!("<white>{who}</white> -> <aqua>{}</aqua>", spec.display_label())
                        })
                        .collect();
                    inv.reply(&Text::mini(&lines.join("\n")))?;
                    Ok(1)
                }),
        )
        .then(
            Cmd::literal("prefs")
                .requires(PERM_ADMIN)
                .executes(|plugin, _ctx, inv| {
                    let (sd, nb) = plugin.registry.export_preferences();
                    inv.reply(&Text::mini(&format!(
                        "<gold>Preferences:</gold> <gray>selfdisguise_toggles=</gray><white>{}</white> <gray>notifybar_toggles=</gray><white>{}</white>",
                        sd.len(),
                        nb.len()
                    )))?;
                    Ok(1)
                }),
        )
}

fn reply_status(plugin: &MorphDisguise, inv: &Invocation<'_>) -> Result<i32> {
    let cfg = plugin.config();
    let src = plugin.storage_dir_display();
    let breakdown = plugin.registry.type_breakdown();
    let mut bd_str: Vec<String> = breakdown
        .into_iter()
        .map(|(k, v)| format!("{k}:{v}"))
        .collect();
    bd_str.sort();
    let bd = if bd_str.is_empty() {
        "none".to_owned()
    } else {
        bd_str.join(", ")
    };
    let (meg_ok, mm_ok) = crate::custom::service_status();
    let msg = format!(
        "<gold><bold>MorphDisguise v{}</bold></gold> <gray>(source: <white>{src}</white>)</gray>\n\
         <gray>Active disguises:</gray> <green>{}</green> <gray>({bd})</gray>\n\
         <gray>Presets:</gray> <white>{}</white> <gray>| Translations:</gray> <white>{}</white> <gray>| Sound groups:</gray> <white>{}</white>\n\
         <gray>Packet hooks:</gray> <green>{}</green> <gray>| Self-disguise default:</gray> <white>{}</white> <gray>| Service:</gray> <aqua>{}</aqua>\n\
         <gray>Custom 3D:</gray> modelengine.v1=<white>{meg_ok}</white>, mythicmobs.defs.v1=<white>{mm_ok}</white> (enabled=<white>{}</white>)",
        env!("CARGO_PKG_VERSION"),
        plugin.registry.active_count(),
        cfg.presets.len(),
        cfg.translations.len(),
        cfg.sounds.groups.len(),
        plugin.hooked_packets,
        cfg.self_disguise.view_self_disguises_default,
        crate::service::SERVICE_MORPHDISGUISE_V1,
        cfg.runtime.custom_models.enabled,
    );
    inv.reply(&Text::mini(&msg))?;
    Ok(1)
}

/// Ensures `Arc` import stays used if tests attach shared queues directly.
#[allow(dead_code)]
fn _assert_send_sync(_q: &Arc<PendingEntityQueue>) {}
