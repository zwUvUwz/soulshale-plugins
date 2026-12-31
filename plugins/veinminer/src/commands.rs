//! Commands and `veinminer.*` permissions for `veinminer`.

use soulshale_plugin::abi::Uuid;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{ArgType, Invocation, Sender};

use crate::config::VeinminerConfig;
use crate::pattern::{ActivationStrategy, VeinPattern};
use crate::Veinminer;

/// Base veinmine wildcard permission.
pub const PERM_VEINMINE_ALL: &str = "veinminer.veinmine.*";
/// Toggle command permission.
pub const PERM_TOGGLE: &str = "veinminer.toggle";
/// Mode command permission.
pub const PERM_MODE: &str = "veinminer.mode";
/// Pattern command permission.
pub const PERM_PATTERN: &str = "veinminer.pattern";
/// Reload command permission.
pub const PERM_RELOAD: &str = "veinminer.reload";
/// Blocklist wildcard permission.
pub const PERM_BLOCKLIST_ALL: &str = "veinminer.blocklist.*";
/// Toollist wildcard permission.
pub const PERM_TOOLLIST_ALL: &str = "veinminer.toollist.*";
/// Admin wildcard permission.
pub const PERM_ADMIN: &str = "veinminer.admin";

/// Registers all `veinminer.*` permission nodes.
pub fn register_permissions(load: &mut Load<Veinminer, soulshale_plugin::Concurrent>) -> Result<()> {
    load.permission(PERM_VEINMINE_ALL, PermissionDefault::True)?;
    load.permission(PERM_TOGGLE, PermissionDefault::True)?;
    load.permission(PERM_MODE, PermissionDefault::True)?;
    load.permission(PERM_PATTERN, PermissionDefault::True)?;
    load.permission(PERM_RELOAD, PermissionDefault::Op)?;
    load.permission(PERM_BLOCKLIST_ALL, PermissionDefault::Op)?;
    load.permission(PERM_TOOLLIST_ALL, PermissionDefault::Op)?;
    load.permission(PERM_ADMIN, PermissionDefault::Op)?;
    Ok(())
}

type Cmd = Command<Veinminer, soulshale_plugin::Concurrent>;

/// Registers `/veinminer` and `/vm` alias with all subcommands.
pub fn register_commands(load: &mut Load<Veinminer, soulshale_plugin::Concurrent>) -> Result<()> {
    for root in ["veinminer", "vm"] {
        load.command(build_tree(root))?;
    }
    Ok(())
}

fn build_tree(root: &'static str) -> Cmd {
    Cmd::literal(root)
        .executes(|plugin, _ctx, inv| cmd_status(plugin, inv))
        .then(Cmd::literal("version").executes(|plugin, _ctx, inv| cmd_version(plugin, inv)))
        .then(Cmd::literal("status").executes(|plugin, _ctx, inv| cmd_status(plugin, inv)))
        .then(Cmd::literal("list").executes(|plugin, _ctx, inv| cmd_list(plugin, inv)))
        .then(Cmd::literal("reload").executes(|plugin, _ctx, inv| cmd_reload(plugin, inv)))
        .then(
            Cmd::literal("toggle")
                .executes(|plugin, _ctx, inv| cmd_toggle(plugin, inv, None))
                .then(
                    Cmd::argument("category", ArgType::Word).executes(|plugin, _ctx, inv| {
                        let cat = inv.string("category").unwrap_or_default();
                        cmd_toggle(plugin, inv, Some(cat.to_string()))
                    }),
                ),
        )
        .then(
            Cmd::literal("mode").then(
                Cmd::argument("mode", ArgType::Word)
                    .suggests(|_plugin, _ctx, req| {
                        let p = req.remaining().trim().to_ascii_lowercase();
                        Ok(["sneak", "stand", "always", "never", "client"]
                            .into_iter()
                            .filter(|s| s.starts_with(&p))
                            .map(str::to_owned)
                            .collect())
                    })
                    .executes(|plugin, _ctx, inv| {
                        let raw = inv.string("mode").unwrap_or_default();
                        cmd_mode(plugin, inv, raw)
                    }),
            ),
        )
        .then(
            Cmd::literal("pattern").then(
                // GreedyString is required so namespaced pattern keys containing ':' parse cleanly.
                Cmd::argument("pattern", ArgType::GreedyString)
                    .suggests(|_plugin, _ctx, req| {
                        let p = req.remaining().trim().to_ascii_lowercase();
                        Ok([
                            "veinminer:default",
                            "veinminer:tunnel",
                            "veinminer:staircase",
                            "default",
                            "tunnel",
                            "staircase",
                        ]
                        .into_iter()
                        .filter(|s| s.starts_with(&p))
                        .map(str::to_owned)
                        .collect())
                    })
                    .executes(|plugin, _ctx, inv| {
                        let raw = inv.string("pattern").unwrap_or_default();
                        cmd_pattern(plugin, inv, raw)
                    }),
            ),
        )
        .then(
            Cmd::literal("blocklist").then(
                Cmd::argument("category", ArgType::Word)
                    .then(
                        Cmd::literal("list").executes(|plugin, _ctx, inv| {
                            let cat = inv.string("category").unwrap_or_default();
                            cmd_blocklist_list(plugin, inv, cat)
                        }),
                    )
                    .then(
                        Cmd::literal("add").then(
                            Cmd::argument("block", ArgType::GreedyString).executes(
                                |plugin, _ctx, inv| {
                                    let cat = inv.string("category").unwrap_or_default();
                                    let blk = inv.string("block").unwrap_or_default();
                                    cmd_blocklist_add(plugin, inv, cat, blk)
                                },
                            ),
                        ),
                    )
                    .then(
                        Cmd::literal("remove").then(
                            Cmd::argument("block", ArgType::GreedyString).executes(
                                |plugin, _ctx, inv| {
                                    let cat = inv.string("category").unwrap_or_default();
                                    let blk = inv.string("block").unwrap_or_default();
                                    cmd_blocklist_remove(plugin, inv, cat, blk)
                                },
                            ),
                        ),
                    ),
            ),
        )
        .then(
            Cmd::literal("toollist").then(
                Cmd::argument("category", ArgType::Word)
                    .then(
                        Cmd::literal("list").executes(|plugin, _ctx, inv| {
                            let cat = inv.string("category").unwrap_or_default();
                            cmd_toollist_list(plugin, inv, cat)
                        }),
                    )
                    .then(
                        Cmd::literal("add").then(
                            Cmd::argument("tool", ArgType::GreedyString).executes(
                                |plugin, _ctx, inv| {
                                    let cat = inv.string("category").unwrap_or_default();
                                    let tool = inv.string("tool").unwrap_or_default();
                                    cmd_toollist_add(plugin, inv, cat, tool)
                                },
                            ),
                        ),
                    )
                    .then(
                        Cmd::literal("remove").then(
                            Cmd::argument("tool", ArgType::GreedyString).executes(
                                |plugin, _ctx, inv| {
                                    let cat = inv.string("category").unwrap_or_default();
                                    let tool = inv.string("tool").unwrap_or_default();
                                    cmd_toollist_remove(plugin, inv, cat, tool)
                                },
                            ),
                        ),
                    ),
            ),
        )
}

fn has_perm(sender: Sender, node: &str) -> bool {
    match sender {
        Sender::Player(uuid) => {
            let p = Player::new(uuid);
            p.has_permission(PERM_ADMIN).unwrap_or(false) || p.has_permission(node).unwrap_or(false)
        }
        Sender::Console | Sender::Entity(_) | Sender::CommandBlock(_, _) | _ => true,
    }
}

fn cmd_version(plugin: &Veinminer, inv: &Invocation<'_>) -> Result<i32> {
    let _ = inv.reply(&Text::legacy_section(&plugin.i18n.get(
        "cmd.version",
        &[("version", env!("CARGO_PKG_VERSION"))],
    )));
    Ok(1)
}

fn cmd_reload(plugin: &Veinminer, inv: &Invocation<'_>) -> Result<i32> {
    if !has_perm(inv.sender(), PERM_RELOAD) {
        let _ = inv.reply(&Text::legacy_section(&plugin.i18n.raw("errors.no_perm_reload")));
        return Ok(0);
    }
    let warning = plugin.state.reload_config();
    let cfg = plugin.state.config();
    plugin.i18n.set_locale(cfg.settings.effective_locale());
    plugin.i18n.reload();
    if let Some(w) = warning {
        let _ = inv.reply(&Text::legacy_section(
            &plugin.i18n.get("cmd.reload.warning", &[("warning", &w)]),
        ));
    } else {
        let groups = cfg.groups.len().to_string();
        let max_chain = cfg.settings.max_chain.to_string();
        let cooldown = cfg.settings.cooldown.to_string();
        let must_sneak = cfg.settings.must_sneak.to_string();
        let _ = inv.reply(&Text::legacy_section(&plugin.i18n.get(
            "cmd.reload.ok",
            &[
                ("groups", &groups),
                ("max_chain", &max_chain),
                ("cooldown", &cooldown),
                ("must_sneak", &must_sneak),
            ],
        )));
    }
    Ok(1)
}

fn cmd_list(plugin: &Veinminer, inv: &Invocation<'_>) -> Result<i32> {
    let cfg = plugin.state.config();
    let mut parts = Vec::with_capacity(cfg.groups.len());
    for g in &cfg.groups {
        parts.push(format!(
            "{} (blocks={}, tools={})",
            g.name,
            g.blocks.len(),
            g.tools.len()
        ));
    }
    let summary = if parts.is_empty() {
        "none".to_owned()
    } else {
        parts.join(", ")
    };
    let _ = inv.reply(&Text::legacy_section(&format!(
        "§6[Veinminer] §fGroups ({}): §7{summary}",
        cfg.groups.len()
    )));
    Ok(1)
}

fn cmd_status(plugin: &Veinminer, inv: &Invocation<'_>) -> Result<i32> {
    let cfg = plugin.state.config();
    let names = cfg.group_names().join(", ");
    let max_chain = cfg.settings.max_chain.to_string();
    let cooldown = cfg.settings.cooldown.to_string();
    let mined = plugin.state.mined_total().to_string();
    let base = plugin.i18n.get(
        "cmd.status.base",
        &[
            ("version", env!("CARGO_PKG_VERSION")),
            ("groups", &names),
            ("max_chain", &max_chain),
            ("cooldown", &cooldown),
            ("mined", &mined),
        ],
    );
    if let Sender::Player(uuid) = inv.sender() {
        let pref = plugin.state.player_prefs(uuid, &cfg.settings);
        let disabled = if pref.disabled_categories.is_empty() {
            plugin.i18n.raw("state.none")
        } else {
            pref.disabled_categories
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        };
        let enabled = pref.enabled.to_string();
        let mode = pref.mode.to_string();
        let pattern = pref.pattern.to_string();
        let _ = inv.reply(&Text::legacy_section(&plugin.i18n.get(
            "cmd.status.player_suffix",
            &[
                ("base", &base),
                ("enabled", &enabled),
                ("mode", &mode),
                ("pattern", &pattern),
                ("disabled", &disabled),
            ],
        )));
    } else {
        let _ = inv.reply(&Text::legacy_section(&base));
    }
    Ok(1)
}

fn cmd_toggle(plugin: &Veinminer, inv: &Invocation<'_>, category: Option<String>) -> Result<i32> {
    if !has_perm(inv.sender(), PERM_TOGGLE) {
        let _ = inv.reply(&Text::legacy_section(&plugin.i18n.raw("errors.no_perm_toggle")));
        return Ok(0);
    }
    let Sender::Player(uuid) = inv.sender() else {
        let _ = inv.reply(&Text::legacy_section(&plugin.i18n.raw("errors.player_only")));
        return Ok(0);
    };
    let cfg = plugin.state.config();
    match category {
        None => {
            let enabled = plugin.state.toggle_player(uuid, &cfg.settings);
            let label = if enabled {
                plugin.i18n.raw("state.enabled")
            } else {
                plugin.i18n.raw("state.disabled")
            };
            let _ = inv.reply(&Text::legacy_section(
                &plugin.i18n.get("cmd.toggle.global", &[("state", &label)]),
            ));
            Ok(1)
        }
        Some(cat) => {
            if cfg.group_index(&cat).is_none() {
                let avail = cfg.group_names().join(", ");
                let _ = inv.reply(&Text::legacy_section(&plugin.i18n.get(
                    "errors.unknown_category_available",
                    &[("category", &cat), ("available", &avail)],
                )));
                return Ok(0);
            }
            let enabled = plugin.state.toggle_player_category(uuid, &cat, &cfg.settings);
            let label = if enabled {
                plugin.i18n.raw("state.enabled")
            } else {
                plugin.i18n.raw("state.disabled")
            };
            let _ = inv.reply(&Text::legacy_section(&plugin.i18n.get(
                "cmd.toggle.category",
                &[("category", &cat), ("state", &label)],
            )));
            Ok(1)
        }
    }
}

fn cmd_mode(plugin: &Veinminer, inv: &Invocation<'_>, raw: &str) -> Result<i32> {
    if !has_perm(inv.sender(), PERM_MODE) {
        let _ = inv.reply(&Text::legacy_section(&plugin.i18n.raw("errors.no_perm_mode")));
        return Ok(0);
    }
    let Sender::Player(uuid) = inv.sender() else {
        let _ = inv.reply(&Text::legacy_section(&plugin.i18n.raw("errors.player_only")));
        return Ok(0);
    };
    let Ok(mode) = raw.parse::<ActivationStrategy>() else {
        let _ = inv.reply(&Text::legacy_section(&plugin.i18n.raw("errors.invalid_mode")));
        return Ok(0);
    };
    let cfg = plugin.state.config();
    plugin.state.set_player_mode(uuid, mode, &cfg.settings);
    let mode_s = mode.to_string();
    let _ = inv.reply(&Text::legacy_section(
        &plugin.i18n.get("cmd.mode.set", &[("mode", &mode_s)]),
    ));
    Ok(1)
}

fn cmd_pattern(plugin: &Veinminer, inv: &Invocation<'_>, raw: &str) -> Result<i32> {
    if !has_perm(inv.sender(), PERM_PATTERN) {
        let _ = inv.reply(&Text::legacy_section(&plugin.i18n.raw("errors.no_perm_pattern")));
        return Ok(0);
    }
    let Sender::Player(uuid) = inv.sender() else {
        let _ = inv.reply(&Text::legacy_section(&plugin.i18n.raw("errors.player_only")));
        return Ok(0);
    };
    let Ok(pattern) = raw.parse::<VeinPattern>() else {
        let patterns = VeinPattern::ALL_IDS.join(", ");
        let _ = inv.reply(&Text::legacy_section(
            &plugin
                .i18n
                .get("errors.invalid_pattern", &[("patterns", &patterns)]),
        ));
        return Ok(0);
    };
    let cfg = plugin.state.config();
    plugin.state.set_player_pattern(uuid, pattern, &cfg.settings);
    let pattern_s = pattern.to_string();
    let _ = inv.reply(&Text::legacy_section(
        &plugin
            .i18n
            .get("cmd.pattern.set", &[("pattern", &pattern_s)]),
    ));
    Ok(1)
}

fn cmd_blocklist_list(plugin: &Veinminer, inv: &Invocation<'_>, cat: &str) -> Result<i32> {
    if !has_perm(inv.sender(), PERM_BLOCKLIST_ALL) {
        let _ = inv.reply(&Text::legacy_section(&plugin.i18n.raw("errors.no_perm_blocklist")));
        return Ok(0);
    }
    let cfg = plugin.state.config();
    let Some(blocks) = cfg.group_blocks(cat) else {
        let _ = inv.reply(&Text::legacy_section(
            &plugin
                .i18n
                .get("errors.unknown_category", &[("category", cat)]),
        ));
        return Ok(0);
    };
    let count = blocks.len().to_string();
    let items = blocks.join(", ");
    let _ = inv.reply(&Text::legacy_section(&plugin.i18n.get(
        "cmd.blocklist.list",
        &[("category", cat), ("count", &count), ("items", &items)],
    )));
    Ok(1)
}

fn cmd_blocklist_add(plugin: &Veinminer, inv: &Invocation<'_>, cat: &str, block: &str) -> Result<i32> {
    if !has_perm(inv.sender(), PERM_BLOCKLIST_ALL) {
        let _ = inv.reply(&Text::legacy_section(&plugin.i18n.raw("errors.no_perm_blocklist")));
        return Ok(0);
    }
    let norm = VeinminerConfig::normalize_id(block);
    match plugin.state.mutate_config(|cfg| {
        let idx = cfg.group_index(cat).ok_or_else(|| {
            plugin
                .i18n
                .get("errors.unknown_category", &[("category", cat)])
        })?;
        if cfg.groups[idx]
            .blocks
            .iter()
            .any(|b| VeinminerConfig::normalize_id(b) == norm)
        {
            return Ok(false);
        }
        cfg.groups[idx].blocks.push(norm.clone());
        Ok(true)
    }) {
        Ok(true) => {
            let _ = inv.reply(&Text::legacy_section(&plugin.i18n.get(
                "cmd.blocklist.added",
                &[("item", &norm), ("category", cat)],
            )));
            Ok(1)
        }
        Ok(false) => {
            let _ = inv.reply(&Text::legacy_section(&plugin.i18n.get(
                "cmd.blocklist.exists",
                &[("item", &norm), ("category", cat)],
            )));
            Ok(0)
        }
        Err(e) => {
            let _ = inv.reply(&Text::legacy_section(
                &plugin.i18n.get("errors.generic", &[("error", &e)]),
            ));
            Ok(0)
        }
    }
}

fn cmd_blocklist_remove(
    plugin: &Veinminer,
    inv: &Invocation<'_>,
    cat: &str,
    block: &str,
) -> Result<i32> {
    if !has_perm(inv.sender(), PERM_BLOCKLIST_ALL) {
        let _ = inv.reply(&Text::legacy_section(&plugin.i18n.raw("errors.no_perm_blocklist")));
        return Ok(0);
    }
    let norm = VeinminerConfig::normalize_id(block);
    match plugin.state.mutate_config(|cfg| {
        let idx = cfg.group_index(cat).ok_or_else(|| {
            plugin
                .i18n
                .get("errors.unknown_category", &[("category", cat)])
        })?;
        let before = cfg.groups[idx].blocks.len();
        cfg.groups[idx]
            .blocks
            .retain(|b| VeinminerConfig::normalize_id(b) != norm);
        Ok(cfg.groups[idx].blocks.len() < before)
    }) {
        Ok(true) => {
            let _ = inv.reply(&Text::legacy_section(&plugin.i18n.get(
                "cmd.blocklist.removed",
                &[("item", &norm), ("category", cat)],
            )));
            Ok(1)
        }
        Ok(false) => {
            let _ = inv.reply(&Text::legacy_section(&plugin.i18n.get(
                "cmd.blocklist.missing",
                &[("item", &norm), ("category", cat)],
            )));
            Ok(0)
        }
        Err(e) => {
            let _ = inv.reply(&Text::legacy_section(
                &plugin.i18n.get("errors.generic", &[("error", &e)]),
            ));
            Ok(0)
        }
    }
}

fn cmd_toollist_list(plugin: &Veinminer, inv: &Invocation<'_>, cat: &str) -> Result<i32> {
    if !has_perm(inv.sender(), PERM_TOOLLIST_ALL) {
        let _ = inv.reply(&Text::legacy_section(&plugin.i18n.raw("errors.no_perm_toollist")));
        return Ok(0);
    }
    let cfg = plugin.state.config();
    let Some(idx) = cfg.group_index(cat) else {
        let _ = inv.reply(&Text::legacy_section(
            &plugin
                .i18n
                .get("errors.unknown_category", &[("category", cat)]),
        ));
        return Ok(0);
    };
    let tools = &cfg.groups[idx].tools;
    let count = tools.len().to_string();
    let items = tools.join(", ");
    let _ = inv.reply(&Text::legacy_section(&plugin.i18n.get(
        "cmd.toollist.list",
        &[("category", cat), ("count", &count), ("items", &items)],
    )));
    Ok(1)
}

fn cmd_toollist_add(plugin: &Veinminer, inv: &Invocation<'_>, cat: &str, tool: &str) -> Result<i32> {
    if !has_perm(inv.sender(), PERM_TOOLLIST_ALL) {
        let _ = inv.reply(&Text::legacy_section(&plugin.i18n.raw("errors.no_perm_toollist")));
        return Ok(0);
    }
    let norm = VeinminerConfig::normalize_id(tool);
    match plugin.state.mutate_config(|cfg| {
        let idx = cfg.group_index(cat).ok_or_else(|| {
            plugin
                .i18n
                .get("errors.unknown_category", &[("category", cat)])
        })?;
        if cfg.groups[idx]
            .tools
            .iter()
            .any(|t| VeinminerConfig::normalize_id(t) == norm)
        {
            return Ok(false);
        }
        cfg.groups[idx].tools.push(norm.clone());
        Ok(true)
    }) {
        Ok(true) => {
            let _ = inv.reply(&Text::legacy_section(&plugin.i18n.get(
                "cmd.toollist.added",
                &[("item", &norm), ("category", cat)],
            )));
            Ok(1)
        }
        Ok(false) => {
            let _ = inv.reply(&Text::legacy_section(&plugin.i18n.get(
                "cmd.toollist.exists",
                &[("item", &norm), ("category", cat)],
            )));
            Ok(0)
        }
        Err(e) => {
            let _ = inv.reply(&Text::legacy_section(
                &plugin.i18n.get("errors.generic", &[("error", &e)]),
            ));
            Ok(0)
        }
    }
}

fn cmd_toollist_remove(
    plugin: &Veinminer,
    inv: &Invocation<'_>,
    cat: &str,
    tool: &str,
) -> Result<i32> {
    if !has_perm(inv.sender(), PERM_TOOLLIST_ALL) {
        let _ = inv.reply(&Text::legacy_section(&plugin.i18n.raw("errors.no_perm_toollist")));
        return Ok(0);
    }
    let norm = VeinminerConfig::normalize_id(tool);
    match plugin.state.mutate_config(|cfg| {
        let idx = cfg.group_index(cat).ok_or_else(|| {
            plugin
                .i18n
                .get("errors.unknown_category", &[("category", cat)])
        })?;
        let before = cfg.groups[idx].tools.len();
        cfg.groups[idx]
            .tools
            .retain(|t| VeinminerConfig::normalize_id(t) != norm);
        Ok(cfg.groups[idx].tools.len() < before)
    }) {
        Ok(true) => {
            let _ = inv.reply(&Text::legacy_section(&plugin.i18n.get(
                "cmd.toollist.removed",
                &[("item", &norm), ("category", cat)],
            )));
            Ok(1)
        }
        Ok(false) => {
            let _ = inv.reply(&Text::legacy_section(&plugin.i18n.get(
                "cmd.toollist.missing",
                &[("item", &norm), ("category", cat)],
            )));
            Ok(0)
        }
        Err(e) => {
            let _ = inv.reply(&Text::legacy_section(
                &plugin.i18n.get("errors.generic", &[("error", &e)]),
            ));
            Ok(0)
        }
    }
}

/// Checks whether `player` has permission to veinmine `category`.
pub fn can_veinmine_category(player: Uuid, category: &str, restricted: bool) -> bool {
    if !restricted {
        return true;
    }
    let p = Player::new(player);
    let node = format!("veinminer.veinmine.{}", category.to_ascii_lowercase());
    p.has_permission(PERM_ADMIN).unwrap_or(false)
        || p.has_permission(PERM_VEINMINE_ALL).unwrap_or(false)
        || p.has_permission(&node).unwrap_or(false)
}
