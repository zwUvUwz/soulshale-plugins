//! Lightweight `/nbl` (`/noteblocklib`, `/nbs`) admin command for NoteBlockLib.

use std::path::PathBuf;

use soulshale_plugin::prelude::*;

use crate::engine::LoopMode;
use crate::service::{play_file_with_engine, SERVICE_NAME, SERVICE_VERSION};
use crate::NoteBlockLib;

pub const PERM_ADMIN: &str = "noteblocklib.admin";

/// Primary and alias command labels registered by `noteblocklib`.
pub const ROOT_COMMANDS: &[&str] = &["nbl", "noteblocklib", "nbs"];

/// Registers permission nodes for `/nbl` (`/noteblocklib`, `/nbs`).
pub fn register_permissions(
    load: &mut Load<NoteBlockLib, soulshale_plugin::Concurrent>,
) -> Result<()> {
    load.permission(PERM_ADMIN, PermissionDefault::Op)?;
    Ok(())
}

/// Registers `/nbl`, `/noteblocklib`, and `/nbs`.
pub fn register_commands(
    load: &mut Load<NoteBlockLib, soulshale_plugin::Concurrent>,
) -> Result<()> {
    for &alias in ROOT_COMMANDS {
        if let Err(e) = load.command(build_tree(alias)) {
            soulshale_plugin::warn!("noteblocklib skipped command '/{alias}': {e}");
        }
    }
    Ok(())
}

/// Builds the command tree (`status`, `play <file> [player]`, `stop [player]`, `version`).
pub fn build_tree(alias: &str) -> Command<NoteBlockLib, soulshale_plugin::Concurrent> {
    type Cmd = Command<NoteBlockLib, soulshale_plugin::Concurrent>;
    Cmd::literal(alias)
        .requires(PERM_ADMIN)
        .executes(|plugin, _ctx, inv| send_status(plugin, inv))
        .then(
            Cmd::literal("status")
                .requires(PERM_ADMIN)
                .executes(|plugin, _ctx, inv| send_status(plugin, inv)),
        )
        .then(
            Cmd::literal("version")
                .requires(PERM_ADMIN)
                .executes(|plugin, _ctx, inv| {
                    let svc_ver = SERVICE_VERSION.to_string();
                    inv.reply(&Text::plain(plugin.i18n.get(
                        "cmd.version",
                        &[
                            ("version", env!("CARGO_PKG_VERSION")),
                            ("service", SERVICE_NAME),
                            ("service_version", &svc_ver),
                        ],
                    )))?;
                    Ok(1)
                }),
        )
        .then(
            Cmd::literal("reload")
                .requires(PERM_ADMIN)
                .executes(|plugin, _ctx, inv| {
                    plugin.i18n.reload();
                    let locale = plugin.i18n.locale();
                    inv.reply(&Text::plain(
                        plugin.i18n.get("cmd.reload.ok", &[("locale", &locale)]),
                    ))?;
                    Ok(1)
                }),
        )
        .then(
            Cmd::literal("play")
                .requires(PERM_ADMIN)
                .then(
                    Cmd::argument("file", ArgType::Word)
                        .executes(|plugin, _ctx, inv| {
                            let Ok(sender) = inv.player() else {
                                inv.reply(&Text::plain(
                                    plugin.i18n.raw("errors.console_play_target"),
                                ))?;
                                return Ok(0);
                            };
                            let file = inv.string("file").unwrap_or("");
                            handle_play(plugin, inv, sender.uuid(), file)
                        })
                        .then(
                            Cmd::argument("player", ArgType::Word).executes(
                                |plugin, _ctx, inv| {
                                    let file = inv.string("file").unwrap_or("");
                                    let target_name = inv.string("player").unwrap_or("");
                                    match Player::find(target_name) {
                                        Ok(p) => handle_play(plugin, inv, p.uuid(), file),
                                        Err(_) => {
                                            inv.reply(&Text::plain(plugin.i18n.get(
                                                "errors.player_offline",
                                                &[("player", target_name)],
                                            )))?;
                                            Ok(0)
                                        }
                                    }
                                },
                            ),
                        ),
                ),
        )
        .then(
            Cmd::literal("stop")
                .requires(PERM_ADMIN)
                .executes(|plugin, _ctx, inv| {
                    let Ok(sender) = inv.player() else {
                        inv.reply(&Text::plain(
                            plugin.i18n.raw("errors.console_stop_target"),
                        ))?;
                        return Ok(0);
                    };
                    handle_stop(plugin, inv, sender.uuid())
                })
                .then(
                    Cmd::argument("player", ArgType::Word).executes(|plugin, _ctx, inv| {
                        let target_name = inv.string("player").unwrap_or("");
                        match Player::find(target_name) {
                            Ok(p) => handle_stop(plugin, inv, p.uuid()),
                            Err(_) => {
                                inv.reply(&Text::plain(plugin.i18n.get(
                                    "errors.player_offline",
                                    &[("player", target_name)],
                                )))?;
                                Ok(0)
                            }
                        }
                    }),
                ),
        )
}

fn send_status(plugin: &NoteBlockLib, inv: &soulshale_plugin::Invocation<'_>) -> Result<i32> {
    let active = plugin.engine.active_count().to_string();
    let songs_dir = plugin.songs_dir().display().to_string();
    inv.reply(&Text::plain(plugin.i18n.get(
        "cmd.status",
        &[
            ("version", env!("CARGO_PKG_VERSION")),
            ("active", &active),
            ("songs_dir", &songs_dir),
        ],
    )))?;
    Ok(1)
}

fn handle_play(
    plugin: &NoteBlockLib,
    inv: &soulshale_plugin::Invocation<'_>,
    target: soulshale_plugin::abi::Uuid,
    file: &str,
) -> Result<i32> {
    let uuid = uuid::Uuid::from_bytes(abi_support::ffi::uuid_to_bytes(target));
    let raw = PathBuf::from(file);
    let resolved = if raw.is_absolute() {
        raw
    } else {
        plugin.songs_dir().join(raw)
    };
    match play_file_with_engine(&plugin.engine, uuid, &resolved, 1.0, LoopMode::Off) {
        Ok(song) => {
            let title = song.display_title();
            let tps = format!("{:.1}", song.speed_tps);
            let notes = song.note_count().to_string();
            inv.reply(&Text::plain(plugin.i18n.get(
                "cmd.play.ok",
                &[("title", title), ("tps", &tps), ("notes", &notes)],
            )))?;
            Ok(1)
        }
        Err(err) => {
            let path = resolved.display().to_string();
            let err_s = err.to_string();
            inv.reply(&Text::plain(plugin.i18n.get(
                "cmd.play.fail",
                &[("path", &path), ("error", &err_s)],
            )))?;
            Ok(0)
        }
    }
}

fn handle_stop(
    plugin: &NoteBlockLib,
    inv: &soulshale_plugin::Invocation<'_>,
    target: soulshale_plugin::abi::Uuid,
) -> Result<i32> {
    let uuid = uuid::Uuid::from_bytes(abi_support::ffi::uuid_to_bytes(target));
    if plugin.engine.stop(&uuid) {
        inv.reply(&Text::plain(plugin.i18n.raw("cmd.stop.ok")))?;
        Ok(1)
    } else {
        inv.reply(&Text::plain(plugin.i18n.raw("cmd.stop.none")))?;
        Ok(0)
    }
}
