//! `/papi` (`/placeholderapi`) commands and exact `placeholderapi.*` permission registration.

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Sender};
use uuid::Uuid;

use crate::PlaceholderHub;

/// All `placeholderapi.*` permission nodes registered during `load()`.
pub const PERMISSIONS: &[(&str, PermissionDefault)] = &[
    ("placeholderapi.*", PermissionDefault::Op),
    ("placeholderapi.admin", PermissionDefault::Op),
    ("placeholderapi.help", PermissionDefault::Op),
    ("placeholderapi.info", PermissionDefault::Op),
    ("placeholderapi.list", PermissionDefault::Op),
    ("placeholderapi.parse", PermissionDefault::Op),
    ("placeholderapi.reload", PermissionDefault::Op),
    ("placeholderapi.version", PermissionDefault::Op),
    ("placeholderapi.register", PermissionDefault::Op),
    ("placeholderapi.unregister", PermissionDefault::Op),
    ("placeholderapi.ecloud", PermissionDefault::Op),
    ("placeholderapi.ecloud.list", PermissionDefault::Op),
    ("placeholderapi.ecloud.info", PermissionDefault::Op),
    ("placeholderapi.ecloud.download", PermissionDefault::Op),
    ("placeholderapi.ecloud.status", PermissionDefault::Op),
    ("placeholderapi.ecloud.clear", PermissionDefault::Op),
    ("placeholderapi.ecloud.refresh", PermissionDefault::Op),
    ("placeholderapi.ecloud.update", PermissionDefault::Op),
    ("placeholderapi.ecloud.placeholders", PermissionDefault::Op),
    ("placeholderapi.updatenotify", PermissionDefault::Op),
];

/// Registers all `placeholderapi.*` permissions.
pub fn register_permissions(load: &mut Load<PlaceholderHub, Concurrent>) -> Result<()> {
    for &(node, default) in PERMISSIONS {
        load.permission(node, default)?;
    }
    Ok(())
}

/// Registers both `/ph` and `/placeholderhub` command trees.
pub fn register_commands(load: &mut Load<PlaceholderHub, Concurrent>) -> Result<()> {
    load.command(build_root("ph"))?;
    load.command(build_root("placeholderhub"))?;
    Ok(())
}

fn reply_line(inv: &Invocation<'_>, text: &str) {
    let _ = inv.reply(&Text::plain(text));
}

fn build_root(alias: &str) -> Command<PlaceholderHub, Concurrent> {
    Command::<PlaceholderHub, Concurrent>::literal(alias)
        .requires("placeholderapi.help")
        .executes(|this, _ctx, inv| {
            send_help(this, inv);
            Ok(1)
        })
        .then(
            Command::<PlaceholderHub, Concurrent>::literal("help")
                .requires("placeholderapi.help")
                .executes(|this, _ctx, inv| {
                    send_help(this, inv);
                    Ok(1)
                }),
        )
        .then(
            Command::<PlaceholderHub, Concurrent>::literal("version")
                .requires("placeholderapi.version")
                .executes(|this, _ctx, inv| {
                    let count = this.registry.enabled_count().to_string();
                    reply_line(
                        inv,
                        &this.i18n.get(
                            "cmd.version",
                            &[("version", env!("CARGO_PKG_VERSION")), ("count", &count)],
                        ),
                    );
                    Ok(1)
                }),
        )
        .then(
            Command::<PlaceholderHub, Concurrent>::literal("list")
                .requires("placeholderapi.list")
                .executes(|this, _ctx, inv| {
                    let list = this.registry.list_info();
                    let enabled: Vec<String> = list
                        .iter()
                        .filter(|e| e.enabled)
                        .map(|e| e.id.clone())
                        .collect();
                    let enabled_s = enabled.len().to_string();
                    let total_s = list.len().to_string();
                    let joined = enabled.join(", ");
                    reply_line(
                        inv,
                        &this.i18n.get(
                            "cmd.list",
                            &[("enabled", &enabled_s), ("total", &total_s), ("list", &joined)],
                        ),
                    );
                    Ok(enabled.len() as i32)
                }),
        )
        .then(
            Command::<PlaceholderHub, Concurrent>::literal("info")
                .requires("placeholderapi.info")
                .then(
                    Command::<PlaceholderHub, Concurrent>::argument("expansion", ArgType::Word)
                        .executes(|this, _ctx, inv| {
                            let id = inv.string("expansion").unwrap_or_default();
                            match this.registry.info(id) {
                                Some(info) => {
                                    let status = if info.enabled {
                                        this.i18n.raw("cmd.status_enabled")
                                    } else {
                                        this.i18n.raw("cmd.status_disabled")
                                    };
                                    let origin = if info.builtin {
                                        this.i18n.raw("cmd.origin_builtin")
                                    } else {
                                        this.i18n.raw("cmd.origin_external")
                                    };
                                    reply_line(
                                        inv,
                                        &this.i18n.get(
                                            "cmd.info",
                                            &[
                                                ("id", &info.id),
                                                ("version", &info.version),
                                                ("author", &info.author),
                                                ("origin", &origin),
                                                ("status", &status),
                                                ("description", &info.description),
                                            ],
                                        ),
                                    );
                                    Ok(1)
                                }
                                None => {
                                    reply_line(
                                        inv,
                                        &this.i18n.get("cmd.info_not_found", &[("id", id)]),
                                    );
                                    Ok(0)
                                }
                            }
                        }),
                ),
        )
        .then(
            Command::<PlaceholderHub, Concurrent>::literal("reload")
                .requires("placeholderapi.reload")
                .executes(|this, _ctx, inv| {
                    let cfg = this.reload_config();
                    let src = cfg
                        .source_path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| this.i18n.raw("cmd.reload_default_src"));
                    let count = this.registry.enabled_count().to_string();
                    let max_depth = cfg.max_depth.to_string();
                    reply_line(
                        inv,
                        &this.i18n.get(
                            "cmd.reload_ok",
                            &[("src", &src), ("count", &count), ("max_depth", &max_depth)],
                        ),
                    );
                    Ok(1)
                }),
        )
        .then(
            Command::<PlaceholderHub, Concurrent>::literal("dump")
                .requires("placeholderapi.admin")
                .executes(|this, _ctx, inv| {
                    let count = this.registry.enabled_count().to_string();
                    let total = this.registry.total_count().to_string();
                    let cfg = this.config.read();
                    let src = cfg
                        .source_path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| this.i18n.raw("cmd.reload_default_src"));
                    let depth = cfg.max_depth.to_string();
                    let list = this
                        .registry
                        .list_info()
                        .into_iter()
                        .map(|e| {
                            format!(
                                "{} v{} ({})",
                                e.id,
                                e.version,
                                if e.enabled { "on" } else { "off" }
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    reply_line(
                        inv,
                        &this.i18n.get(
                            "cmd.dump",
                            &[
                                ("version", env!("CARGO_PKG_VERSION")),
                                ("src", &src),
                                ("max_depth", &depth),
                                ("enabled", &count),
                                ("total", &total),
                                ("list", &list),
                            ],
                        ),
                    );
                    Ok(1)
                }),
        )
        .then(
            Command::<PlaceholderHub, Concurrent>::literal("register")
                .requires("placeholderapi.register")
                .then(
                    Command::<PlaceholderHub, Concurrent>::argument("expansion", ArgType::Word)
                        .executes(|this, _ctx, inv| {
                            let id = inv.string("expansion").unwrap_or_default();
                            if this.registry.set_enabled(id, true) {
                                reply_line(inv, &this.i18n.get("cmd.register_ok", &[("id", id)]));
                                Ok(1)
                            } else {
                                reply_line(
                                    inv,
                                    &this.i18n.get("cmd.expansion_not_found", &[("id", id)]),
                                );
                                Ok(0)
                            }
                        }),
                ),
        )
        .then(
            Command::<PlaceholderHub, Concurrent>::literal("unregister")
                .requires("placeholderapi.unregister")
                .then(
                    Command::<PlaceholderHub, Concurrent>::argument("expansion", ArgType::Word)
                        .executes(|this, _ctx, inv| {
                            let id = inv.string("expansion").unwrap_or_default();
                            if this.registry.set_enabled(id, false) {
                                reply_line(
                                    inv,
                                    &this.i18n.get("cmd.unregister_ok", &[("id", id)]),
                                );
                                Ok(1)
                            } else {
                                reply_line(
                                    inv,
                                    &this.i18n.get("cmd.expansion_not_found", &[("id", id)]),
                                );
                                Ok(0)
                            }
                        }),
                ),
        )
        .then(
            Command::<PlaceholderHub, Concurrent>::literal("parse")
                .requires("placeholderapi.parse")
                .then(
                    Command::<PlaceholderHub, Concurrent>::literal("me").then(
                        Command::<PlaceholderHub, Concurrent>::argument(
                            "text",
                            ArgType::GreedyString,
                        )
                        .executes(|this, ctx, inv| {
                            let text = inv.string("text").unwrap_or_default();
                            let player = match inv.sender() {
                                Sender::Player(u) => {
                                    this.host_env.refresh_player(ctx, u);
                                    Some(Uuid::from_u128(u.to_u128()))
                                }
                                _ => None,
                            };
                            let parsed = this.parse_percent(player, text);
                            reply_line(inv, &parsed);
                            Ok(1)
                        }),
                    ),
                )
                .then(
                    Command::<PlaceholderHub, Concurrent>::literal("--null").then(
                        Command::<PlaceholderHub, Concurrent>::argument(
                            "text",
                            ArgType::GreedyString,
                        )
                        .executes(|this, _ctx, inv| {
                            let text = inv.string("text").unwrap_or_default();
                            let parsed = this.parse_percent(None, text);
                            reply_line(inv, &parsed);
                            Ok(1)
                        }),
                    ),
                )
                .then(
                    Command::<PlaceholderHub, Concurrent>::argument("target", ArgType::Word).then(
                        Command::<PlaceholderHub, Concurrent>::argument(
                            "text",
                            ArgType::GreedyString,
                        )
                        .executes(|this, _ctx, inv| {
                            let target_name = inv.string("target").unwrap_or_default();
                            let text = inv.string("text").unwrap_or_default();
                            let player = if target_name == "--null" {
                                None
                            } else if target_name.eq_ignore_ascii_case("me") {
                                match inv.sender() {
                                    Sender::Player(u) => Some(Uuid::from_u128(u.to_u128())),
                                    _ => None,
                                }
                            } else {
                                soulshale_plugin::Player::find(target_name)
                                    .ok()
                                    .map(|p| Uuid::from_u128(p.uuid().to_u128()))
                            };
                            let parsed = this.parse_percent(player, text);
                            reply_line(inv, &parsed);
                            Ok(1)
                        }),
                    ),
                ),
        )
        .then(
            Command::<PlaceholderHub, Concurrent>::literal("ecloud")
                .requires("placeholderapi.ecloud")
                .executes(|this, _ctx, inv| {
                    let count = this.registry.total_count().to_string();
                    reply_line(inv, &this.i18n.get("cmd.ecloud_root", &[("count", &count)]));
                    Ok(1)
                })
                .then(
                    Command::<PlaceholderHub, Concurrent>::literal("status")
                        .requires("placeholderapi.ecloud.status")
                        .executes(|this, _ctx, inv| {
                            let total = this.registry.total_count().to_string();
                            let enabled = this.registry.enabled_count().to_string();
                            reply_line(
                                inv,
                                &this.i18n.get(
                                    "cmd.ecloud_status",
                                    &[("total", &total), ("enabled", &enabled)],
                                ),
                            );
                            Ok(1)
                        }),
                )
                .then(
                    Command::<PlaceholderHub, Concurrent>::literal("clear")
                        .requires("placeholderapi.ecloud.clear")
                        .executes(|this, _ctx, inv| {
                            reply_line(inv, &this.i18n.raw("cmd.ecloud_native_noop"));
                            Ok(1)
                        }),
                )
                .then(
                    Command::<PlaceholderHub, Concurrent>::literal("refresh")
                        .requires("placeholderapi.ecloud.refresh")
                        .executes(|this, _ctx, inv| {
                            let count = this.registry.enabled_count().to_string();
                            reply_line(inv, &this.i18n.get("cmd.ecloud_refresh", &[("count", &count)]));
                            Ok(1)
                        }),
                )
                .then(
                    Command::<PlaceholderHub, Concurrent>::literal("update")
                        .requires("placeholderapi.ecloud.update")
                        .executes(|this, _ctx, inv| {
                            reply_line(inv, &this.i18n.raw("cmd.ecloud_native_noop"));
                            Ok(1)
                        }),
                )
                .then(
                    Command::<PlaceholderHub, Concurrent>::literal("placeholders")
                        .requires("placeholderapi.ecloud.placeholders")
                        .then(
                            Command::<PlaceholderHub, Concurrent>::argument("expansion", ArgType::Word)
                                .executes(|this, _ctx, inv| {
                                    let id = inv.string("expansion").unwrap_or_default();
                                    match this.registry.info(id) {
                                        Some(info) => {
                                            reply_line(
                                                inv,
                                                &this.i18n.get(
                                                    "cmd.ecloud_placeholders",
                                                    &[("id", &info.id), ("description", &info.description)],
                                                ),
                                            );
                                            Ok(1)
                                        }
                                        None => {
                                            reply_line(inv, &this.i18n.get("cmd.ecloud_unknown", &[("id", id)]));
                                            Ok(0)
                                        }
                                    }
                                }),
                        ),
                )
                .then(
                    Command::<PlaceholderHub, Concurrent>::literal("list")
                        .requires("placeholderapi.ecloud.list")
                        .executes(|this, _ctx, inv| {
                            let ids: Vec<String> = this
                                .registry
                                .list_info()
                                .into_iter()
                                .map(|e| e.id)
                                .collect();
                            let count = ids.len().to_string();
                            let list = ids.join(", ");
                            reply_line(
                                inv,
                                &this.i18n.get(
                                    "cmd.ecloud_list",
                                    &[("count", &count), ("list", &list)],
                                ),
                            );
                            Ok(ids.len() as i32)
                        }),
                )
                .then(
                    Command::<PlaceholderHub, Concurrent>::literal("info")
                        .requires("placeholderapi.ecloud.info")
                        .then(
                            Command::<PlaceholderHub, Concurrent>::argument(
                                "expansion",
                                ArgType::Word,
                            )
                            .executes(|this, _ctx, inv| {
                                let id = inv.string("expansion").unwrap_or_default();
                                match this.registry.info(id) {
                                    Some(info) => {
                                        reply_line(
                                            inv,
                                            &this.i18n.get(
                                                "cmd.ecloud_info",
                                                &[
                                                    ("id", &info.id),
                                                    ("version", &info.version),
                                                    ("description", &info.description),
                                                ],
                                            ),
                                        );
                                        Ok(1)
                                    }
                                    None => {
                                        reply_line(
                                            inv,
                                            &this.i18n.get("cmd.ecloud_unknown", &[("id", id)]),
                                        );
                                        Ok(0)
                                    }
                                }
                            }),
                        ),
                )
                .then(
                    Command::<PlaceholderHub, Concurrent>::literal("download")
                        .requires("placeholderapi.ecloud.download")
                        .then(
                            Command::<PlaceholderHub, Concurrent>::argument(
                                "expansion",
                                ArgType::Word,
                            )
                            .executes(|this, _ctx, inv| {
                                let id = inv.string("expansion").unwrap_or_default();
                                if this.registry.has_enabled(id) {
                                    reply_line(
                                        inv,
                                        &this
                                            .i18n
                                            .get("cmd.ecloud_download_builtin", &[("id", id)]),
                                    );
                                    Ok(1)
                                } else {
                                    reply_line(
                                        inv,
                                        &this
                                            .i18n
                                            .get("cmd.ecloud_download_disabled", &[("id", id)]),
                                    );
                                    Ok(0)
                                }
                            }),
                        ),
                ),
        )
}

fn send_help(this: &PlaceholderHub, inv: &Invocation<'_>) {
    let count = this.registry.enabled_count().to_string();
    reply_line(
        inv,
        &this.i18n.get(
            "help.usage",
            &[("version", env!("CARGO_PKG_VERSION")), ("count", &count)],
        ),
    );
}
